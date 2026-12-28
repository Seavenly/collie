use super::{MAX, http, seconds, spend, store::Tokens, window};
use crate::host;
use anyhow::{Context, Result, ensure};
use axum::http::Method;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};
use zeroize::Zeroizing;

/// A number Codex may send as a JSON number or a decimal string.
fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n: &f64| n.is_finite() && *n >= 0.0)
}

/// A business plan's monthly allowance, reported in credits rather than as
/// rolling windows: (used, limit, reset).
fn allowance(result: &Value) -> Option<(f64, f64, i64)> {
    let limits = &result["rateLimits"]["individualLimit"];
    let limits = if limits.is_object() {
        limits
    } else {
        &result["rateLimitsByLimitId"]["codex"]["individualLimit"]
    };
    if limits["unit"] != "credit" {
        return None;
    }
    let limit = number(&limits["limit"]).filter(|limit| *limit > 0.0)?;
    Some((
        number(&limits["used"])?,
        limit,
        seconds(&limits["resetsAt"])?,
    ))
}

/// Codex meters from an `account/rateLimits/read` result: rolling windows by
/// percent, then the credit allowance. `rate` prices a credit in dollars when
/// the account reported one; credits are always shown.
pub(super) fn meters(result: &Value, rate: Option<f64>) -> Vec<Value> {
    let mut meters = windows(result);
    if let Some((used, limit, reset)) = allowance(result)
        && let Some(start) = month_before(reset)
    {
        let mut amounts = Vec::new();
        if let Some(rate) = rate {
            amounts.push(json!({"used": used * rate, "limit": limit * rate, "unit": "USD"}));
        }
        amounts.push(json!({"used": used, "limit": limit, "unit": "credits"}));
        meters.extend(spend(
            "Monthly spend",
            used / limit,
            reset,
            reset - start,
            &amounts,
        ));
    }
    meters
}

/// Codex's allowance resets on a calendar boundary in UTC.
fn month_before(reset: i64) -> Option<i64> {
    use jiff::ToSpan;
    let at = jiff::Timestamp::from_second(reset)
        .ok()?
        .to_zoned(jiff::tz::TimeZone::UTC);
    Some(at.checked_sub(1.month()).ok()?.timestamp().as_second())
}

fn windows(result: &Value) -> Vec<Value> {
    let mut buckets: Vec<_> = match result["rateLimitsByLimitId"].as_object() {
        Some(map) if !map.is_empty() => map.iter().map(|(k, v)| (k.as_str(), v)).collect(),
        _ => vec![("codex", &result["rateLimits"])],
    };
    buckets.sort_by_key(|(key, _)| (*key != "codex", *key));
    let mut meters = Vec::new();
    for (key, limits) in buckets {
        let title = limits["limitName"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_else(|| key.to_owned());
        for (kind, label) in [("primary", "Primary"), ("secondary", "Secondary")] {
            let values = &limits[kind];
            let minutes = seconds(&values["windowDurationMins"]);
            let mut name = match minutes {
                Some(m) if m % 1440 == 0 => format!("{}d", m / 1440),
                Some(m) if m % 60 == 0 => format!("{}h", m / 60),
                Some(m) => format!("{m}m"),
                None => label.into(),
            };
            if key != "codex" {
                name = format!("{} · {name}", title.chars().take(80).collect::<String>());
            }
            if let Some(meter) = window(
                &name,
                &values["usedPercent"],
                &values["resetsAt"],
                minutes.and_then(|m| m.checked_mul(60)),
                key == "codex",
            ) {
                meters.push(meter);
                if meters.len() == 24 {
                    return meters;
                }
            }
        }
    }
    meters
}

async fn receive(stdout: &mut BufReader<ChildStdout>, id: i64) -> Result<Value> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = (&mut *stdout)
            .take(MAX + 1)
            .read_until(b'\n', &mut line)
            .await?;
        ensure!(
            size <= MAX as usize && line.last() == Some(&b'\n'),
            "Missing Codex response"
        );
        let mut message: Value = serde_json::from_slice(&line)?;
        if message["id"] == id {
            ensure!(message["result"].is_object(), "Invalid Codex response");
            return Ok(message["result"].take());
        }
    }
}

/// A cold `codex app-server` usually answers within a second or two, but it
/// can stall for several seconds while the host is busy.
const START: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub(super) struct Slow;
impl std::fmt::Display for Slow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Codex did not report its limits within {START:?}")
    }
}
impl std::error::Error for Slow {}

/// One `codex app-server` for a round of requests, stopped when dropped.
pub(super) struct AppServer {
    process: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: i64,
}

impl AppServer {
    pub(super) async fn start(program: PathBuf) -> Result<Self> {
        let mut process = Command::new(program)
            .args([
                "app-server",
                "--listen",
                "stdio://",
                "-c",
                "features.daemon_auto_start=false",
            ])
            .current_dir(host::home()?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = process.stdin.take().context("Missing Codex input")?;
        let stdout = BufReader::new(process.stdout.take().context("Missing Codex output")?);
        let mut server = Self {
            process,
            stdin,
            stdout,
            next: 1,
        };
        let init = json!({"clientInfo":{"name":"collie","version":"1.0"}});
        server
            .request("initialize", Some(init), START)
            .await
            .context("Codex did not start its app server")?;
        server
            .stdin
            .write_all(b"{\"method\":\"initialized\"}\n")
            .await?;
        Ok(server)
    }

    pub(super) async fn request(
        &mut self,
        method: &str,
        params: Option<Value>,
        wait: Duration,
    ) -> Result<Value> {
        let id = self.next;
        self.next += 1;
        let mut message = json!({"method": method, "id": id});
        if let Some(params) = params {
            message["params"] = params;
        }
        let Self { stdin, stdout, .. } = self;
        tokio::time::timeout(wait, async {
            stdin.write_all(format!("{message}\n").as_bytes()).await?;
            receive(stdout, id).await
        })
        .await
        .map_err(|_| Slow)?
    }

    pub(super) async fn stop(mut self) {
        let _ = self.process.kill().await;
    }
}

pub(super) async fn read(program: PathBuf) -> Result<Value> {
    let started = tokio::time::Instant::now();
    let mut server = tokio::time::timeout(START, AppServer::start(program))
        .await
        .map_err(|_| Slow)??;
    let left = START.saturating_sub(started.elapsed());
    let result = server
        .request("account/rateLimits/read", None, left)
        .await
        .context("Codex did not report its limits");
    server.stop().await;
    result
}

fn codex_home() -> Result<PathBuf> {
    Ok(host::variable("CODEX_HOME").unwrap_or(host::home()?.join(".codex")))
}

fn read_limited(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "Invalid Codex login");
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The newest Codex threads on this host, from their rollout file names.
fn recent_threads(home: &Path, count: usize) -> Vec<String> {
    let mut found = Vec::new();
    let mut directories = vec![home.join("sessions")];
    // Sessions nest by year, month and day; walk the newest branches first.
    while let Some(directory) = directories.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        let mut names: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        names.sort();
        for path in names {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if path.is_dir() {
                directories.push(path);
            } else if let Some(stem) = name
                .strip_prefix("rollout-")
                .and_then(|n| n.strip_suffix(".jsonl"))
                && stem.len() >= 36
                && let Ok(id) = uuid::Uuid::parse_str(&stem[stem.len() - 36..])
            {
                found.push((name.to_owned(), id.to_string()));
            }
        }
        // Directories are pushed oldest first, so the newest is read first and
        // every later one is older than what has been found.
        if found.len() >= count {
            break;
        }
    }
    found.sort();
    found
        .into_iter()
        .rev()
        .take(count)
        .map(|(_, id)| id)
        .collect()
}

/// The ratio of dollars to credits in a usage estimate, if it has both.
pub(super) fn ratio(estimate: &Value) -> Option<f64> {
    let (mut dollars, mut credits) = (0.0, 0.0);
    for thread in estimate["threads"].as_array()? {
        let (Some(usd), Some(units)) = (
            number(&thread["estimated_usage_usd_micros"]),
            number(&thread["estimated_usage_credits_micros"]),
        ) else {
            continue;
        };
        dollars += usd;
        credits += units;
    }
    (credits > 0.0 && dollars > 0.0).then_some(dollars / credits)
}

/// What a credit costs this account, from ChatGPT's own usage estimate for its
/// recent threads. Never stored: the price belongs to the account's agreement.
pub(super) async fn rate() -> Result<Option<f64>> {
    let home = codex_home()?;
    let raw = match read_limited(&home.join("auth.json")) {
        Ok(raw) => raw,
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    #[derive(serde::Deserialize)]
    struct Login {
        tokens: Option<Tokens>,
    }
    #[derive(serde::Deserialize)]
    struct Tokens {
        access_token: Option<String>,
        account_id: Option<String>,
    }
    // Only the access token and account are kept; other fields are skipped.
    let tokens = serde_json::from_slice::<Login>(&raw)?.tokens;
    let Some(Tokens {
        access_token: Some(token),
        account_id: Some(account),
    }) = tokens
    else {
        return Ok(None);
    };
    let token = Zeroizing::new(token);
    let threads = recent_threads(&home, 5);
    if threads.is_empty() {
        return Ok(None);
    }
    let origin = http::origin("COLLIE_CHATGPT_API_ORIGIN", "https://chatgpt.com")?;
    let estimate = http::json(http::Call {
        method: Method::POST,
        url: format!("{origin}/backend-api/wham/usage/thread_usage/query"),
        token: &token,
        headers: &[("ChatGPT-Account-Id", &account)],
        body: Some(json!({"thread_ids": threads})),
    })
    .await?;
    Ok(ratio(&estimate))
}

/// The signed-in account's ID, for counting an account once across hosts.
pub(super) fn account_id() -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Login {
        tokens: Option<Account>,
    }
    #[derive(serde::Deserialize)]
    struct Account {
        account_id: Option<String>,
    }
    let raw = read_limited(&codex_home().ok()?.join("auth.json")).ok()?;
    serde_json::from_slice::<Login>(&raw)
        .ok()?
        .tokens?
        .account_id
}

/// Each usage group of a thread so far: (model, effort, speed) and its tokens,
/// with input split into uncached and cached. Cost is in credit millionths.
pub(super) fn thread_groups(result: &Value) -> Option<Vec<((String, String, String), Tokens)>> {
    let usage = result["threadUsage"].as_object()?;
    let groups = usage.get("groups")?.as_array()?;
    let count = |value: &Value| value.as_i64().filter(|n| *n >= 0).unwrap_or(0);
    let text = |value: &Value| {
        value
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(80)
            .collect::<String>()
    };
    Some(
        groups
            .iter()
            .map(|group| {
                let cached = count(&group["cachedInputTokens"]);
                let input = match group["netNewInputTokens"].as_i64() {
                    Some(n) if n >= 0 => n,
                    _ => (count(&group["inputTokens"]) - cached).max(0),
                };
                let key = (
                    text(&group["model"]),
                    text(&group["reasoningEffort"]),
                    text(&group["speed"]),
                );
                let tokens = Tokens {
                    input,
                    cached,
                    cache_write: 0,
                    output: count(&group["outputTokens"]),
                    cost: count(&group["estimatedUsageCreditsMicros"]),
                };
                (key, tokens)
            })
            .collect(),
    )
}

/// Account-wide tokens by day, from `account/usage/read`.
pub(super) fn daily_tokens(result: &Value) -> Vec<(String, i64)> {
    result["dailyUsageBuckets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|bucket| {
            let day = bucket["startDate"].as_str()?.get(..10)?;
            jiff::civil::Date::strptime("%Y-%m-%d", day).ok()?;
            Some((
                day.to_owned(),
                bucket["tokens"].as_i64().filter(|n| *n >= 0)?,
            ))
        })
        .collect()
}

pub(super) struct Rollout {
    pub modified: i64,
    /// When the thread began, from the rollout's name, in local time.
    pub started: Option<i64>,
}

/// The local thread index has a cumulative token counter even on personal
/// plans. Query only tracked IDs. Older or incompatible indexes are optional.
pub(super) fn task_totals(
    threads: &std::collections::HashSet<String>,
) -> std::collections::HashMap<String, i64> {
    let mut totals = std::collections::HashMap::new();
    let Ok(home) = codex_home() else {
        return totals;
    };
    let Ok(db) = rusqlite::Connection::open_with_flags(
        home.join("state_5.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    ) else {
        return totals;
    };
    let Ok(mut query) =
        db.prepare("SELECT tokens_used FROM threads WHERE id = ? AND tokens_used > 0")
    else {
        return totals;
    };
    for thread in threads {
        if let Ok(total) = query.query_row([thread], |row| row.get(0)) {
            totals.insert(thread.clone(), total);
        }
    }
    totals
}

/// Rollout files for the given threads, found by walking Codex's sessions.
pub(super) fn rollouts(
    threads: &std::collections::HashSet<String>,
) -> std::collections::HashMap<String, Rollout> {
    let mut found = std::collections::HashMap::new();
    let Ok(home) = codex_home() else {
        return found;
    };
    let mut directories = vec![home.join("sessions")];
    while let Some(directory) = directories.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                directories.push(path);
                continue;
            }
            let name = entry.file_name();
            let Some(stem) = name
                .to_str()
                .and_then(|n| n.strip_prefix("rollout-"))
                .and_then(|n| n.strip_suffix(".jsonl"))
            else {
                continue;
            };
            if stem.len() < 37 {
                continue;
            }
            let id = &stem[stem.len() - 36..];
            if !threads.contains(id) {
                continue;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            let started =
                jiff::civil::DateTime::strptime("%Y-%m-%dT%H-%M-%S", &stem[..stem.len() - 37])
                    .ok()
                    .and_then(|at| at.to_zoned(jiff::tz::TimeZone::system()).ok())
                    .map(|at| at.timestamp().as_second());
            found.insert(id.to_owned(), Rollout { modified, started });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn buckets_keep_codex_first_and_limit_public_fields() {
        let rows = windows(&json!({"rateLimitsByLimitId":{
            "a":{"limitName":" Model   A ","primary":{"usedPercent":false},"secondary":{"usedPercent":12.5,"windowDurationMins":20,"resetsAt":-1}},
            "codex":{"primary":{"usedPercent":100,"windowDurationMins":1440,"private":"secret"},"secondary":{"usedPercent":101}}
        }}));
        assert_eq!(
            rows,
            vec![
                json!({"label":"1d","used":100,"account_wide":true,"duration_seconds":86400,"resets_at":null}),
                json!({"label":"Model A · 20m","used":12.5,"account_wide":false,"duration_seconds":1200,"resets_at":null})
            ]
        );
    }

    fn business(used: &str) -> Value {
        // Sample figures only; real allowances and prices belong to an account.
        json!({"rateLimits": {"primary": null, "secondary": null, "individualLimit": {
            "unit": "credit", "limit": "2000", "used": used, "remainingPercent": 75,
            "resetsAt": 1_950_000_000,
        }}})
    }

    #[test]
    fn credit_allowances_show_credits_and_priced_dollars() {
        let rows = meters(&business("500.5"), Some(0.25));
        assert_eq!(rows.len(), 1);
        let spent = &rows[0];
        assert_eq!(spent["label"], "Monthly spend");
        assert!((spent["used"].as_f64().unwrap() - 25.025).abs() < 1e-9);
        assert_eq!(
            spent["amounts"],
            json!([
                {"used": 125.125, "limit": 500.0, "unit": "USD"},
                {"used": 500.5, "limit": 2000.0, "unit": "credits"},
            ])
        );
        assert_eq!(spent["resets_at"], 1_950_000_000);
        // The allowance runs for the calendar month before its reset, in UTC.
        let start = month_before(1_950_000_000).unwrap();
        assert_eq!(spent["duration_seconds"], 1_950_000_000 - start);
        let reset = jiff::Timestamp::from_second(1_950_000_000)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC);
        let began = jiff::Timestamp::from_second(start)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC);
        assert_eq!((began.day(), began.hour()), (reset.day(), reset.hour()));
        // Without a price, credits still show.
        assert_eq!(
            meters(&business("10"), None)[0]["amounts"],
            json!([{"used": 10.0, "limit": 2000.0, "unit": "credits"}])
        );
        // Plans with rolling windows keep them, and other units are not credits.
        let mut other = business("10");
        other["rateLimits"]["individualLimit"]["unit"] = json!("token");
        assert!(meters(&other, Some(1.0)).is_empty());
    }

    #[test]
    fn a_credit_price_comes_from_the_accounts_own_estimates() {
        let estimate = json!({"threads": [
            {"estimated_usage_credits_micros": 4_000_000, "estimated_usage_usd_micros": 1_000_000},
            {"estimated_usage_credits_micros": 8_000_000, "estimated_usage_usd_micros": 2_000_000},
            {"estimated_usage_credits_micros": null},
        ]});
        assert_eq!(ratio(&estimate), Some(0.25));
        assert_eq!(ratio(&json!({"threads": []})), None);
        assert_eq!(
            ratio(
                &json!({"threads": [{"estimated_usage_credits_micros": 0, "estimated_usage_usd_micros": 0}]})
            ),
            None
        );
    }

    #[test]
    fn recent_threads_come_from_the_newest_rollouts() {
        let home = tempfile::tempdir().unwrap();
        let ids = [
            (
                "2030/12/31",
                "rollout-2030-12-31T09-00-00-00000000-0000-4000-8000-000000000001.jsonl",
            ),
            (
                "2031/01/02",
                "rollout-2031-01-02T08-00-00-00000000-0000-4000-8000-000000000002.jsonl",
            ),
            (
                "2031/01/02",
                "rollout-2031-01-02T09-00-00-00000000-0000-4000-8000-000000000003.jsonl",
            ),
            ("2031/01/02", "notes.txt"),
        ];
        for (day, name) in ids {
            let directory = home.path().join("sessions").join(day);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(name), "").unwrap();
        }
        assert_eq!(
            recent_threads(home.path(), 2),
            [
                "00000000-0000-4000-8000-000000000003",
                "00000000-0000-4000-8000-000000000002",
            ]
        );
        assert_eq!(recent_threads(home.path(), 5).len(), 3);
        assert!(recent_threads(&home.path().join("missing"), 5).is_empty());
    }
}
