//! Page boundaries follow rowids, so newer inserts normally change only
//! the first page. The global version is checked in the same read transaction.
use super::{AGENTS, agents, archive_version, rows};
use crate::database;
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::{Value, json};

const PAGE_BYTES: usize = 3 * 1024 * 1024;

pub struct Query {
    pub version: String,
    before: Option<i64>,
    pub stable: bool,
}

pub enum Page {
    Data(Vec<u8>),
    Changed,
    TooLarge,
}

fn valid_version(version: &str) -> bool {
    let parts: Vec<_> = version.split(':').collect();
    parts.len() == 4
        && parts[0].len() == 16
        && parts[0]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && !parts[1].is_empty()
        && !parts[3].is_empty()
        && parts[1..]
            .iter()
            .all(|s| s.len() <= 19 && s.bytes().all(|b| b.is_ascii_digit()))
}

pub fn parse(query: &str) -> Result<Query, &'static str> {
    let params: Vec<_> = url::form_urlencoded::parse(query.as_bytes()).collect();
    let fields = |key: &str| {
        params
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.as_ref())
            .collect::<Vec<_>>()
    };
    let versions = fields("version");
    let cursors = fields("before");
    if versions.len() != 1 || !valid_version(versions[0]) || cursors.len() > 1 {
        return Err("Choose a specific archive version.");
    }
    let before = if let Some(s) = cursors.first() {
        let digits = s.strip_prefix('-').unwrap_or(s);
        let error = "Choose a valid archive position.";
        if digits.len() > 19 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(error);
        }
        Some(s.parse().map_err(|_| error)?)
    } else {
        None
    };
    Ok(Query {
        version: versions[0].into(),
        before,
        stable: fields("format") == ["pages-v1"],
    })
}

pub(super) fn waits(db: &Connection, page: Option<&[Value]>) -> Result<Value> {
    let ids = page.map(|agents| agents.iter().map(|agent| &agent["id"]).collect::<Vec<_>>());
    let mut result = json!({});
    let data = rows(
        db,
        "SELECT w.agent, w.note, w.result IS NOT NULL AS ready FROM waits w
        JOIN agent_sessions a ON a.id=w.agent WHERE a.archived_at IS NOT NULL
        AND (?1 IS NULL OR a.id IN (SELECT value FROM json_each(?1)))",
        [ids.map(|ids| serde_json::to_string(&ids)).transpose()?],
    )?;
    for wait in data {
        result[wait["agent"].as_str().context("Missing wait owner")?] =
            json!({"note":wait["note"],"ready":wait["ready"]==1});
    }
    Ok(result)
}

fn compact(agent: &mut Value) {
    agent
        .as_object_mut()
        .unwrap()
        .retain(|key, value| match key.as_str() {
            "archive_hidden"
            | "archive_has_cleanup"
            | "archive_can_cleanup"
            | "archive_old"
            | "archive_cleaning"
            | "background_viewer"
            | "outdated" => *value != false,
            "phase" => *value != "idle",
            "phase_revision" => *value != 0,
            "recent_notes" | "closed_requests" => !value.as_array().is_some_and(Vec::is_empty),
            _ => !value.is_null(),
        });
}

pub fn read(conn: &mut Connection, query: &Query) -> Result<Page> {
    let db = conn.transaction()?;
    database::check(&db)?;
    let now = jiff::Timestamp::now().as_second();
    if archive_version(&db, now)? != query.version {
        return Ok(Page::Changed);
    }
    let size: usize = if query.stable { 512 } else { 256 };
    // Keep a range constraint on rowid so deep archive reads can seek.
    let mut data = if let Some(before) = query.before {
        rows(
            &db,
            &format!(
                "{AGENTS} WHERE a.archived_at IS NOT NULL AND a.rowid < ? ORDER BY a.rowid DESC LIMIT ?"
            ),
            rusqlite::params![now - 30, before, size + 1],
        )?
    } else {
        rows(
            &db,
            &format!("{AGENTS} WHERE a.archived_at IS NOT NULL ORDER BY a.rowid DESC LIMIT ?"),
            rusqlite::params![now - 30, size + 1],
        )?
    };
    let mut next = None;
    if data.len() > size {
        let extra = data.pop().unwrap()["page_key"].as_i64().unwrap();
        let boundary = if query.stable {
            let width = size as i64;
            (extra.div_euclid(width) + 1) * width
        } else {
            data.last().unwrap()["page_key"].as_i64().unwrap()
        };
        data.retain(|item| item["page_key"].as_i64().unwrap() >= boundary);
        next = Some(boundary);
    }
    let keys: Vec<_> = data
        .iter()
        .map(|v| v["page_key"].as_i64().unwrap())
        .collect();
    let mut agents = agents(data, now)?;
    let mut waits = waits(&db, Some(&agents))?;
    db.commit()?;
    if !query.stable {
        return Ok(Page::Data(serde_json::to_vec(
            &json!({"agents":agents,"waits":waits,"next":next,"version":query.version}),
        )?));
    }
    agents.iter_mut().for_each(compact);
    loop {
        let bytes = serde_json::to_vec(&json!({"agents":agents,"waits":waits,"next":next}))?;
        if bytes.len() <= PAGE_BYTES {
            return Ok(Page::Data(bytes));
        }
        if agents.len() <= 1 {
            return Ok(Page::TooLarge);
        }
        agents.truncate(agents.len() / 2);
        next = Some(keys[agents.len() - 1]);
        waits
            .as_object_mut()
            .unwrap()
            .retain(|id, _| agents.iter().any(|v| v["id"] == *id));
    }
}
