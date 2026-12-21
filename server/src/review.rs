//! GitHub and the local review registries publish the provider inventory.
//! Shared read markers, snoozes and open Rex terminals belong to this host.
mod alerts;
pub(crate) mod branches;
pub(crate) mod cache;
pub(crate) mod comments;
pub(crate) mod config;
pub(crate) mod feed;
mod github;
pub(crate) mod inventory;
pub(crate) mod overview;
pub(crate) mod registry;
use crate::{
    Service,
    attention::Feed,
    commands, database,
    snapshot::{self, Representation},
};
use anyhow::{Context, Result};
use axum::{
    extract::Request,
    http::{Method, StatusCode, header},
    response::Response,
};
use collie_protocol::Workspace;
use jiff::{Timestamp, Zoned, tz::TimeZone};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::Path, sync::Arc};

const SEEN_RETENTION: i64 = 30 * 86400;

pub enum Action {
    Read,
    Refresh,
    Snooze,
    Local,
    Seen,
}

impl Action {
    pub fn route(method: &Method, path: &str) -> Option<Self> {
        match (method, path) {
            (&Method::GET, "/v1/review") => Some(Self::Read),
            (&Method::POST, "/v1/review/refresh") => Some(Self::Refresh),
            (&Method::POST, "/v1/review/agent-review") => Some(Self::Local),
            (&Method::POST, "/v1/review/snooze") => Some(Self::Snooze),
            (&Method::POST, "/v1/review/seen") => Some(Self::Seen),
            _ => None,
        }
    }
}

pub async fn revision(service: &Service, reader: Arc<database::Reader>) -> Result<String> {
    let marker = (service.github.revision(), service.registry.revision());
    let root = service.root.clone();
    tokio::task::spawn_blocking(move || {
        reader.with(&root, |connection| {
            let mut hash = Sha256::new();
            hash.update(serde_json::to_vec(&marker)?);
            let db = connection.transaction()?;
            database::check(&db)?;
            let now = Timestamp::now().as_second();
            let mut query = db.prepare_cached(
                "SELECT json_array('snooze',pr,asks,until) FROM review_snoozes WHERE until>?1
            UNION ALL SELECT json_array('seen',pr,cutoff) FROM review_seen WHERE recorded>?2
            UNION ALL SELECT json_array('terminal',rowid,slug,session,block) FROM review_terminals",
            )?;
            let mut rows = query.query(params![now, now - SEEN_RETENTION])?;
            while let Some(row) = rows.next()? {
                hash.update(row.get_ref(0)?.as_bytes()?);
            }
            Ok(format!("{:x}", hash.finalize()))
        })
    })
    .await?
}

pub async fn handle(
    service: &Service,
    events: Feed,
    action: Action,
    request: Request,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    if request.headers().contains_key(header::TRANSFER_ENCODING) {
        return Err(StatusCode::LENGTH_REQUIRED);
    }
    let headers = request.headers().clone();
    let reading = matches!(action, Action::Read);
    let data = if matches!(action, Action::Snooze | Action::Seen | Action::Local) {
        match commands::read_object(request).await {
            Ok(data) => data,
            Err(response) => return Ok(response),
        }
    } else {
        Value::Null
    };
    if matches!(action, Action::Local) {
        let state = service.clone();
        let choice = data.clone();
        let result = tokio::spawn(async move {
            registry::change(
                &state,
                choice["slug"].as_str().unwrap_or_default(),
                choice["revision"].as_str().unwrap_or_default(),
                choice["operation"].as_str().unwrap_or_default(),
                None,
            )
            .await
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if let Err(e) = result {
            return Ok(snapshot::error(StatusCode::CONFLICT, &e.to_string()));
        }
    }
    service.registry.schedule(matches!(action, Action::Refresh));
    service
        .github
        .schedule(&service.root, matches!(action, Action::Refresh));
    let (snapshot, running) = service.github.snapshot();
    let root = service.root.clone();
    let registry = service.registry.clone();
    tokio::task::spawn_blocking(move || -> Result<Response> {
        let mut raw = snapshot.feed(running);
        registry.decorate(&mut raw)?;
        let response = project(&root, action, raw, &data)?;
        match response {
            Ok(bytes) => {
                if !reading {
                    events.refresh_workspace(Workspace::Review);
                }
                let representation = if reading {
                    Representation::Conditional
                } else {
                    Representation::Legacy
                };
                snapshot::response(bytes, &headers, representation)
            }
            Err(message) => Ok(snapshot::error(StatusCode::CONFLICT, &message)),
        }
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|e| {
        eprintln!("Review failed: {e:#}");
        StatusCode::SERVICE_UNAVAILABLE
    })
}

fn project(
    root: &Path,
    action: Action,
    mut feed: Value,
    data: &Value,
) -> Result<Result<Vec<u8>, String>> {
    let mut connection = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let writing = matches!(action, Action::Snooze | Action::Seen);
    let db = connection.transaction_with_behavior(if writing {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    })?;
    database::check(&db)?;
    let time = Zoned::now();
    let now = time.timestamp().as_second();
    if writing && let Some(error) = change(&db, &feed, action, data, &time)? {
        return Ok(Err(error));
    }
    let expired = decorate(&db, &mut feed, now)?;
    db.commit()?;
    // Never upgrade a shared read lock in place. A concurrent user edit wins.
    if !expired.is_empty() {
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        database::check(&tx)?;
        for (key, asks, until) in expired {
            tx.execute(
                "DELETE FROM review_snoozes WHERE pr=? AND asks=? AND until=?",
                params![key, asks, until],
            )?;
        }
        tx.commit()?;
    }
    Ok(Ok(serde_json::to_vec(&feed)?))
}

fn change(
    db: &Connection,
    feed: &Value,
    action: Action,
    data: &Value,
    time: &Zoned,
) -> Result<Option<String>> {
    let Some(key) = data["key"]
        .as_str()
        .filter(|s| !s.contains("://"))
        .and_then(commands::coordinate)
    else {
        return Ok(Some(
            "Enter a pull request as owner/repository#number.".into(),
        ));
    };
    let pulls = feed["pulls"].as_array().context("Missing pulls")?;
    let now = time.timestamp().as_second();
    if matches!(action, Action::Seen) {
        let Some(clear) = data["clear"].as_bool() else {
            return Ok(Some("Choose whether to mark or restore feedback.".into()));
        };
        db.execute(
            "DELETE FROM review_seen WHERE recorded<=?",
            [now - SEEN_RETENTION],
        )?;
        if clear {
            db.execute("DELETE FROM review_seen WHERE pr=?", [key])?;
        } else {
            let Some(times) = pulls
                .iter()
                .find(|p| p["key"] == key && p["lane"] == "mine")
                .and_then(|p| p["feedback_times"].as_array())
            else {
                return Ok(Some("Select one of your PRs with loaded feedback.".into()));
            };
            let stamp = time.timestamp().strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
            let cutoff = times
                .iter()
                .filter_map(Value::as_str)
                .fold(stamp.as_str(), std::cmp::max);
            db.execute("INSERT INTO review_seen(pr,cutoff,recorded) VALUES (?,?,?) ON CONFLICT(pr) DO UPDATE SET
                cutoff=excluded.cutoff,recorded=excluded.recorded",params![key,cutoff,now])?;
        }
    } else {
        db.execute("DELETE FROM review_snoozes WHERE until<=?", [now])?;
        if data["duration"] == "clear" {
            db.execute("DELETE FROM review_snoozes WHERE pr=?", [key])?;
            return Ok(None);
        }
        let Some(pull) = pulls
            .iter()
            .find(|p| p["key"] == key && p["lane"] == "team")
        else {
            return Ok(Some("Select a current Team PR to snooze.".into()));
        };
        if pull["held_by_bot"] == true {
            return Ok(Some(format!("{key} is held by the review bot.")));
        }
        let mut date = time.date();
        match data["duration"].as_str() {
            Some("week") => date = date.checked_add(jiff::Span::new().days(7))?,
            Some("next_workday") => {
                let days = match config::load() {
                    Ok(settings) => settings.days,
                    Err(error) => return Ok(Some(error.to_string())),
                };
                loop {
                    date = date.tomorrow()?;
                    if days.contains(&i64::from(date.weekday().to_monday_one_offset())) {
                        break;
                    }
                }
            }
            _ => return Ok(Some("Choose the next working day or one week.".into())),
        }
        let until = date
            .at(0, 0, 0, 0)
            .to_zoned(time.time_zone().clone())?
            .timestamp()
            .as_second();
        db.execute(
            "INSERT INTO review_snoozes(pr,asks,until) VALUES (?,?,?) ON CONFLICT(pr) DO UPDATE SET
            asks=excluded.asks,until=excluded.until",
            params![key, serde_json::to_string(&pull["reasons"])?, until],
        )?;
    }
    Ok(None)
}

type Snooze = (String, String, i64);
fn decorate(db: &Connection, feed: &mut Value, now: i64) -> Result<Vec<Snooze>> {
    let snoozes = db
        .prepare("SELECT pr,asks,until FROM review_snoozes WHERE until>?")?
        .query_map([now], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, String>(1)?, row.get::<_, i64>(2)?),
            ))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let seen = db
        .prepare("SELECT pr,cutoff FROM review_seen WHERE recorded>?")?
        .query_map([now - SEEN_RETENTION], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let mut expired = vec![];
    for pull in feed["pulls"].as_array_mut().context("Missing pulls")? {
        let key = pull["key"].as_str().context("Missing PR key")?.to_owned();
        pull["updated_at"] = json!(
            pull["updated"]
                .as_str()
                .and_then(|s| s.parse::<Timestamp>().ok())
                .map(|t| t.as_second().max(0))
        );
        if pull["lane"] == "team"
            && let Some((asks, until)) = snoozes.get(&key)
        {
            let saved: Vec<Value> = serde_json::from_str(asks)?;
            if pull["reasons"]
                .as_array()
                .context("Missing reasons")?
                .iter()
                .all(|r| saved.contains(r))
            {
                pull["snoozed_until"] = Timestamp::from_second(*until)?
                    .to_zoned(TimeZone::system())
                    .strftime("%a %b %d")
                    .to_string()
                    .into();
            } else {
                expired.push((key.clone(), asks.clone(), *until));
            }
        }
        if let Some(times) = pull.as_object_mut().unwrap().remove("feedback_times") {
            let cutoff = seen.get(&key).map(String::as_str);
            pull["unanswered"] = json!(
                times
                    .as_array()
                    .context("Invalid feedback times")?
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|s| *s > cutoff.unwrap_or_default())
                    .count()
            );
            pull["has_seen_mark"] = cutoff.is_some().into();
            if let Some(cutoff) = cutoff {
                pull["feedback_seen_at"] = cutoff.into();
            }
        }
    }
    let mut diffs = Vec::new();
    let mut terminals = Vec::new();
    let mut query = db.prepare(
        "SELECT slug,session,block FROM review_terminals
        WHERE slug NOT GLOB 'branch-review:*' ORDER BY rowid DESC LIMIT 512",
    )?;
    for row in query.query_map([], |row| {
        Ok(json!({"session":row.get::<_,String>(1)?,"block":row.get::<_,String>(2)?}))
    })? {
        terminals.push(row?);
    }
    let mut query = db.prepare(
        "SELECT slug,session,block FROM review_terminals
        WHERE slug GLOB '*/*/pr/[1-9]*' ORDER BY rowid DESC LIMIT 512",
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let slug: String = row.get(0)?;
        let slug = slug.strip_prefix("gh:").unwrap_or(&slug);
        if let Some((repo, number)) = slug.split_once("/pr/")
            && !repo.contains("://")
            && let Some(key) = commands::coordinate(&format!("{repo}#{number}"))
        {
            diffs.push(json!({"key":key,"session":row.get::<_,String>(1)?,"block":row.get::<_,String>(2)?}));
        }
    }
    feed["open_diffs"] = Value::Array(diffs);
    feed["review_terminals"] = Value::Array(terminals);
    Ok(expired)
}
