//! Actions that can be completed in a single local transaction. Never
//! forward or replay a command after it has entered the transaction.
pub(crate) mod close;
pub(crate) mod links;
mod questions;
pub(crate) use links::coordinate;

use crate::{Service, attention::Feed, database, snapshot};
use anyhow::Result;
use axum::{
    Json,
    body::to_bytes,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::Duration};

pub enum Action {
    Close,
    Dismiss(Option<String>),
    Clear(String),
    Resolve(String),
    Decision(String),
    DeferredRestart(String),
    Seen(String),
    Rename(String),
    Link(String),
    Pull(String),
    Visibility(String),
    HideOld,
}

pub(crate) fn valid(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Action {
    pub fn route(path: &str) -> Option<Self> {
        let segments: Vec<_> = path.strip_prefix("/v1/")?.split('/').collect();
        match segments.as_slice() {
            ["terminals", "close"] => Some(Self::Close),
            ["archive", "hide-old"] => Some(Self::HideOld),
            ["notifications", "all", "dismiss"] => Some(Self::Dismiss(None)),
            [resource, id, action] if valid(id) => {
                let id = (*id).to_owned();
                Some(match (*resource, *action) {
                    ("notifications", "dismiss") => Self::Dismiss(Some(id)),
                    ("questions", "respond") => Self::Decision(id),
                    ("questions", "resolve") => Self::Resolve(id),
                    ("waits", "clear") => Self::Clear(id),
                    ("agents", "deferred-restart") => Self::DeferredRestart(id),
                    ("agents", "seen") => Self::Seen(id),
                    ("agents", "links") => Self::Link(id),
                    ("agents", "pulls") => Self::Pull(id),
                    ("agents", "name") => Self::Rename(id),
                    ("agents", "archive-visibility") => Self::Visibility(id),
                    _ => return None,
                })
            }
            _ => None,
        }
    }
}

const LIMIT: usize = 65536;
pub async fn read_object(request: Request) -> Result<Value, Response> {
    let body = tokio::time::timeout(
        Duration::from_secs(10),
        to_bytes(request.into_body(), LIMIT),
    )
    .await
    .map_err(|_| conflict("Request timed out."))?;
    let Ok(bytes) = body else {
        return Err(conflict("Invalid request length."));
    };
    if bytes.is_empty() {
        return Err(conflict("Invalid request length."));
    }
    let Ok(value @ Value::Object(_)) = serde_json::from_slice(&bytes) else {
        return Err(conflict("Expected a JSON object."));
    };
    Ok(value)
}

pub async fn handle(
    service: &Service,
    feed: Feed,
    action: Action,
    request: Request,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    if request.headers().contains_key(header::TRANSFER_ENCODING) {
        return Err(StatusCode::LENGTH_REQUIRED);
    }
    let data = if matches!(
        action,
        Action::Clear(_) | Action::Dismiss(_) | Action::Resolve(_)
    ) {
        Value::Null
    } else {
        match read_object(request).await {
            Ok(value) => value,
            Err(error) => return Ok(error),
        }
    };
    let root = service.root.clone();
    let inbox = service.inbox.clone();
    tokio::task::spawn_blocking(move || {
        let response = apply_and_notify(&root, action, data, &inbox)?;
        if response.status().is_success() {
            feed.wake();
        }
        Ok::<_, anyhow::Error>(response)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|e| {
        eprintln!("Workspace update failed: {e:#}");
        StatusCode::SERVICE_UNAVAILABLE
    })
}

fn conflict(message: &str) -> Response {
    snapshot::error(StatusCode::CONFLICT, message)
}

fn apply_and_notify(
    root: &Path,
    action: Action,
    data: Value,
    inbox: &tokio::sync::Notify,
) -> Result<Response> {
    let submitted = matches!(action, Action::Decision(_))
        && matches!(
            data["action"].as_str(),
            Some("ask" | "finish" | "now" | "send" | "notify")
        );
    let response = apply(root, action, data)?;
    if submitted && response.status().is_success() {
        inbox.notify_one();
    }
    Ok(response)
}

fn apply(root: &Path, action: Action, data: Value) -> Result<Response> {
    let mut conn = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let db = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    database::check(&db)?;
    let now = jiff::Timestamp::now().as_second();
    let mut receipt = json!({});
    let mut trail_seen = None;
    match action {
        Action::Close => {
            if let Err(error) = close::apply(&db, root, &data) {
                return Ok(conflict(&error.to_string()));
            }
        }
        Action::Link(id) => {
            if let Some(message) = links::task(&db, &id, &data, now)? {
                return Ok(conflict(message));
            }
        }
        Action::Pull(id) => {
            if let Some(message) = links::pull(&db, &id, &data, false)? {
                return Ok(conflict(message));
            }
        }
        Action::DeferredRestart(id) => {
            match crate::launch::resume::deferred::change(&db, &id, &data) {
                Ok(value) => receipt = value,
                Err(e) => return Ok(conflict(&e.to_string())),
            }
        }
        Action::Seen(id) => {
            if let Some(token) = data["trail_token"].as_str() {
                trail_seen = Some((id.clone(), token));
            }
            let Some(revision) = data["revision"]
                .as_i64()
                .filter(|r| *r > 0 || (*r == 0 && trail_seen.is_some()))
            else {
                return Ok(conflict("Invalid agent activity revision."));
            };
            db.execute(
                "UPDATE agent_activity SET phase='idle', revision=revision+1, changed_at=?
                WHERE agent=? AND revision=? AND revision>0 AND phase='done'
                AND EXISTS (SELECT 1 FROM agent_sessions WHERE id=agent AND archived_at IS NULL)",
                params![now, id, revision],
            )?;
        }
        Action::Rename(id) => {
            let name = data["name"].as_str().unwrap_or_default().trim();
            if let Some(message) = rename(&db, &id, name)? {
                return Ok(conflict(message));
            }
        }
        Action::Decision(id) => {
            if let Err(error) = crate::terminal::decisions::submit(&db, &id, &data) {
                return Ok(conflict(&error.to_string()));
            }
        }
        Action::Resolve(id) => {
            if crate::terminal::decisions::interactive(&db, &id)? {
                return Ok(conflict(
                    "Use the decision inbox to respond to or dismiss this decision.",
                ));
            }
            if !questions::resolve(&db, &id, now)? {
                return Ok(conflict(
                    "Resume this conversation before resolving its question.",
                ));
            }
        }
        Action::Clear(id) => {
            if db.prepare("SELECT id FROM waits WHERE id=?1 AND id NOT IN (SELECT id FROM active_waits WHERE id=?1)")?.exists([&id])?{
                return Ok(conflict("Resume this conversation before clearing its wait."));
            }
            db.execute("DELETE FROM waits WHERE id=?", [id])?;
        }
        Action::Dismiss(id) => dismiss(&db, id.as_deref(), now)?,
        Action::Visibility(id) => {
            let (Some(hidden), Some(expected)) =
                (data["hidden"].as_bool(), data["archived_at"].as_i64())
            else {
                return Ok(conflict(
                    "Choose an archived conversation and its visibility.",
                ));
            };
            let current = archive_state(&db, &id, now)?;
            if current.cleaning {
                return Ok(conflict(
                    "This conversation is finishing cleanup. Check Archive again shortly.",
                ));
            }
            if current.at != Some(expected) {
                return Ok(conflict(
                    "This conversation changed. Refresh Archive and try again.",
                ));
            }
            if current.starting {
                return Ok(conflict("This conversation is starting."));
            }
            if hidden {
                db.execute(
                    "INSERT OR IGNORE INTO agent_archive_hidden (agent) VALUES (?)",
                    [id],
                )?;
            } else {
                db.execute("DELETE FROM agent_archive_hidden WHERE agent=?", [id])?;
            }
        }
        Action::HideOld => {
            let Some(entries) = data["entries"]
                .as_array()
                .filter(|items| (1..=100).contains(&items.len()))
            else {
                return Ok(conflict("Choose up to 100 older archived conversations."));
            };
            let mut reviewed = BTreeMap::new();
            for entry in entries {
                let id = entry["id"].as_str().unwrap_or_default();
                let at = entry["archived_at"].as_i64().unwrap_or(-1);
                if !valid(id)
                    || !(0..=(now - database::RETENTION).max(0)).contains(&at)
                    || reviewed.insert(id, at).is_some()
                {
                    return Ok(conflict("Choose each older archived conversation once."));
                }
            }
            for (id, at) in reviewed {
                let state = archive_state(&db, id, now)?;
                if state.at != Some(at) || state.cleaning || state.starting || state.hidden {
                    return Ok(conflict(
                        "An archived conversation changed. Refresh the older entries and try again.",
                    ));
                }
                db.execute("INSERT INTO agent_archive_hidden (agent) VALUES (?)", [id])?;
            }
            receipt = json!({"hidden":entries.len()});
        }
    }
    db.commit()?;
    // Never take a workflow writer lock inside an agent transaction.
    if let Some((id, token)) = trail_seen {
        crate::workflows::handoffs::seen(root, &id, token)?;
    }
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(receipt)).into_response())
}

struct ArchiveState {
    at: Option<i64>,
    cleaning: bool,
    starting: bool,
    hidden: bool,
}

fn archive_state(db: &Connection, id: &str, now: i64) -> Result<ArchiveState> {
    Ok(db.query_row(
        "SELECT CASE WHEN a.archived_at IS NULL THEN NULL
          WHEN typeof(a.archived_at)='integer' AND a.archived_at>=0 THEN a.archived_at ELSE 0 END,
        EXISTS (SELECT 1 FROM task_cleanups WHERE agent=?1 AND completed IS NULL),
        coalesce(a.ticket_at>?2,0), EXISTS (SELECT 1 FROM agent_archive_hidden WHERE agent=?1)
        FROM (SELECT ?1 AS id) row LEFT JOIN agent_sessions a ON a.id=row.id",
        params![id, now - 30],
        |row| {
            Ok(ArchiveState {
                at: row.get(0)?,
                cleaning: row.get(1)?,
                starting: row.get(2)?,
                hidden: row.get(3)?,
            })
        },
    )?)
}

fn dismiss(db: &Connection, id: Option<&str>, now: i64) -> Result<()> {
    for table in ["wait_events", "review_events", "brief_events"] {
        db.execute(
            &format!(
                "UPDATE {table} SET dismissed=?1 WHERE dismissed IS NULL AND (?2 IS NULL OR id=?2)"
            ),
            params![now, id],
        )?;
    }
    db.execute("UPDATE question_notices SET dismissed=?1 WHERE dismissed IS NULL AND (?2 IS NULL OR question=?2)
        AND EXISTS (SELECT 1 FROM questions q WHERE q.id=question_notices.question AND q.resolved IS NULL)",params![now,id])?;
    if let Some(id) = id
        && let Some((agent, key)) = db
            .query_row(
                "SELECT agent,event_key FROM questions WHERE id=? AND kind='reply'",
                [id],
                |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        && let Some(prefix) = database::reply_batch(&key)
    {
        db.execute(
            "UPDATE question_notices SET dismissed=?1 WHERE dismissed IS NULL AND question IN
            (SELECT id FROM questions WHERE resolved IS NULL AND agent IS ?2 AND kind='reply'
            AND substr(event_key,1,length(?3))=?3)",
            params![now, agent, prefix],
        )?;
    }
    Ok(())
}

pub(crate) fn rename(db: &Connection, id: &str, name: &str) -> Result<Option<&'static str>> {
    let name = name.trim();
    if !(1..=128).contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Ok(Some("Enter a name of 1 to 128 characters."));
    }
    if db.execute(
        "UPDATE agent_sessions SET title=?,title_user_set=1 WHERE id=?",
        [name, id],
    )? == 0
    {
        return Ok(Some("Agent session is unavailable."));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_committed_submissions_leave_an_immediate_wake_permit() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut db = database::initialize(root.path())?;
        crate::terminal::decisions::batch::initialize(&mut db)?;
        let agent = "a".repeat(32);
        let question = "b".repeat(32);
        db.execute(
            "INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title)
                    VALUES(?,'codex','thread','s','b','/','test')",
            [&agent],
        )?;
        db.execute(
            "INSERT INTO questions(id,session,block,event_key,body,created,agent)
                    VALUES(?,'s','b','key','Test?',1,?)",
            [&question, &agent],
        )?;
        db.execute(
            "INSERT INTO question_details VALUES(?,?)",
            params![
                question,
                json!({"decision":{"state":"open","revision":1,"messages":[],"blocking":false}})
                    .to_string()
            ],
        )?;
        let inbox = tokio::sync::Notify::new();
        for (action, revision, success, wake) in [
            ("send", 9, false, false),
            ("stage", 1, true, false),
            ("finish", 1, true, true),
        ] {
            let token: Option<String> = db
                .query_row(
                    "SELECT token FROM decision_drafts WHERE question=?",
                    [&question],
                    |row| row.get(0),
                )
                .optional()?;
            let response = apply_and_notify(
                root.path(),
                Action::Decision(question.clone()),
                json!({"action":action,"agent":agent,"revision":revision,"text":"answer","roster":{(question.clone()):[1,token]}}),
                &inbox,
            )?;
            assert_eq!(response.status().is_success(), success, "{action}");
            assert_eq!(std::pin::pin!(inbox.notified()).enable(), wake, "{action}");
        }
        Ok(())
    }

    #[test]
    fn commands_never_create_or_change_incompatible_workspaces() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("attention.sqlite3");
        let rename = || {
            apply(
                root.path(),
                Action::Rename("one".into()),
                json!({"name":"after"}),
            )
        };
        assert!(rename().is_err());
        assert!(!path.exists());
        let db = Connection::open(&path)?;
        db.execute_batch(
            "CREATE TABLE agent_sessions(id TEXT,title TEXT,title_user_set INTEGER);
            INSERT INTO agent_sessions VALUES('one','before',0);",
        )?;
        for version in [0, 10, 12] {
            db.pragma_update(None, "user_version", version)?;
            assert!(rename().is_err());
            assert_eq!(
                db.query_row("SELECT title FROM agent_sessions", [], |r| r
                    .get::<_, String>(0))?,
                "before"
            );
        }
        Ok(())
    }
}
