//! Collect usage history from the sessions Collie started, and answer a
//! month of it. Codex also reports account-wide daily totals independently
//! of session details. Only those totals can predate collection.
use super::{codex, store, transcripts};
use crate::{database, host};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

/// How often the sessions are collected while the server runs.
pub(super) const EVERY: Duration = Duration::from_secs(15 * 60);
/// Account spend is recorded at least this often, even with the dialog shut.
pub(super) const READING_EVERY: i64 = 20 * 3600;
/// How long one round may spend asking Codex about its threads.
const THREADS_FOR: Duration = Duration::from_secs(60);
const THREAD: Duration = Duration::from_secs(10);
/// An account's identity, hashed so hosts can match it without sharing it.
pub(super) fn account_key(provider: &str, id: Option<String>) -> String {
    use sha2::{Digest, Sha256};
    let Some(id) = id else {
        return String::new();
    };
    let digest = Sha256::digest(format!("collie usage account\0{provider}\0{id}").as_bytes());
    digest[..12].iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn codex_account() -> String {
    account_key("codex", codex::account_id())
}

pub(super) fn claude_account() -> String {
    let home = host::home().unwrap_or_default();
    account_key(
        "claude",
        transcripts::account_id(host::variable("CLAUDE_CONFIG_DIR"), &home),
    )
}

type Agents = HashMap<String, (String, String)>;

/// Collie's own sessions on this host, by provider: their title and repository.
fn agents(root: &Path) -> Result<HashMap<String, Agents>> {
    let db = database::open(root, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut rows = db.prepare(
        "SELECT provider, agent_id, title,
            COALESCE(NULLIF(main_checkout, ''), NULLIF(checkout_root, ''), cwd)
        FROM agent_sessions WHERE provider IN ('claude', 'codex') AND agent_id != ''",
    )?;
    let mut found: HashMap<String, Agents> = HashMap::new();
    for row in rows.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })? {
        let (provider, agent, title, checkout) = row?;
        let repo = Path::new(&checkout)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        found
            .entry(provider)
            .or_default()
            .insert(agent, (title, repo));
    }
    Ok(found)
}

fn name(db: &Connection, provider: &str, agents: &Agents) -> Result<()> {
    for (agent, (title, repo)) in agents {
        store::name_agent(db, provider, agent, title, repo)?;
    }
    Ok(())
}

fn succeeded(db: &Connection, provider: &str, now: i64) -> Result<()> {
    store::set_state(db, &format!("ok:{provider}"), now)?;
    store::set_note(db, &format!("error:{provider}"), None)
}

fn failed(db: &Connection, provider: &str, reason: &str) -> Result<()> {
    store::set_note(db, &format!("error:{provider}"), Some(reason))
}

pub(super) const CLAUDE_FORMAT: &str = "format";
pub(super) const UNREADABLE: &str = "unreadable";
pub(super) const CODEX_SLOW: &str = "slow";
pub(super) const CODEX_FAILED: &str = "failed";

fn collect_claude(root: &Path, agents: &Agents, now: i64) -> Result<()> {
    let mut db = store::open(root)?;
    name(&db, "claude", agents)?;
    let since = store::since(&db, "since:claude", now)?;
    let config = host::variable("CLAUDE_CONFIG_DIR").unwrap_or(host::home()?.join(".claude"));
    let account = claude_account();
    let zone = jiff::tz::TimeZone::system();
    let scope = transcripts::Scope {
        account: &account,
        since: since.max(now - transcripts::RECENT),
        zone: &zone,
    };
    let (mut counted, mut unreadable, mut errors) = (0, 0, 0);
    for (agent, path) in transcripts::files(&config, agents) {
        match transcripts::read(&mut db, &agent, &path, &scope) {
            Ok(outcome) => {
                counted += outcome.counted;
                unreadable += outcome.unreadable;
            }
            Err(error) => {
                errors += 1;
                eprintln!("Claude usage history: could not read a session log: {error:#}");
            }
        }
    }
    db.execute(
        "DELETE FROM claude_seen WHERE at < ?",
        [now - transcripts::RECENT - 5 * 86400],
    )?;
    if unreadable > 0 && counted == 0 {
        eprintln!("Claude usage history: {unreadable} replies in an unknown format");
        failed(&db, "claude", CLAUDE_FORMAT)
    } else if errors > 0 && counted == 0 {
        failed(&db, "claude", UNREADABLE)
    } else {
        succeeded(&db, "claude", now)
    }
}

/// What a thread used since its last reading, per group, and whether it was
/// reset because Codex now reports less than before.
fn delta(
    previous: &HashMap<(String, String, String), store::Tokens>,
    current: &[((String, String, String), store::Tokens)],
) -> Vec<((String, String, String), store::Tokens)> {
    current
        .iter()
        .map(|(key, now)| {
            let before = previous.get(key).cloned().unwrap_or_default();
            let less = |a: i64, b: i64| (a - b).max(0);
            (
                key.clone(),
                store::Tokens {
                    input: less(now.input, before.input),
                    cached: less(now.cached, before.cached),
                    cache_write: 0,
                    output: less(now.output, before.output),
                    cost: less(now.cost, before.cost),
                },
            )
        })
        .collect()
}

fn snapshot(
    db: &Connection,
    thread: &str,
) -> Result<HashMap<(String, String, String), store::Tokens>> {
    let mut rows = db.prepare(
        "SELECT model, effort, speed, input, cached, output, credits FROM codex_threads WHERE thread = ?",
    )?;
    let found = rows
        .query_map([thread], |r| {
            Ok((
                (r.get(0)?, r.get(1)?, r.get(2)?),
                store::Tokens {
                    input: r.get(3)?,
                    cached: r.get(4)?,
                    cache_write: 0,
                    output: r.get(5)?,
                    cost: r.get(6)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

fn save_thread(
    db: &Connection,
    thread: &str,
    groups: &[((String, String, String), store::Tokens)],
    count: Option<(&str, &str)>,
    modified: i64,
) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    let switched = tx.execute(
        "DELETE FROM state WHERE key = ?",
        [format!("task:codex:{thread}")],
    )? > 0;
    if !switched && let Some((account, day)) = count {
        let previous = snapshot(&tx, thread)?;
        for ((model, effort, speed), t) in delta(&previous, groups) {
            store::add(
                &tx,
                &store::Use {
                    provider: "codex",
                    account,
                    agent: thread,
                    day,
                    model: &model,
                    effort: &effort,
                    speed: &speed,
                },
                &t,
            )?;
        }
    }
    tx.execute("DELETE FROM codex_threads WHERE thread = ?", [thread])?;
    for ((model, effort, speed), t) in groups {
        tx.execute(
            "INSERT INTO codex_threads VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                thread, model, effort, speed, t.input, t.cached, t.output, t.cost
            ],
        )?;
    }
    tx.execute(
        "INSERT INTO codex_polls VALUES (?1, ?2) ON CONFLICT(thread) DO UPDATE SET modified = excluded.modified",
        rusqlite::params![thread, modified],
    )?;
    tx.commit()?;
    Ok(())
}

/// A task total has no model, token kinds or price. Keep it separate from
/// metered groups. When a source changes, baseline it to avoid counting the
/// same lifetime tokens a second time.
fn save_task_total(
    db: &Connection,
    thread: &str,
    total: i64,
    day: &str,
    baseline: bool,
    modified: i64,
) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    let key = format!("task:codex:{thread}");
    let previous = store::state(&tx, &key)?.unwrap_or(if baseline { total } else { 0 });
    if total > previous {
        tx.execute(
            "INSERT INTO codex_task_days VALUES (?1, ?2, ?3)
             ON CONFLICT(agent, day) DO UPDATE SET tokens = tokens + excluded.tokens",
            rusqlite::params![thread, day, total - previous],
        )?;
    }
    store::set_state(&tx, &key, total.max(previous))?;
    tx.execute(
        "INSERT INTO codex_polls VALUES (?1, ?2) ON CONFLICT(thread) DO UPDATE SET modified = excluded.modified",
        rusqlite::params![thread, modified],
    )?;
    tx.commit()?;
    Ok(())
}

async fn collect_codex(root: PathBuf, agents: Agents, now: i64) -> Result<()> {
    let Some(program) = host::executable("codex") else {
        return Ok(());
    };
    let (since, due, totals) = {
        let root = root.clone();
        let agents = agents.clone();
        tokio::task::spawn_blocking(move || -> Result<_> {
            let db = store::open(&root)?;
            name(&db, "codex", &agents)?;
            let since = store::since(&db, "since:codex", now)?;
            let threads: HashSet<String> = agents.keys().cloned().collect();
            let mut due = Vec::new();
            for (thread, rollout) in codex::rollouts(&threads) {
                let polled: Option<i64> = db
                    .query_row(
                        "SELECT modified FROM codex_polls WHERE thread = ?",
                        [&thread],
                        |r| r.get(0),
                    )
                    .ok();
                if polled.is_none_or(|at| rollout.modified > at) {
                    due.push((thread, rollout));
                }
            }
            due.sort_by_key(|(_, r)| std::cmp::Reverse(r.modified));
            let ids = due.iter().map(|(id, _)| id.clone()).collect();
            Ok((since, due, codex::task_totals(&ids)))
        })
        .await??
    };
    let account = tokio::task::spawn_blocking(codex_account).await?;
    let started = tokio::time::Instant::now();
    let mut server =
        match tokio::time::timeout(Duration::from_secs(20), codex::AppServer::start(program)).await
        {
            Ok(Ok(server)) => server,
            result => {
                let db = store::open(&root)?;
                failed(
                    &db,
                    "codex",
                    if result.is_err() {
                        CODEX_SLOW
                    } else {
                        CODEX_FAILED
                    },
                )?;
                return result.map_err(|_| codex::Slow)?.map(|_| ());
            }
        };
    let today = jiff::Timestamp::from_second(now)?
        .to_zoned(jiff::tz::TimeZone::system())
        .date()
        .to_string();
    let mut problem = None;
    // Every scheduled round and manual refresh reads the account once.
    match server.request("account/usage/read", None, THREAD).await {
        Ok(result) => {
            let days = codex::daily_tokens(&result);
            let (root, account) = (root.clone(), account.clone());
            tokio::task::spawn_blocking(move || -> Result<()> {
                let mut db = store::open(&root)?;
                let tx = db.transaction()?;
                for (day, tokens) in days {
                    store::account_day(&tx, "codex", &account, &day, tokens)?;
                }
                store::set_state(&tx, &format!("daily:codex:{account}"), now)?;
                Ok(tx.commit()?)
            })
            .await??;
        }
        Err(error) => {
            eprintln!("Codex usage history: account usage unavailable: {error:#}");
            problem = Some(CODEX_FAILED);
        }
    }
    // Avoid a billing request per thread on plans without estimates. Unknown
    // plans keep using the normal billing API, including older Codex versions.
    let personal = !due.is_empty()
        && server
            .request("account/read", Some(json!({"refreshToken":false})), THREAD)
            .await
            .is_ok_and(|r| {
                matches!(
                    r["account"]["planType"].as_str(),
                    Some("free" | "go" | "plus" | "pro" | "prolite")
                )
            });
    for (thread, rollout) in due {
        if started.elapsed() > THREADS_FOR {
            break;
        }
        let groups = if personal {
            None
        } else {
            let result = server
                .request(
                    "account/usage/read",
                    Some(json!({"threadId": thread})),
                    THREAD,
                )
                .await;
            match result.as_ref().map(codex::thread_groups) {
                Ok(groups) => groups,
                Err(error) => {
                    eprintln!("Codex usage history: thread usage unavailable: {error:#}");
                    problem = Some(if error.is::<codex::Slow>() {
                        CODEX_SLOW
                    } else {
                        CODEX_FAILED
                    });
                    break;
                }
            }
        };
        // Threads that began before collection started are only measured from
        // here; their earlier use is not counted.
        let total = totals.get(&thread).copied();
        let (root, account, today) = (root.clone(), account.clone(), today.clone());
        tokio::task::spawn_blocking(move || -> Result<()> {
            let db = store::open(&root)?;
            let known = db
                .query_row(
                    "SELECT 1 FROM codex_polls WHERE thread = ?",
                    [&thread],
                    |_| Ok(()),
                )
                .is_ok();
            let baseline = !known && rollout.started.is_none_or(|at| at < since);
            if let Some(groups) = groups.filter(|g| !g.is_empty()) {
                let count = (!baseline).then_some((account.as_str(), today.as_str()));
                save_thread(&db, &thread, &groups, count, rollout.modified)
            } else if let Some(total) = total {
                save_task_total(
                    &db,
                    &thread,
                    total,
                    &today,
                    known || baseline,
                    rollout.modified,
                )
            } else {
                Ok(())
            }
        })
        .await??;
    }
    server.stop().await;
    let db = store::open(&root)?;
    match problem {
        Some(reason) => failed(&db, "codex", reason),
        None => succeeded(&db, "codex", now),
    }
}

/// One round of collection. Each provider succeeds or fails on its own.
pub(super) async fn collect(root: PathBuf) {
    let now = jiff::Timestamp::now().as_second();
    let found = {
        let root = root.clone();
        tokio::task::spawn_blocking(move || agents(&root)).await
    };
    let mut found = match found {
        Ok(Ok(found)) => found,
        Ok(Err(error)) => {
            eprintln!("Usage history: Collie's sessions are unavailable: {error:#}");
            return;
        }
        Err(error) => {
            eprintln!("Usage history stopped: {error}");
            return;
        }
    };
    let claude = found.remove("claude").unwrap_or_default();
    let codex = found.remove("codex").unwrap_or_default();
    let claude_root = root.clone();
    let claude = tokio::task::spawn_blocking(move || collect_claude(&claude_root, &claude, now));
    let codex = collect_codex(root, codex, now);
    let (claude, codex) = tokio::join!(claude, codex);
    match claude {
        Ok(Ok(())) => {}
        Ok(Err(error)) => eprintln!("Claude usage history failed: {error:#}"),
        Err(error) => eprintln!("Claude usage history stopped: {error}"),
    }
    if let Err(error) = codex {
        eprintln!("Codex usage history failed: {error:#}");
    }
}

/// The spend allowance in a live account reading, for the history.
pub(super) fn record(root: &Path, provider: &str, account: &Value) -> Result<()> {
    let db = store::open(root)?;
    store::set_state(
        &db,
        &format!("reading:{provider}"),
        jiff::Timestamp::now().as_second(),
    )?;
    let Some(meter) = account["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["label"] == "Monthly spend")
    else {
        return Ok(());
    };
    let (Some(end), Some(length)) = (
        meter["resets_at"].as_i64(),
        meter["duration_seconds"].as_i64(),
    ) else {
        return Ok(());
    };
    // Credits are kept rather than dollars: a credit's price belongs to the
    // account's agreement and is never stored.
    let amounts = meter["amounts"]
        .as_array()
        .context("Spend without amounts")?;
    let amount = match provider {
        "codex" => amounts.iter().find(|a| a["unit"] == "credits"),
        _ => amounts.first(),
    };
    let Some(amount) = amount else {
        return Ok(());
    };
    let (Some(used), Some(limit), Some(unit)) = (
        amount["used"].as_f64(),
        amount["limit"].as_f64(),
        amount["unit"].as_str(),
    ) else {
        return Ok(());
    };
    let key = match provider {
        "codex" => codex_account(),
        _ => claude_account(),
    };
    store::record_reading(
        &db,
        &store::Reading {
            provider,
            account: &key,
            period: (end - length, end),
            captured_at: account["captured_at"].as_i64().unwrap_or_default(),
            used,
            limit,
            unit,
        },
    )
}

/// Whether the account readings are old enough to record again.
pub(super) fn reading_due(root: &Path) -> bool {
    let now = jiff::Timestamp::now().as_second();
    store::open(root)
        .and_then(|db| {
            let codex = store::state(&db, "reading:codex")?;
            let claude = store::state(&db, "reading:claude")?;
            Ok([codex, claude]
                .iter()
                .any(|at| at.is_none_or(|at| now - at >= READING_EVERY)))
        })
        .unwrap_or(false)
}

/// The month a billing period belongs to: its first full day's.
fn period_month(start: i64) -> String {
    jiff::Timestamp::from_second(start + 86400)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::UTC)
                .strftime("%Y-%m")
                .to_string()
        })
        .unwrap_or_default()
}

fn sums(row: &rusqlite::Row, from: usize) -> rusqlite::Result<store::Tokens> {
    Ok(store::Tokens {
        input: row.get(from)?,
        cached: row.get(from + 1)?,
        cache_write: row.get(from + 2)?,
        output: row.get(from + 3)?,
        cost: row.get(from + 4)?,
    })
}

fn kinds(t: &store::Tokens) -> Value {
    json!({"input": t.input, "cached": t.cached, "cache_write": t.cache_write, "output": t.output})
}

/// "claude-opus-5-5" reads "Opus 5.5"; other providers keep their own names.
fn model_label(model: &str) -> String {
    let Some(rest) = model.strip_prefix("claude-") else {
        return model.to_owned();
    };
    let rest = rest.split('[').next().unwrap_or(rest);
    let mut parts: Vec<&str> = rest.split('-').collect();
    if parts
        .last()
        .is_some_and(|p| p.len() == 8 && p.bytes().all(|b| b.is_ascii_digit()))
    {
        parts.pop();
    }
    let Some((family, version)) = parts.split_first() else {
        return model.to_owned();
    };
    let mut family = family.to_string();
    if let Some(first) = family.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    if version.is_empty() {
        family
    } else {
        format!("{family} {}", version.join("."))
    }
}

/// A month of history for one provider. `price` turns a unit of cost into
/// dollars: a Codex credit's live price, or 1 for Claude's list prices.
fn provider_month(
    db: &Connection,
    provider: &str,
    month: &str,
    price: Option<f64>,
) -> Result<Value> {
    let pattern = format!("{month}-%");
    let mut rows = db.prepare(
        "SELECT day, SUM(input), SUM(cached), SUM(cache_write), SUM(output), SUM(cost)
        FROM tokens WHERE provider = ?1 AND day LIKE ?2 GROUP BY day ORDER BY day",
    )?;
    let days: Vec<Value> = rows
        .query_map(rusqlite::params![provider, pattern], |r| {
            let t = sums(r, 1)?;
            let mut day = kinds(&t);
            day["day"] = json!(r.get::<_, String>(0)?);
            Ok(day)
        })?
        .collect::<rusqlite::Result<_>>()?;

    // Accounts seen this month: their spend by month, and their own totals.
    let mut accounts = Vec::new();
    let mut keys = db.prepare(
        "SELECT DISTINCT account FROM readings WHERE provider = ?1
        UNION SELECT DISTINCT account FROM tokens WHERE provider = ?1 AND day LIKE ?2
        UNION SELECT DISTINCT account FROM account_days WHERE provider = ?1 AND day LIKE ?2",
    )?;
    let keys: Vec<String> = keys
        .query_map(rusqlite::params![provider, pattern], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut spent = None;
    for account in keys {
        let mut readings = db.prepare(
            "SELECT period_start, used, lim, unit, captured_at FROM readings
            WHERE provider = ?1 AND account = ?2 ORDER BY period_start DESC LIMIT 12",
        )?;
        let spend: Vec<Value> = readings
            .query_map(rusqlite::params![provider, account], |r| {
                let (start, used, limit, unit): (i64, f64, f64, String) =
                    (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                let usd = match unit.as_str() {
                    "USD" => Some(used),
                    "credits" => price.map(|p| used * p),
                    _ => None,
                };
                Ok(json!({
                    "month": period_month(start), "used": used, "limit": limit, "unit": unit,
                    "usd": usd, "captured_at": r.get::<_, i64>(4)?,
                }))
            })?
            .collect::<rusqlite::Result<_>>()?;
        if let Some(this) = spend.iter().find(|s| s["month"] == month)
            && let Some(usd) = this["usd"].as_f64()
        {
            *spent.get_or_insert(0.0) += usd;
        }
        let days = db
            .prepare("SELECT day, tokens FROM account_days WHERE provider = ?1 AND account = ?2 AND day LIKE ?3")?
            .query_map(rusqlite::params![provider, account, pattern], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<std::collections::BTreeMap<_, _>>>()?;
        let tokens = (!days.is_empty()).then(|| days.values().sum::<i64>());
        let updated = store::state(db, &format!("daily:{provider}:{account}"))?;
        accounts.push(json!({"account": account, "spend": spend, "tokens": tokens,
            "days": days, "updated": updated}));
    }

    // Claude's list prices overstate a discounted bill: when they add up to
    // more than the month's spend, scale them down to it.
    let total: i64 = db.query_row(
        "SELECT COALESCE(SUM(cost), 0) FROM tokens WHERE provider = ?1 AND day LIKE ?2",
        rusqlite::params![provider, pattern],
        |r| r.get(0),
    )?;
    let price = match (provider, spent) {
        ("claude", Some(spent)) if total > 0 => Some((spent / (total as f64 / 1e6)).min(1.0)),
        ("claude", _) => Some(1.0),
        _ => price,
    };
    let usd = |cost: i64| price.map(|p| cost as f64 / 1e6 * p);

    let mut rows = db.prepare(
        "SELECT model, effort, speed = 'fast', SUM(input), SUM(cached), SUM(cache_write), SUM(output), SUM(cost)
        FROM tokens WHERE provider = ?1 AND day LIKE ?2 GROUP BY 1, 2, 3
        ORDER BY SUM(cost) DESC, SUM(input + cached + cache_write + output) DESC",
    )?;
    let models: Vec<Value> = rows
        .query_map(rusqlite::params![provider, pattern], |r| {
            let model: String = r.get(0)?;
            let t = sums(r, 3)?;
            let mut row = kinds(&t);
            row["label"] = json!(model_label(&model));
            row["model"] = json!(model);
            row["effort"] = json!(r.get::<_, String>(1)?);
            row["fast"] = json!(r.get::<_, bool>(2)?);
            row["cost"] = json!(t.cost);
            row["usd"] = json!(usd(t.cost));
            Ok(row)
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut rows = db.prepare(
        "WITH usage AS (
            SELECT agent, input + cached + cache_write + output AS n, cost
            FROM tokens WHERE provider = ?1 AND day LIKE ?2
            UNION ALL SELECT agent, tokens, NULL FROM codex_task_days WHERE ?1 = 'codex' AND day LIKE ?2
        )
        SELECT COALESCE(a.title, ''), COALESCE(a.repo, ''), COUNT(DISTINCT t.agent),
            SUM(t.n), COALESCE(SUM(t.cost), 0), COUNT(t.cost) = COUNT(*)
        FROM usage t LEFT JOIN agents a ON a.provider = ?1 AND a.agent = t.agent
        GROUP BY 1, 2
        ORDER BY 5 DESC, 4 DESC LIMIT 5",
    )?;
    let tasks: Vec<Value> = rows
        .query_map(rusqlite::params![provider, pattern], |r| {
            let cost: i64 = r.get(4)?;
            let priced: bool = r.get(5)?;
            Ok(json!({
                "title": r.get::<_, String>(0)?, "repo": r.get::<_, String>(1)?,
                "sessions": r.get::<_, i64>(2)?, "tokens": r.get::<_, i64>(3)?,
                "cost": cost, "usd": usd(cost).filter(|_| priced), "unpriced": !priced,
            }))
        })?
        .collect::<rusqlite::Result<_>>()?;

    let error = store::note(db, &format!("error:{provider}"))?;
    Ok(json!({
        "provider": provider,
        "since": store::state(db, &format!("since:{provider}"))?,
        "collected_at": store::state(db, &format!("ok:{provider}"))?,
        "problem": error,
        "accounts": accounts,
        "days": days,
        "models": models,
        "tasks": tasks,
    }))
}

/// The months with any history, newest first.
fn months(db: &Connection) -> Result<Vec<String>> {
    let mut found: Vec<String> = db
        .prepare("SELECT substr(day, 1, 7) FROM tokens UNION SELECT substr(day, 1, 7) FROM account_days UNION SELECT substr(day, 1, 7) FROM codex_task_days")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let starts: Vec<i64> = db
        .prepare("SELECT DISTINCT period_start FROM readings")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    found.extend(starts.into_iter().map(period_month));
    found.sort();
    found.dedup();
    found.reverse();
    Ok(found)
}

pub(super) fn month(root: &Path, month: &str, credit: Option<f64>) -> Result<Value> {
    let db = store::open(root)?;
    let providers = ["codex", "claude"]
        .iter()
        .map(|p| {
            provider_month(
                &db,
                p,
                month,
                if *p == "codex" { credit } else { Some(1.0) },
            )
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"month": month, "months": months(&db)?, "providers": providers}))
}

/// Providers whose latest collection on this host failed, and why. Read
/// from the history alone, so checking it never reaches a provider.
pub(super) fn problems(root: &Path) -> Result<Vec<Value>> {
    let db = store::open(root)?;
    let mut found = Vec::new();
    for provider in ["codex", "claude"] {
        if let Some(reason) = store::note(&db, &format!("error:{provider}"))? {
            found.push(json!({"provider": provider, "problem": reason}));
        }
    }
    Ok(found)
}

/// "2026-12", if `text` names a month.
pub(super) fn parse_month(text: &str) -> Option<String> {
    let date = jiff::civil::Date::strptime("%Y-%m-%d", format!("{text}-01")).ok()?;
    Some(date.strftime("%Y-%m").to_string())
}

pub(super) fn this_month() -> String {
    jiff::Zoned::now().strftime("%Y-%m").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(input: i64, cached: i64, output: i64, cost: i64) -> store::Tokens {
        store::Tokens {
            input,
            cached,
            cache_write: 0,
            output,
            cost,
        }
    }

    fn key(model: &str) -> (String, String, String) {
        (model.into(), "high".into(), "standard".into())
    }

    #[test]
    fn model_labels_read_as_names() {
        assert_eq!(model_label("claude-opus-5-5"), "Opus 5.5");
        assert_eq!(model_label("claude-haiku-4-5-20251001"), "Haiku 4.5");
        assert_eq!(model_label("claude-fable-5-2[1m]"), "Fable 5.2");
        assert_eq!(model_label("gpt-6.2-codex"), "gpt-6.2-codex");
    }

    #[test]
    fn a_thread_counts_what_it_used_since_its_last_reading() {
        let previous = HashMap::from([(key("a"), t(100, 50, 10, 1000))]);
        let current = [(key("a"), t(150, 80, 12, 1500)), (key("b"), t(5, 0, 1, 20))];
        assert_eq!(
            delta(&previous, &current),
            vec![(key("a"), t(50, 30, 2, 500)), (key("b"), t(5, 0, 1, 20))]
        );
        // A smaller reading than before counts nothing rather than less.
        assert_eq!(
            delta(&previous, &[(key("a"), t(10, 0, 0, 0))]),
            vec![(key("a"), t(0, 0, 0, 0))]
        );
    }

    #[test]
    fn task_counters_count_once_and_do_not_invent_model_or_cost() {
        let root = tempfile::tempdir().unwrap();
        let db = store::open(root.path()).unwrap();
        let day = "2031-01-02";
        store::name_agent(&db, "codex", "t", "Example", "repo").unwrap();
        save_task_total(&db, "t", 100, day, true, 1).unwrap();
        for n in [300, 300, 250, 350] {
            save_task_total(&db, "t", n, day, true, 2).unwrap();
        }
        let m = provider_month(&db, "codex", "2031-01", Some(1.0)).unwrap();
        assert_eq!(m["tasks"][0]["tokens"], 250);
        assert_eq!(m["tasks"][0]["unpriced"], true);
        assert_eq!(m["tasks"][0]["usd"], Value::Null);
        assert_eq!(m["models"], json!([]));
        assert_eq!(m["days"], json!([]));
        for n in [350, 370] {
            save_thread(&db, "t", &[(key("m"), t(n, 0, 0, 0))], Some(("a", day)), 3).unwrap();
        }
        let m = provider_month(&db, "codex", "2031-01", None).unwrap();
        assert_eq!(m["tasks"][0]["tokens"], 270);
        assert_eq!(m["tasks"][0]["sessions"], 1);
    }

    #[test]
    fn account_only_month_has_daily_history_without_session_details() {
        let root = tempfile::tempdir().unwrap();
        let db = store::open(root.path()).unwrap();
        store::account_day(&db, "codex", "a", "2031-01-02", 50).unwrap();
        store::account_day(&db, "codex", "a", "2031-01-02", 75).unwrap();
        let history = month(root.path(), "2031-01", None).unwrap();
        assert_eq!(history["months"], json!(["2031-01"]));
        let codex = &history["providers"][0];
        assert_eq!(codex["days"], json!([]));
        assert_eq!(codex["accounts"][0]["days"], json!({"2031-01-02":75}));
        assert_eq!(codex["accounts"][0]["tokens"], 75);
    }

    #[test]
    fn baselined_threads_count_only_later_use_and_months_answer_by_model_and_task() {
        let root = tempfile::tempdir().unwrap();
        let db = store::open(root.path()).unwrap();
        store::name_agent(&db, "codex", "t1", "Search ranking", "web-app").unwrap();
        // First reading of a thread from before collection: a baseline.
        save_thread(&db, "t1", &[(key("gpt-a"), t(1000, 0, 100, 9000))], None, 1).unwrap();
        save_thread(
            &db,
            "t1",
            &[(key("gpt-a"), t(1400, 200, 150, 13_000))],
            Some(("acct", "2031-01-05")),
            2,
        )
        .unwrap();
        store::account_day(&db, "codex", "acct", "2031-01-05", 5000).unwrap();
        store::record_reading(
            &db,
            &store::Reading {
                provider: "codex",
                account: "acct",
                period: (1_925_078_400, 1_927_756_800),
                captured_at: 1_926_000_000,
                used: 250.0,
                limit: 1000.0,
                unit: "credits",
            },
        )
        .unwrap();
        let month = provider_month(&db, "codex", "2031-01", Some(0.04)).unwrap();
        assert_eq!(
            month["days"],
            json!([{"day": "2031-01-05", "input": 400, "cached": 200, "cache_write": 0, "output": 50}])
        );
        assert_eq!(month["models"][0]["cost"], 4000);
        // 4000 millionths of a credit at $0.04 a credit.
        assert!((month["models"][0]["usd"].as_f64().unwrap() - 0.00016).abs() < 1e-12);
        assert_eq!(month["tasks"][0]["title"], "Search ranking");
        assert_eq!(month["tasks"][0]["sessions"], 1);
        assert_eq!(month["accounts"][0]["tokens"], 5000);
        assert_eq!(month["accounts"][0]["spend"][0]["month"], "2031-01");
        assert_eq!(month["accounts"][0]["spend"][0]["usd"], 10.0);
        // Claude reports no account total, so nothing outside Collie is known.
        let claude = provider_month(&db, "claude", "2031-01", Some(1.0)).unwrap();
        assert_eq!(claude["accounts"], json!([]));
    }

    #[test]
    fn claude_list_prices_scale_down_to_the_months_spend() {
        let root = tempfile::tempdir().unwrap();
        let db = store::open(root.path()).unwrap();
        let use_ = |model| store::Use {
            provider: "claude",
            account: "acct",
            agent: "s1",
            day: "2031-01-05",
            model,
            effort: "high",
            speed: "",
        };
        store::add(&db, &use_("claude-opus-5-5"), &t(10, 0, 0, 30_000_000)).unwrap();
        store::add(&db, &use_("claude-sonnet-5-5"), &t(10, 0, 0, 10_000_000)).unwrap();
        // Collie's sessions list at $40; the account spent $20 this month.
        store::record_reading(
            &db,
            &store::Reading {
                provider: "claude",
                account: "acct",
                period: (1_925_078_400, 1_927_756_800),
                captured_at: 1_926_000_000,
                used: 20.0,
                limit: 100.0,
                unit: "USD",
            },
        )
        .unwrap();
        let month = provider_month(&db, "claude", "2031-01", Some(1.0)).unwrap();
        assert_eq!(month["models"][0]["usd"], 15.0);
        assert_eq!(month["models"][1]["usd"], 5.0);
        // Under the spend, list prices stand and the rest is outside Collie.
        db.execute("UPDATE readings SET used = 80", []).unwrap();
        let month = provider_month(&db, "claude", "2031-01", Some(1.0)).unwrap();
        assert_eq!(month["models"][0]["usd"], 30.0);
    }

    #[test]
    fn months_name_their_calendar_month() {
        assert_eq!(parse_month("2031-01").as_deref(), Some("2031-01"));
        assert_eq!(parse_month("2031-13"), None);
        assert_eq!(parse_month("../x"), None);
    }
}
