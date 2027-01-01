//! Run the launch outside the write lock. A committed claim is the authority
//! for both concurrent manual requests and automatic ticks after a restart.
use super::{Producer, producer, ready, research::Sources, source, trim};
use crate::{
    Service, attention::Feed, commands, database, launch, projection::rows, rex, snapshot,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use collie_protocol::Workspace;
use jiff::{Zoned, civil::time};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{runtime::Handle, task::spawn_blocking};
use uuid::Uuid;

const CONFIGURE: &str = "Configure the Today brief producer on the Rex host and refresh Today.";
const CLOSED: &str = "The standup terminal closed before saving a brief.";
const FINISHED: &str = "The standup agent finished without saving a brief.";

fn open(root: &Path) -> Result<Connection> {
    let db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    Ok(db)
}

pub(super) fn address(entry: &Value) -> Value {
    if entry["session"].as_str().is_some_and(|s| !s.is_empty())
        && entry["block"].as_str().is_some_and(|s| !s.is_empty())
    {
        json!({"session":entry["session"],"block":entry["block"]})
    } else {
        Value::Null
    }
}

fn existing(
    db: &Connection,
    scope: &str,
    day: &str,
    automatic: bool,
    stamp: i64,
) -> Result<Option<Value>> {
    let Some(prior) = rows(
        db,
        "SELECT started,session,block,ready,error FROM brief_runs WHERE scope=? AND day=?",
        [scope, day],
    )?
    .pop() else {
        return Ok(None);
    };
    if automatic {
        return Ok(Some(Value::Null));
    }
    if prior["ready"].is_null() && prior["error"].as_str().is_none_or(str::is_empty) {
        return Ok(Some(address(&prior)));
    }
    ensure!(
        stamp.saturating_sub(prior["started"].as_i64().unwrap_or_default()) >= 60,
        "Wait one minute before writing the brief again."
    );
    Ok(None)
}

enum Claim {
    Existing(Value),
    Start {
        id: String,
        previous: Option<String>,
        ingest: Vec<String>,
    },
}

fn claim(db: &mut Connection, config: &Producer, now: &Zoned, automatic: bool) -> Result<Claim> {
    let day = now.date().to_string();
    let stamp = now.timestamp().as_second();
    let scope = &config.scope;
    if let Some(target) = existing(db, scope, &day, automatic, stamp)? {
        return Ok(Claim::Existing(target));
    }
    let baseline = source::signature(&config.root, &day)?;
    if automatic && baseline.is_some() {
        return Ok(Claim::Existing(Value::Null));
    }
    source::inbox(&config.root)?;
    let ingest = source::pending(&config.root, stamp);
    let id = Uuid::new_v4().simple().to_string();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    database::check(&tx)?;
    if let Some(target) = existing(&tx, scope, &day, automatic, stamp)? {
        return Ok(Claim::Existing(target));
    }
    if automatic && source::signature(&config.root, &day)?.is_some() {
        return Ok(Claim::Existing(Value::Null));
    }
    let previous: Option<String> = tx.query_row(
        "SELECT session FROM brief_runs WHERE scope=? AND session IS NOT NULL ORDER BY started DESC LIMIT 1",
        [scope], |r|r.get(0)
    ).optional()?;
    tx.execute("INSERT INTO brief_runs(id,scope,day,started,baseline,ingest) VALUES(?,?,?,?,?,?)
        ON CONFLICT(scope,day) DO UPDATE SET id=excluded.id,started=excluded.started,
        baseline=excluded.baseline,ingest=excluded.ingest,session=NULL,block=NULL,ready=NULL,error=NULL",
        params![id,scope,day,stamp,baseline,ingest.len()])?;
    let cutoff = now.date().checked_sub(jiff::Span::new().days(60))?;
    tx.execute(
        "DELETE FROM brief_runs WHERE scope=? AND day<?",
        params![scope, cutoff.to_string()],
    )?;
    tx.commit()?;
    Ok(Claim::Start {
        id,
        previous,
        ingest,
    })
}

fn scheduled_sources(root: &Path, selection: &Value, stamp: i64) -> (Option<Sources>, bool) {
    match Sources::selected(root, selection, stamp) {
        Ok(sources) => (sources, false),
        Err(_) => (None, true),
    }
}

fn request(
    root: &Path,
    config: &Producer,
    now: &Zoned,
    automatic: bool,
    selected: Option<Sources>,
) -> Result<Value> {
    let mut db = open(root)?;
    let stamp = now.timestamp().as_second();
    let (id, previous, ingest) = match claim(&mut db, config, now, automatic)? {
        Claim::Existing(target) => {
            ensure!(
                selected.is_none(),
                "A morning brief is already running. Its sources are unchanged."
            );
            return Ok(target);
        }
        Claim::Start {
            id,
            previous,
            ingest,
        } => (id, previous, ingest),
    };
    let mut prompt = source::prompt(config, now.date(), &id, &ingest);
    // Resolve optional scheduled evidence only after a new claim. A stale
    // or unavailable run must never suppress the usual morning brief.
    let (sources, skipped) = if automatic {
        scheduled_sources(root, &config.scheduled_research, stamp)
    } else {
        (selected, false)
    };
    if let Some(sources) = sources {
        sources.append(&mut prompt);
    }
    let launched = Handle::current().block_on(launch::standup(
        root,
        &config.provider,
        &config.root,
        now.date(),
        previous.as_deref(),
        &prompt,
    ));
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    database::check(&tx)?;
    let target = match launched {
        Ok(target) => target,
        Err(err) => {
            tx.execute(
                "UPDATE brief_runs SET error=? WHERE id=? AND ready IS NULL",
                params![format!("Could not start the standup agent. {err}"), id],
            )?;
            tx.commit()?;
            return Err(err);
        }
    };
    let session = target["session"]
        .as_str()
        .context("Missing standup session")?;
    let block = target["block"].as_str().context("Missing standup block")?;
    let updated = tx.execute(
        "UPDATE brief_runs SET session=?,block=? WHERE id=? AND ready IS NULL AND error IS NULL",
        params![session, block, id],
    )?;
    ensure!(updated == 1, super::STALE);
    tx.execute(
        "INSERT INTO brief_events(id,session,block,title,body,level,at)
        VALUES(?,?,?,'Morning brief is being written','Open the standup terminal.','info',?)",
        params![Uuid::new_v4().simple().to_string(), session, block, stamp],
    )?;
    if skipped {
        tx.execute(
            "INSERT INTO brief_events(id,title,body,level,at,day,publication)
            VALUES(?,'Morning brief skipped Research sources','The selection expired or is unavailable. The usual morning brief is running.','info',?,?,'today')",
            params![Uuid::new_v4().simple().to_string(), stamp, now.date().to_string()],
        )?;
    }
    trim(&tx)?;
    tx.commit()?;
    Ok(target)
}

fn terminal_failure(db: &Connection, target: &Value) -> Result<Option<String>> {
    let session = target["session"].as_str().context("Missing session")?;
    let block = target["block"].as_str().context("Missing block")?;
    let status=rows(db,
        "SELECT a.archived_at,p.phase FROM agent_sessions a LEFT JOIN agent_activity p ON a.id=p.agent
        WHERE a.session=? AND a.block=? ORDER BY a.rowid DESC LIMIT 1",
        [session,block]
    )?.pop().unwrap_or_default();
    if !status["archived_at"].is_null() {
        return Ok(Some(CLOSED.into()));
    }
    let process = Handle::current().block_on(async {
        if !launch::session_exists(session).await? {
            return Ok::<_, anyhow::Error>(None);
        }
        let windows = rex::call("session.list_blocks", json!({"session_id":session})).await?;
        if !windows["blocks"]
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|b| b["block_id"] == block))
        {
            return Ok(None);
        }
        Ok(Some(
            rex::call(
                "com.superlogical.terminal.process",
                json!({"session_id":session,"block_id":block,"args":{}}),
            )
            .await?,
        ))
    })?;
    let Some(process) = process else {
        return Ok(Some(CLOSED.into()));
    };
    let question = db
        .prepare("SELECT 1 FROM active_questions WHERE session=? AND block=? AND resolved IS NULL")?
        .exists([session, block])?;
    Ok((!process["last_exit"].is_null()
        || (!question && matches!(status["phase"].as_str(), Some("done" | "idle"))))
    .then(|| FINISHED.into()))
}

fn observe(db: &mut Connection, config: &Producer, entry: &Value, stamp: i64) -> Result<()> {
    let day = entry["day"].as_str().context("Missing run day")?;
    ensure!(
        day.len() == 10 && day.parse::<jiff::civil::Date>()?.to_string() == day,
        "Invalid run date"
    );
    let id = entry["id"].as_str().context("Missing run ID")?;
    if let Some(signature) = source::signature(&config.root, day)?
        && entry["baseline"] != signature
        && source::readable(&config.root, day, &signature).is_ok()
    {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        database::check(&tx)?;
        ready(&tx, id, day, stamp)?;
        tx.commit()?;
        return Ok(());
    }
    let elapsed = stamp.saturating_sub(entry["started"].as_i64().context("Missing start time")?);
    if elapsed < 60 {
        return Ok(());
    }
    let minutes = super::run_minutes(entry);
    let target = address(entry);
    let failure = if elapsed >= minutes.saturating_mul(60) {
        Some(format!(
            "The standup agent did not save a brief within {minutes} minutes."
        ))
    } else if target.is_null() {
        Some("Rex did not report the standup terminal after launch.".to_owned())
    } else {
        terminal_failure(db, &target)?
    };
    if let Some(message) = failure {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        database::check(&tx)?;
        let changed=tx.execute(
            "UPDATE brief_runs SET error=? WHERE id=? AND ready IS NULL AND session IS ? AND block IS ?",
            params![message,id,entry["session"].as_str(),entry["block"].as_str()]
        )?;
        if changed > 0 {
            super::dismiss_progress(&tx, id, stamp)?;
        }
        tx.commit()?;
    }
    Ok(())
}

fn due(now: &Zoned) -> bool {
    now.weekday().to_monday_one_offset() <= 5
        && (time(7, 30, 0, 0)..time(16, 0, 0, 0)).contains(&now.time())
}

fn tick(root: &Path, now: &Zoned) -> Result<()> {
    let Some(config) = producer()? else {
        return Ok(());
    };
    let mut db = open(root)?;
    let day = now.date().to_string();
    for entry in rows(
        &db,
        "SELECT * FROM brief_runs WHERE scope=? AND ready IS NULL AND error IS NULL AND day<=? ORDER BY day DESC",
        [&config.scope, &day],
    )? {
        if let Err(e) = observe(&mut db, &config, &entry, now.timestamp().as_second()) {
            eprintln!("Could not check standup run: {e}");
        }
    }
    if config.automatic && due(now) {
        request(root, &config, now, true, None)?;
    }
    Ok(())
}

pub(crate) fn start(root: Arc<PathBuf>) {
    tokio::spawn(async move {
        loop {
            let path = root.clone();
            match spawn_blocking(move || tick(&path, &Zoned::now())).await {
                Ok(Ok(())) => (),
                Ok(Err(error)) => eprintln!("Today brief service: {error}"),
                Err(error) => eprintln!("Today brief task stopped: {error}"),
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

pub(crate) async fn handle(
    service: &Service,
    feed: Feed,
    req: Request,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(req.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    if req.headers().contains_key(header::TRANSFER_ENCODING) {
        return Err(StatusCode::LENGTH_REQUIRED);
    }
    let data = match commands::read_object(req).await {
        Ok(v) => v,
        Err(response) => return Ok(response),
    };
    let root = service.root.clone();
    let result = spawn_blocking(move || {
        let config = producer()?.context(CONFIGURE)?;
        ensure!(data["scope"] == config.scope, CONFIGURE);
        let now = Zoned::now();
        let selected = Sources::selected(&root, &data, now.timestamp().as_second())?;
        let result = request(&root, &config, &now, false, selected);
        feed.wake();
        feed.refresh_workspace(Workspace::Today);
        result
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(match result {
        Ok(target) => Json(json!({"target":target})).into_response(),
        Err(error) => snapshot::error(StatusCode::CONFLICT, &error.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scheduled_fallback_distinguishes_unavailable_research_from_no_selection() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (sources, skipped) = scheduled_sources(root.path(), &json!({}), 1);
        assert!(sources.is_none() && !skipped);
        for key in ["research_notebook", "research_run"] {
            let selection = json!({(key):Uuid::new_v4().to_string()});
            let (sources, skipped) = scheduled_sources(root.path(), &selection, 1);
            assert!(sources.is_none() && skipped);
        }
        Ok(())
    }

    #[test]
    fn automatic_claim_checks_inbox_files_and_prior_runs() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut db = database::initialize(root.path())?;
        let config = Producer {
            root: root.path().to_owned(),
            skill: root.path().join("SKILL.md"),
            provider: "claude".into(),
            automatic: true,
            scheduled_research: json!({}),
            scope: "fixture".into(),
        };
        let now = "2026-11-23T07:30[America/New_York]".parse::<Zoned>()?;
        assert!(claim(&mut db, &config, &now, true).is_err());
        std::fs::create_dir(config.root.join("wiki"))?;
        std::fs::write(config.root.join("wiki/inbox.md"), "## Open")?;
        std::fs::create_dir(config.root.join("briefs"))?;
        let saved = config.root.join("briefs/2026-11-23.md");
        std::fs::write(&saved, "Already done")?;
        assert!(matches!(
            claim(&mut db, &config, &now, true)?,
            Claim::Existing(Value::Null)
        ));
        std::fs::remove_file(&saved)?;
        let Claim::Start { id, ingest, .. } = claim(&mut db, &config, &now, true)? else {
            panic!("Expected a standup claim")
        };
        assert!(source::prompt(&config, now.date(), &id, &ingest).contains("72-hour"));
        db.execute("UPDATE brief_runs SET error='failed'", [])?;
        assert!(matches!(
            claim(&mut db, &config, &now, true)?,
            Claim::Existing(Value::Null)
        ));
        assert!(claim(&mut db, &config, &now, false).is_err());
        let later = now.checked_add(jiff::Span::new().minutes(1))?;
        assert!(matches!(
            claim(&mut db, &config, &later, false)?,
            Claim::Start { .. }
        ));
        Ok(())
    }

    #[test]
    fn automatic_weekday_window_uses_host_clock() -> Result<()> {
        for (local, expected) in [
            ("2026-11-22T08:00", false),
            ("2026-11-23T07:29:59", false),
            ("2026-11-23T07:30", true),
            ("2026-11-27T15:59:59", true),
            ("2026-11-27T16:00", false),
            ("2026-11-28T09:00", false),
        ] {
            let now = format!("{local}[America/New_York]").parse::<Zoned>()?;
            assert_eq!(due(&now), expected, "{local}");
        }
        Ok(())
    }
}
