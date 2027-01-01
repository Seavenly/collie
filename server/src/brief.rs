//! A standup agent may publish once, from the terminal that owns the run.
pub(crate) mod document;
mod json;
pub(crate) mod research;
mod schedule;
mod source;
pub(crate) use schedule::{handle, start};

use crate::{database, notes};
use anyhow::{Context, Result, ensure};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

const REQUIRED: &str = "A run from the configured Today brief producer is required.";
const STALE: &str = "The brief run is no longer current.";
const INACTIVE: &str = "The brief run is no longer active in this terminal.";

struct Producer {
    root: PathBuf,
    skill: PathBuf,
    provider: String,
    automatic: bool,
    scheduled_research: serde_json::Value,
    scope: String,
}

fn producer() -> Result<Option<Producer>> {
    let notes::Settings { root, options } = notes::settings()?;
    if options.get("brief_provider").is_none()
        && options.get("brief_skill").is_none()
        && options["brief_automatic"] != true
    {
        return Ok(None);
    }
    ensure!(
        matches!(options["brief_provider"].as_str(), Some("claude" | "codex")),
        "Set brief_provider to claude or codex in Today settings."
    );
    ensure!(
        options
            .get("brief_automatic")
            .is_none_or(|v| v.is_boolean()),
        "Set brief_automatic to true or false in Today settings."
    );
    let missing = "Set the notes root and its relative brief_skill path in Today settings.";
    let root = root.context(missing)?;
    let skill = Path::new(options["brief_skill"].as_str().context(missing)?);
    ensure!(
        skill.file_name() == Some("SKILL.md".as_ref()),
        "brief_skill must point to a SKILL.md within the notes directory."
    );
    let parent = notes::folder(&root, skill.parent().context(missing)?)?;
    let meta = fs::statat(&parent, "SKILL.md", AtFlags::SYMLINK_NOFOLLOW)?;
    ensure!(
        fs::FileType::from_raw_mode(meta.st_mode) == fs::FileType::RegularFile,
        "The configured brief skill must be a regular file."
    );
    let scope = notes::scope(&root);
    Ok(Some(Producer {
        skill: root.join(skill),
        root,
        provider: options["brief_provider"].as_str().unwrap().to_owned(),
        automatic: options["brief_automatic"] == true,
        scheduled_research: research::settings(&options),
        scope,
    }))
}

fn write(root: &Path, day: &str, raw: &str) -> Result<()> {
    let parent = notes::folder(root, Path::new(""))?;
    match fs::mkdirat(&parent, "briefs", Mode::RWXU) {
        Ok(()) => parent.sync_all()?,
        Err(rustix::io::Errno::EXIST) => (),
        Err(err) => return Err(err.into()),
    }
    let dir = fs::openat(
        &parent,
        "briefs",
        OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
        Mode::empty(),
    )?;
    let temp = format!(".collie-brief-{}.tmp", Uuid::new_v4().simple());
    let mut file = File::from(fs::openat(
        &dir,
        temp.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let result = (|| -> Result<()> {
        file.write_all(raw.as_bytes())?;
        file.sync_all()?;
        fs::renameat(&dir, temp.as_str(), &dir, format!("{day}.json"))?;
        Ok(())
    })();
    if let Err(err) = result {
        let _ = fs::unlinkat(&dir, temp.as_str(), AtFlags::empty());
        return Err(err);
    }
    fs::fsync(dir)?;
    Ok(())
}

pub async fn publish(
    db: &mut Connection,
    id: &str,
    address: &[String; 2],
    file: &Path,
) -> Result<PathBuf> {
    let Producer { root, scope, .. } = producer()?.context(REQUIRED)?;
    ensure!(
        id.len() == 32 && id.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f')),
        REQUIRED
    );
    let day: String = db
        .query_row(
            "SELECT day FROM brief_runs WHERE id=? AND scope=?",
            params![id, scope],
            |r| r.get(0),
        )
        .optional()?
        .context(STALE)?;
    let raw = document::checked(file, &day)?;
    // A fast agent can finish before Rex has returned the new address to the
    // launcher. Never hold a transaction while waiting for that assignment.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && db
            .prepare_cached(
                "SELECT 1 FROM brief_runs WHERE id=? AND ready IS NULL
        AND coalesce(error,'')='' AND (coalesce(session,'')='' OR coalesce(block,'')='')",
            )?
            .exists([id])?
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    database::check(&tx)?;
    let now = Timestamp::now().as_second();
    let eligible = tx
        .prepare(
            "SELECT 1 FROM brief_runs WHERE id=? AND scope=? AND day=? AND session=? AND block=?
        AND ready IS NULL AND coalesce(error,'')='' AND ?-started < 2700+300*coalesce(ingest,0)",
        )?
        .exists(params![id, scope, day, address[0], address[1], now])?;
    ensure!(eligible, INACTIVE);
    write(&root, &day, &raw)?;
    let now = Timestamp::now().as_second();
    ready(&tx, id, &day, now)?;
    tx.commit()?;
    Ok(root.join("briefs").join(format!("{day}.json")))
}

fn dismiss_progress(db: &Connection, id: &str, now: i64) -> Result<()> {
    db.execute(
        "UPDATE brief_events SET dismissed=? WHERE dismissed IS NULL AND publication='today'
        AND title='Morning brief is being written' AND (session,block,at) =
        (SELECT session,block,started FROM brief_runs WHERE id=?)",
        params![now, id],
    )?;
    Ok(())
}

fn ready(db: &Connection, id: &str, day: &str, now: i64) -> Result<()> {
    if db.execute(
        "UPDATE brief_runs SET ready=?,error=NULL WHERE id=? AND ready IS NULL",
        params![now, id],
    )? > 0
    {
        dismiss_progress(db, id, now)?;
        db.execute(
            "INSERT INTO brief_events(id,title,body,level,at,day,publication)
            VALUES(?,'Morning brief ready','Open Today to read it.','success',?,?,'today')",
            params![Uuid::new_v4().simple().to_string(), now, day],
        )?;
        trim(db)?;
    }
    Ok(())
}

fn trim(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM brief_events WHERE id IN (SELECT id FROM brief_events ORDER BY at DESC,rowid DESC LIMIT -1 OFFSET 100)",[])?;
    Ok(())
}

fn run_minutes(entry: &serde_json::Value) -> i64 {
    45_i64.saturating_add(
        entry["ingest"]
            .as_i64()
            .unwrap_or_default()
            .saturating_mul(5),
    )
}

/// Return the visible run and whether this morning's inbox is still being
/// populated. Keep filesystem discovery outside the SQLite write lock.
pub(crate) fn today(
    db: &Connection,
    scope: &str,
    now: &jiff::Zoned,
) -> Result<(serde_json::Value, bool)> {
    use jiff::civil::time;
    use serde_json::json;
    let day = now.date().to_string();
    let config = producer();
    let issue = config.as_ref().err().map(ToString::to_string);
    let config = config.ok().flatten().filter(|c| c.scope == scope);
    let enabled = config.is_some();
    let mut state =
        json!({"enabled":enabled,"status":if enabled{"later"}else{"disabled"},"issue":issue});
    let row = crate::projection::rows(
        db,
        "SELECT * FROM brief_runs WHERE scope=? AND day=?",
        [scope, &day],
    )?
    .pop();
    let stamp = now.timestamp().as_second();
    if let Some(entry) = row {
        let address = schedule::address(&entry);
        let ingest = entry["ingest"].as_i64().unwrap_or(0);
        let status=if !entry["ready"].is_null() {"ready"}
            else if entry["error"].as_str().is_some_and(|s|!s.is_empty()){
                state["issue"]=entry["error"].clone();
                "failed"
            }else if !address.is_null() && db.prepare("SELECT 1 FROM active_questions WHERE session=? AND block=? AND resolved IS NULL")?
                .exists(params![entry["session"].as_str(),entry["block"].as_str()])?{"blocked"}
            else{"writing"};
        state["target"] = address;
        state["ingest"] = ingest.into();
        state["status"] = status.into();
        let hold = enabled
            && matches!(status, "writing" | "blocked")
            && ingest > 0
            && stamp.saturating_sub(entry["started"].as_i64().unwrap_or_default())
                < run_minutes(&entry).saturating_mul(60);
        return Ok((state, hold));
    }
    let mut hold = false;
    if let Some(c) = config.filter(|c| c.automatic) {
        if now.weekday().to_monday_one_offset() > 5 {
            state["issue"] = "Automatic briefs run on weekdays.".into();
        } else if now.time() >= time(16, 0, 0, 0) {
            state["issue"] = "No brief was written during today's scheduled window.".into();
        } else {
            if now.time() < time(7, 30, 0, 0) {
                state["issue"] = "Automatic briefs start at 07:30 on the Rex host.".into();
            }
            if !db
                .prepare("SELECT 1 FROM today_days WHERE root=? AND day=?")?
                .exists([scope, &day])?
                && matches!(source::signature(&c.root, &day), Ok(None))
            {
                hold = !source::pending(&c.root, stamp).is_empty();
            }
        }
    }
    Ok((state, hold))
}
