use super::{Command, Status};
use crate::projection::rows;
use anyhow::{Context, Result, ensure};
use collie_protocol::reference::Reference;
use rusqlite::{Connection, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};

pub(super) fn open(root: &Path) -> Result<Connection> {
    // The agent CLI sets umask 077 before dispatch.
    crate::host::create(root)?;
    let path = root.join("retros.sqlite3");
    ensure!(!path.is_symlink(), "Expected a private retro database");
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(3))?;
    db.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS captures(
            id TEXT PRIMARY KEY, source TEXT NOT NULL, summary TEXT NOT NULL, created INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS findings(
            id INTEGER PRIMARY KEY, retro TEXT NOT NULL REFERENCES captures(id),
            pattern TEXT NOT NULL, target TEXT NOT NULL, body TEXT NOT NULL, UNIQUE(retro,pattern));
        CREATE INDEX IF NOT EXISTS by_pattern ON findings(pattern);
        CREATE TABLE IF NOT EXISTS changes(
            finding INTEGER NOT NULL REFERENCES findings(id), version INTEGER NOT NULL,
            status TEXT NOT NULL, note TEXT NOT NULL, at INTEGER NOT NULL,
            PRIMARY KEY(finding,version));
        CREATE VIEW IF NOT EXISTS learning_history AS
            SELECT f.id, f.retro, c.source,c.created,f.pattern,f.target,f.body,
                e.version,e.status,e.note,e.at,
                (SELECT count(DISTINCT other.source) FROM findings related
                 JOIN captures other ON other.id=related.retro WHERE related.pattern=f.pattern) AS sources
            FROM findings f JOIN captures c ON c.id=f.retro JOIN changes e ON e.finding=f.id
            WHERE e.version=(SELECT max(version) FROM changes WHERE finding=f.id);")?;
    Ok(db)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capture {
    source: String,
    summary: String,
    findings: Vec<Finding>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finding {
    pattern: String,
    target: String,
    bucket: String,
    category: String,
    confidence: String,
    cost: String,
    observation: String,
    recommendation: String,
    refs: Vec<String>,
}

fn slug(s: &str) -> bool {
    s.len() <= 72
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}
fn text(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 2048 && !s.chars().any(char::is_control)
}
fn local(url: &str, host: &str) -> bool {
    Reference::parse(url).is_some_and(|r| r.host == host)
}

pub(super) fn save(db: &mut Connection, host: &str, document: Value) -> Result<Value> {
    let capture: Capture = serde_json::from_value(document.clone())?;
    ensure!(
        local(&capture.source, host),
        "Use a Collie reference on this host"
    );
    ensure!(
        text(&capture.summary) && capture.findings.len() <= 7,
        "Provide a short summary and up to seven findings"
    );
    // Exact retries return the same capture, including later choices.
    let id = format!("{:x}", Sha256::digest(document.to_string()));
    let id = &id[..24];
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.execute(
        "INSERT OR IGNORE INTO captures VALUES(?,?,?,unixepoch())",
        params![id, capture.source, capture.summary],
    )? != 0
    {
        for (i, item) in capture.findings.iter().enumerate() {
            ensure!(
                slug(&item.pattern) && slug(&item.target),
                "Use lowercase hyphenated pattern and target IDs"
            );
            ensure!(
                matches!(item.bucket.as_str(), "avoid" | "add" | "stress" | "keep")
                    && matches!(
                        item.category.as_str(),
                        "judgment"
                            | "orchestration"
                            | "skill"
                            | "tooling"
                            | "ux"
                            | "reliability"
                            | "observability"
                    )
                    && matches!(item.confidence.as_str(), "high" | "medium" | "low")
                    && matches!(item.cost.as_str(), "small" | "medium" | "large"),
                "Check finding {} labels against the retro skill",
                i + 1
            );
            ensure!(
                text(&item.observation) && text(&item.recommendation),
                "Describe the observation and recommendation separately"
            );
            ensure!(
                item.refs.len() <= 12 && item.refs.iter().all(|r| local(r, host)),
                "Use up to 12 local evidence references"
            );
            tx.execute(
                "INSERT INTO findings(retro,pattern,target,body) VALUES(?,?,?,?)",
                params![
                    id,
                    item.pattern,
                    item.target,
                    document["findings"][i].to_string()
                ],
            )
            .context("Patterns must be unique within a retro")?;
            tx.execute(
                "INSERT INTO changes VALUES(?,1,'proposed','',unixepoch())",
                [tx.last_insert_rowid()],
            )?;
        }
    }
    let result = show(&tx, id)?;
    tx.commit()?;
    Ok(result)
}

pub(super) fn show(db: &Connection, id: &str) -> Result<Value> {
    let mut record = rows(db, "SELECT * FROM captures WHERE id=?", [id])?
        .pop()
        .context("Unknown retro")?;
    let mut items = rows(
        db,
        "SELECT * FROM learning_history WHERE retro=? ORDER BY id",
        [id],
    )?;
    for item in &mut items {
        crate::projection::decode(item, &["body"])?;
        item["history"] = json!(rows(
            db,
            "SELECT version,status,note,at FROM changes WHERE finding=? ORDER BY version",
            [item["id"].as_i64()]
        )?);
    }
    record["findings"] = items.into();
    Ok(record)
}

pub(super) fn list(db: &Connection, cmd: Command) -> Result<Value> {
    let Command::List {
        target,
        pattern,
        source,
        pending,
        status,
        limit,
        offset,
    } = cmd
    else {
        unreachable!()
    };
    let matches = rows(
        db,
        "SELECT id,retro,source,created,pattern,target,version,status,note,at,sources,
            json_extract(body,'$.bucket') AS bucket,json_extract(body,'$.confidence') AS confidence,
            json_extract(body,'$.recommendation') AS recommendation
        FROM learning_history WHERE (?1 IS NULL OR target=?1) AND (?2 IS NULL OR pattern=?2)
        AND (?3 IS NULL OR source=?3) AND (?4 IS NULL OR status=?4)
        AND (?5=0 OR status IN ('proposed','accepted','watching'))
        ORDER BY id DESC LIMIT ?6 OFFSET ?7",
        params![
            target,
            pattern,
            source,
            status.map(Status::name),
            pending,
            limit,
            offset
        ],
    )?;
    Ok(json!(matches))
}

pub(super) fn set(
    db: &mut Connection,
    id: i64,
    version: i64,
    next: Status,
    note: &str,
) -> Result<Value> {
    ensure!(text(note), "Give a short reason or verification note");
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (retro, current, old): (String, i64, String) = tx
        .query_row(
            "SELECT retro,version,status FROM learning_history WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .context("Unknown finding")?;
    ensure!(version == current, "Finding changed. Read the retro again.");
    ensure!(next.name() != old, "Already in that state");
    match next {
        Status::Implemented => ensure!(
            old == "accepted",
            "Only accepted findings can be implemented"
        ),
        Status::Reverted => ensure!(
            old == "implemented",
            "Only implemented findings can be reverted"
        ),
        _ => ensure!(
            old != "implemented",
            "Record a verified revert before reopening an implementation"
        ),
    }
    tx.execute(
        "INSERT INTO changes VALUES(?,?,?,?,unixepoch())",
        params![id, version + 1, next.name(), note],
    )?;
    let result = show(&tx, &retro)?;
    tx.commit()?;
    Ok(result)
}
