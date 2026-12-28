//! Wait commands share one transaction across CLI and HTTP. Provider lookups
//! run before the transaction and the owner is rechecked after acquiring it.
mod monitor;
mod pull;
pub use monitor::start;
pub(crate) mod reference;
mod time;
use crate::{
    Service,
    attention::Feed,
    commands::{self, links},
    database, rex, snapshot,
};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use jiff::{Timestamp, Zoned, tz::TimeZone};
use regex::Regex;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

const OWNER_CHANGED: &str = "This terminal changed conversations. Reopen Park task to save a wait.";
const WAIT_CHANGED: &str = "The wait changed. Reopen Park task to edit the current wait.";
const BAD_PR: &str = "Enter a GitHub pull request URL or owner/repository#number.";

fn found(note: &str) -> Option<&str> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"https?://[^\s<>"'`]+"#).unwrap());
    let mut raw = LINK.find(note)?.as_str().trim_end_matches(['.', ',', ';']);
    while let Some(end) = raw.chars().last() {
        let start = match end {
            ')' => '(',
            ']' => '[',
            '}' => '{',
            _ => break,
        };
        if raw.matches(end).count() <= raw.matches(start).count() {
            break;
        }
        raw = raw[..raw.len() - 1].trim_end_matches(['.', ',', ';']);
    }
    links::normalize(raw).ok()
}

fn boolean(data: &Value, key: &str, message: &'static str) -> Result<bool> {
    data.get(key)
        .map_or(Some(false), Value::as_bool)
        .context(message)
}

fn owner(db: &Connection, address: &[String; 2]) -> Result<Option<(String, PathBuf)>> {
    Ok(db
        .query_row(
            "SELECT id,cwd FROM agent_sessions WHERE session=? AND block=? AND archived_at IS NULL
        ORDER BY rowid DESC LIMIT 1",
            address.each_ref(),
            |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?))),
        )
        .optional()?)
}

fn commit(
    db: &mut Connection,
    address: [String; 2],
    data: &Value,
    pr: Option<String>,
    observed: Option<(String, PathBuf)>,
) -> Result<()> {
    let note = data
        .get("note")
        .map_or(Some(""), Value::as_str)
        .filter(|s| s.chars().count() <= 8192)
        .context("Enter a note of up to 8,192 characters.")?
        .trim();
    let link = match &data["link"] {
        Value::Null => found(note),
        Value::String(s) if s.trim().is_empty() => None,
        value => {
            Some(links::normalize(value.as_str().unwrap_or_default()).map_err(anyhow::Error::msg)?)
        }
    };
    let manual = boolean(data, "manual", "Choose whether to wait until cleared.")?;
    let keep = boolean(data, "keep_time", "Choose whether to keep the saved timer.")?;
    let timed = !data["seconds"].is_null() || !data["when"].is_null();
    let now = Zoned::now();

    let mut note = note.to_owned();
    let mut until = 0;
    let mut calendar = false;
    let mode = data["condition"].as_str();
    if keep {
        ensure!(
            !data["expected_wait"].is_null()
                && !note.is_empty()
                && !manual
                && !timed
                && pr.is_none(),
            "Keep the timer only when editing a saved timed wait."
        );
    } else if manual {
        ensure!(
            !timed && pr.is_none() && !note.is_empty(),
            "A wait until cleared needs a note and has no timer or pull request."
        );
    } else if let Some(pr) = pr.as_deref() {
        let default = mode
            .and_then(|s| reference::default_note(pr, s))
            .filter(|_| !timed)
            .context("Choose approval, merge, or any change.")?;
        if note.is_empty() {
            note = default;
        }
    } else {
        ensure!(!note.is_empty(), "Enter a note for this wait.");
        (until, calendar) = time::deadline(data, &now)?;
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    database::check(&tx)?;
    let current = owner(&tx, &address)?;
    if let Some(observed) = observed {
        ensure!(current.as_ref() == Some(&observed), OWNER_CHANGED);
    }
    let agent = current.as_ref().map(|(id, _)| id.as_str());
    if let Some(expected) = data.get("agent") {
        ensure!(expected.as_str() == agent, OWNER_CHANGED);
    }
    if let Some(expected) = data.get("expected_wait") {
        let saved=tx.query_row("SELECT id,until,calendar FROM waits WHERE agent IS ?1 AND (?1 IS NOT NULL OR (session=?2 AND block=?3))",
            params![agent,address[0],address[1]],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,bool>(2)?))).optional()?;
        ensure!(
            expected.as_str() == saved.as_ref().map(|w| w.0.as_str()),
            WAIT_CHANGED
        );
        if keep {
            (_, until, calendar) = saved.context(WAIT_CHANGED)?;
            ensure!(
                until > Timestamp::now().as_second(),
                "The timer already ended. Choose a new time or clear the wait."
            );
        }
    }
    // Each setting gets a new time-ordered ID, so the projection can say when the wait was set
    // without a schema change that older servers could not open.
    tx.execute("INSERT INTO waits(session,block,note,until,id,pr,condition,calendar,agent,link)
        VALUES (?,?,?,?,?,?,?,?,?,?) ON CONFLICT DO UPDATE SET
        note=excluded.note,until=excluded.until,id=excluded.id,pr=excluded.pr,condition=excluded.condition,
        calendar=excluded.calendar,link=excluded.link,
        baseline=CASE WHEN waits.pr=excluded.pr AND waits.result IS NULL THEN waits.baseline ELSE NULL END,
        result=NULL,watch_error=NULL",
        params![address[0],address[1],note,until,uuid::Uuid::now_v7().simple().to_string(),pr,mode,calendar,agent,link])?;
    if let Some(agent) = agent {
        if let Some(link) = link
            && let Some(message) = links::task(
                &tx,
                agent,
                &json!({"url":link}),
                now.timestamp().as_second(),
            )?
        {
            bail!(message);
        }
        if let Some(pr) = pr {
            tx.execute(
                "INSERT OR IGNORE INTO review_links (pr,agent) VALUES (?,?)",
                [&pr, agent],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub async fn cli(db: &mut Connection, conversation: Option<String>, mut data: Value) -> Result<()> {
    let address = if let Some(id) = conversation.filter(|s| !s.is_empty()) {
        let (agent,address):(String,[String;2])=db.query_row("SELECT id,session,block FROM agent_sessions WHERE agent_id=? AND archived_at IS NULL",
            [&id],|r|Ok((r.get(0)?,[r.get(1)?,r.get(2)?]))).optional()?.with_context(||format!("No live Claude or Codex session runs conversation {id}."))?;
        data["agent"] = agent.into();
        address
    } else {
        rex::terminal().await?
    };
    let pr = match data["pr"].as_str() {
        Some(pr) => Some(reference::parse(pr, Some(Path::new("."))).await?),
        None => None,
    };
    commit(db, address, &data, pr, None)
}

pub fn show(db: &Connection, address: [String; 2]) -> Result<String> {
    let Some((note, pr, condition, until, result, error)) = db
        .query_row(
            "SELECT note,pr,condition,until,result,watch_error
        FROM active_waits WHERE session=? AND block=?",
            address,
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok("This terminal has no wait.".into());
    };
    let mut lines = vec![note];
    if let Some(pr) = pr {
        let label = match condition.as_deref() {
            Some("change") => "any change",
            Some("merge") => "merge",
            _ => "approval",
        };
        lines.push(format!("{pr} · {label}"));
    } else if until == 0 {
        lines.push("Until cleared".into());
    } else if result.is_none() {
        lines.push(format!(
            "Until {}",
            Timestamp::from_second(until)?
                .to_zoned(TimeZone::system())
                .strftime("%a %b %d, %H:%M %Z")
        ));
    }
    if let Some(result) = result {
        lines.push(format!("Ready · {result}"));
    } else if let Some(error) = error {
        lines.push(error);
    }
    Ok(lines.join("\n"))
}

async fn save(service: &Service, mut data: Value) -> Result<()> {
    if data.get("condition").is_none() {
        data["condition"] = "approval".into();
    }
    let address = [
        rex::target("session", data["session"].as_str())?,
        rex::target("block", data["block"].as_str())?,
    ];
    for (key, message) in [
        ("agent", "Invalid conversation ID."),
        ("expected_wait", "Invalid wait ID."),
    ] {
        ensure!(
            data[key].is_null() || data[key].as_str().is_some_and(commands::valid),
            message
        );
    }
    let mut observed = None;
    let pr = if data["pr"].is_null() {
        None
    } else {
        let input = data["pr"].as_str().context(BAD_PR)?;
        if reference::short(input) {
            let reader = service.attention.clone();
            let root = service.root.clone();
            let address = address.clone();
            observed =
                tokio::task::spawn_blocking(move || reader.with(&root, |db| owner(db, &address)))
                    .await??;
        }
        Some(reference::parse(input, observed.as_ref().map(|(_, cwd)| cwd.as_path())).await?)
    };
    let root = service.root.clone();
    tokio::task::spawn_blocking(move || {
        let mut db = database::open(&root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        commit(&mut db, address, &data, pr, observed)
    })
    .await?
}

pub async fn handle(
    service: &Service,
    feed: Feed,
    request: Request,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    if request.headers().contains_key(header::TRANSFER_ENCODING) {
        return Err(StatusCode::LENGTH_REQUIRED);
    }
    let preview = request.uri().path() == "/v1/waits/preview";
    let data = match commands::read_object(request).await {
        Ok(value) => value,
        Err(mut response) => {
            if !preview {
                *response.status_mut() = StatusCode::BAD_REQUEST;
            }
            return Ok(response);
        }
    };
    let (status, body) = if preview {
        let value =
            time::preview(&data, &Zoned::now()).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let status = if value["message"].is_null() {
            StatusCode::OK
        } else {
            StatusCode::CONFLICT
        };
        (status, value)
    } else {
        let watch = !data["pr"].is_null();
        if let Err(error) = save(service, data).await {
            if error.is::<rusqlite::Error>() || error.is::<tokio::task::JoinError>() {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            let message = error.to_string();
            let status = if matches!(message.as_str(), OWNER_CHANGED | WAIT_CHANGED) {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            };
            return Ok(snapshot::error(status, &message));
        }
        if watch {
            service.waits.notify_one();
        }
        feed.wake();
        (StatusCode::OK, json!({}))
    };
    Ok((status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response())
}
