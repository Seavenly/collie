//! Update per-viewer baselines and notifications together. A failed repository
//! read cannot reset its baseline or make old feedback look new.
use crate::{database, host};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

fn post(
    db: &Connection,
    now: i64,
    pr: Option<&str>,
    title: &str,
    body: &str,
    level: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO review_events(id,pr,title,body,level,at) VALUES(?,?,?,?,?,?)",
        params![
            host::random_hex::<16>()?,
            pr,
            title,
            body.chars().take(300).collect::<String>(),
            level,
            now
        ],
    )?;
    Ok(())
}

fn feedback<'a>(value: &'a Value, cutoff: &'a str) -> impl Iterator<Item = &'a str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(move |s| *s > cutoff)
}

// Several comments can share a second. Compare multiplicities as well as dates.
fn increased(previous: &Value, current: &Value, cutoff: &str) -> bool {
    let mut counts = HashMap::new();
    for time in feedback(previous, cutoff) {
        *counts.entry(time).or_insert(0usize) += 1;
    }
    feedback(current, cutoff).any(|time| {
        let count = counts.entry(time).or_default();
        if *count == 0 {
            return true;
        }
        *count -= 1;
        false
    })
}

fn repository(
    db: &Connection,
    repo: &str,
    rows: &[Value],
    seen: &HashMap<String, String>,
    now: i64,
) -> Result<()> {
    let previous: Option<String> = db
        .query_row(
            "SELECT pulls FROM review_alert_baselines WHERE repo=?",
            [repo],
            |row| row.get(0),
        )
        .optional()?;
    let prior: Option<Value> = previous.as_deref().map(serde_json::from_str).transpose()?;
    let mut mine = json!({});
    for row in rows.iter().filter(|r| r["lane"] == "mine") {
        let key = row["key"].as_str().context("Missing PR key")?;
        let old = prior.as_ref().and_then(|v| v.get(key));
        let times = if row["feedback_times"].is_null() {
            old.map(|o| &o["feedback"]).unwrap_or(&Value::Null)
        } else {
            &row["feedback_times"]
        };
        let decision = &row["decision"];
        mine[key] = json!({"decision":decision,"feedback":times});
        if prior.is_none() {
            continue;
        }
        let cutoff = seen.get(key).map(String::as_str).unwrap_or_default();
        let count = feedback(times, cutoff).count();
        let news = old.map_or(count > 0, |o| {
            !o["feedback"].is_null() && increased(&o["feedback"], times, cutoff)
        });
        let changed = old.is_none_or(|o| o["decision"] != *decision);
        let (headline, level) = match (changed, decision.as_str()) {
            (true, Some("APPROVED")) => ("Approved", "success"),
            (true, Some("CHANGES_REQUESTED")) => ("Changes requested", "warning"),
            _ if news && old.is_some() => ("More feedback", "info"),
            _ if news => ("New feedback", "info"),
            _ => continue,
        };
        let title = row["title"].as_str().context("Missing PR title")?;
        let body = match count {
            0 => title.to_owned(),
            1 => format!("1 new comment · {title}"),
            _ => format!("{count} new comments · {title}"),
        };
        post(
            db,
            now,
            Some(key),
            &format!("{headline}: {key}"),
            &body,
            level,
        )?;
    }
    if prior.as_ref() != Some(&mine) {
        db.execute(
            "INSERT INTO review_alert_baselines(repo,pulls) VALUES(?,?)
          ON CONFLICT(repo) DO UPDATE SET pulls=excluded.pulls",
            params![repo, mine.to_string()],
        )?;
    }
    Ok(())
}

pub(super) fn record(
    root: &Path,
    config: &str,
    login: Option<&str>,
    observed: &[String],
    groups: &BTreeMap<String, Vec<Value>>,
    errors: &[String],
) -> Result<()> {
    let now = jiff::Timestamp::now().as_second();
    let mut conn = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let db = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    database::check(&db)?;
    let last = db
        .query_row(
            "SELECT viewer,failing FROM review_alert_state WHERE id=1 AND config=?",
            [config],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?;
    let viewer = login
        .or_else(|| last.as_ref().map(|v| v.0.as_str()))
        .unwrap_or_default();
    if last.as_ref().is_none_or(|v| v.0 != viewer) {
        db.execute("DELETE FROM review_alert_baselines", [])?;
    }
    match (last.as_ref().is_some_and(|v| v.1), errors.first()) {
        (false, Some(e)) => post(&db, now, None, "Review feed failing", e, "error")?,
        (true, None) => post(
            &db,
            now,
            None,
            "Review feed recovered",
            "GitHub pull requests are current again.",
            "success",
        )?,
        _ => (),
    }
    let seen = db
        .prepare("SELECT pr,cutoff FROM review_seen WHERE recorded>?")?
        .query_map([now - super::SEEN_RETENTION], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    for repo in observed {
        repository(&db, repo, &groups[repo], &seen, now)?;
    }
    db.execute("INSERT INTO review_alert_state(id,config,viewer,failing) VALUES(1,?,?,?)
        ON CONFLICT(id) DO UPDATE SET config=excluded.config,viewer=excluded.viewer,failing=excluded.failing
        WHERE config!=excluded.config OR viewer!=excluded.viewer OR failing!=excluded.failing",
        params![config,viewer,!errors.is_empty()])?;
    db.execute("DELETE FROM review_events WHERE id IN (SELECT id FROM review_events ORDER BY at DESC,rowid DESC LIMIT -1 OFFSET 200)",[])?;
    db.commit()?;
    Ok(())
}
