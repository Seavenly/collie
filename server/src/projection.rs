//! Project the state committed by existing hooks without running migrations or
//! taking the writer lock. All DB-backed fields belong to one SQLite snapshot.
use crate::database::{self, RETENTION};
pub mod archive;
pub(crate) mod files;
pub(crate) mod notifications;
pub(crate) mod waits;

use anyhow::{Context, Result, bail};
use jiff::Zoned;
use rusqlite::{Connection, Params, types::ValueRef};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn rows(db: &Connection, query: &str, params: impl Params) -> Result<Vec<Value>> {
    let mut statement = db.prepare_cached(query)?;
    let names: Vec<String> = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut cursor = statement.query(params)?;
    let mut result = Vec::new();
    while let Some(row) = cursor.next()? {
        let mut object = serde_json::Map::new();
        for (index, name) in names.iter().enumerate() {
            let value = match row.get_ref(index)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => n.into(),
                ValueRef::Real(n) => n.into(),
                ValueRef::Text(s) => std::str::from_utf8(s)?.into(),
                ValueRef::Blob(_) => bail!("Unexpected blob in {name}"),
            };
            object.insert(name.clone(), value);
        }
        result.push(Value::Object(object));
    }
    Ok(result)
}

pub(crate) fn decode(item: &mut Value, fields: &[&str]) -> Result<()> {
    for &field in fields {
        if let Some(text) = item[field].as_str() {
            item[field] = serde_json::from_str(text).with_context(|| format!("Invalid {field}"))?;
        }
    }
    Ok(())
}

fn flags(item: &mut Value, fields: &[&str]) {
    for &field in fields {
        item[field] = (item[field].as_i64().unwrap_or_default() != 0).into();
    }
}

pub(crate) const AGENTS: &str = include_str!("projection/agents.sql");

fn agents(mut agents: Vec<Value>, now: i64) -> Result<Vec<Value>> {
    for item in &mut agents {
        decode(
            item,
            &[
                "standing",
                "delegation",
                "recent_notes",
                "closed_requests",
                "cleanup_recovery",
            ],
        )?;
        flags(
            item,
            &[
                "starting",
                "archive_can_cleanup",
                "archive_hidden",
                "archive_has_cleanup",
                "archive_cleaning",
                "background_viewer",
            ],
        );
        let archived = !item["archived_at"].is_null();
        if archived {
            let at = item["archived_at"].as_i64().unwrap_or_default().max(0);
            item["archived_at"] = at.into();
            item["archive_old"] = (at <= (now - RETENTION).max(0)).into();
        } else {
            item["archive_can_cleanup"] = false.into();
            item["archive_old"] = false.into();
        }
        if archived {
            item["outdated"] = false.into();
        }
        let obj = item.as_object_mut().unwrap();
        obj.remove("page_key");
        obj.remove("launch_stamp");
        obj.remove("conversation");
    }
    Ok(agents)
}

fn archive_version(db: &Connection, now: i64) -> Result<String> {
    Ok(db.query_row(
        "SELECT epoch || ':' || revision || ':' ||
        coalesce((SELECT max(archived_at) FROM agent_sessions
            WHERE archived_at BETWEEN 0 AND ? AND typeof(archived_at) = 'integer'), '') || ':' ||
        (SELECT count(*) FROM agent_sessions WHERE archived_at IS NOT NULL AND ticket_at > ?)
        FROM archive_revision WHERE id = 1",
        [(now - RETENTION).max(0), now - 30],
        |row| row.get(0),
    )?)
}

pub fn attention(
    connection: &mut Connection,
    root: &Path,
    runtime: &crate::runtime::Runtime,
    live: bool,
) -> Result<Value> {
    let db = connection.transaction()?;
    database::check(&db)?;
    let time = Zoned::now();
    let now = time.timestamp().as_second();
    let explicit = crate::terminal::hooks::briefs::explicit_only();
    let dependencies = if db
        .prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name='collie_dependencies'")?
        .exists([])?
    {
        rows(
            &db,
            "SELECT d.owner,d.prerequisite,d.reason,b.title
            FROM collie_dependencies d JOIN agent_sessions a ON a.id=d.owner
            JOIN agent_sessions b ON b.id=d.prerequisite
            WHERE a.archived_at IS NULL ORDER BY d.owner,d.prerequisite",
            [],
        )?
    } else {
        vec![]
    };
    let mut questions = rows(&db, include_str!("projection/questions.sql"), [])?;
    if explicit {
        questions.retain(|q| q["kind"] != "reply");
    }
    for item in &mut questions {
        flags(item, &["asynchronous"]);
        decode(item, &["review", "details"])?;
    }
    let mut links = rows(
        &db,
        if live {
            "SELECT l.id, l.agent, l.url, l.label, l.created FROM task_links l
        JOIN agent_sessions a ON a.id = l.agent AND a.archived_at IS NULL ORDER BY l.agent, l.created, l.id"
        } else {
            "SELECT id, agent, url, label, created FROM task_links ORDER BY agent, created, id"
        },
        [],
    )?;
    for link in &mut links {
        link["title"] = waits::label(&link["label"], &link["url"]);
    }
    let counts = rows(
        &db,
        "SELECT scope, updated_at, slice, brief, opened AS open, fyi, error FROM today_counts WHERE day = ?",
        [time.date().to_string()],
    )?.pop();
    let review_links = rows(
        &db,
        if live {
            "SELECT l.pr AS key, l.agent FROM agent_sessions a CROSS JOIN review_links l
        ON l.agent = a.id WHERE a.archived_at IS NULL ORDER BY l.pr, l.agent"
        } else {
            "SELECT pr AS key, agent FROM review_links ORDER BY pr, agent"
        },
        [],
    )?;
    let launches = rows(
        &db,
        "SELECT pr AS key, provider, session, block FROM review_launches ORDER BY rowid DESC",
        [],
    )?;
    let mut reports = rows(
        &db,
        "SELECT id, session, block FROM active_reports ORDER BY id",
        [],
    )?;
    let mut pages = rows(
        &db,
        "SELECT p.agent, p.path, p.seen FROM task_pages p JOIN agent_sessions a ON a.id = p.agent
        WHERE NOT ? OR a.archived_at IS NULL ORDER BY p.agent, p.seen DESC, p.created DESC, p.path",
        [live],
    )?;
    let selection = if live {
        "WHERE a.archived_at IS NULL ORDER BY a.rowid DESC"
    } else {
        "ORDER BY a.archived_at DESC, a.rowid DESC"
    };
    let mut entries = rows(&db, &format!("{AGENTS} {selection}"), [now - 30])?;
    crate::launch::resume::deferred::annotate(&db, &mut entries)?;
    crate::launch::resume::attention::annotate(&db, &mut entries, &questions, now)?;
    let waits = waits::listed(&db, &time)?;
    let notifications = notifications::alerts(&db)?;
    let (key, archive) = if live {
        ("archive_version", Value::String(archive_version(&db, now)?))
    } else {
        ("archived_waits", archive::waits(&db, None)?)
    };
    db.commit()?;
    // Slow or missing files should never prolong a SQLite read transaction.
    // The first read after a settings change can precede the counts refresh.
    // Hide rows owned by the previous notes folder. Legacy rows and config
    // errors have no scope and retain their original wire representation.
    let counts = counts.and_then(|mut row| {
        if let Some(Value::String(expected)) = row.as_object_mut()?.remove("scope") {
            crate::notes::scoped(Some(&expected)).ok()?;
        }
        Some(row)
    });
    runtime.enrich(&mut entries);
    let agents = agents(entries, now)?;
    reports.retain_mut(|item| files::report(root, item).is_some());
    pages.retain_mut(|item| files::page(item).is_some());
    let mut snapshot = json!({
        "exact_terminal_close": true, "terminal_close_preflight": true,
        "questions":questions,"waits":waits,"notifications":notifications,"today_counts":counts,
        "reports":reports,"agents":agents,"review_links":review_links,"task_links":links,
        "task_pages":pages,"review_launches":launches,(key):archive,
    });
    if !dependencies.is_empty() {
        snapshot["dependencies"] = Value::Array(dependencies);
    }
    if explicit {
        snapshot["decision_inbox"] = true.into();
    }
    Ok(snapshot)
}
