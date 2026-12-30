//! The user message lives in SQLite. Rex receives a count and a host-qualified reference.
//! Reserve the batch before I/O: after an ambiguous write, never submit twice.
use super::{Agent, Inspection, deferred, restart, wait};
use crate::{
    attention::Feed,
    database, rex,
    terminal::{
        decisions::{self, Delivery},
        hooks,
    },
    workflows::handoffs,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params_from_iter};
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

fn notice(host: &str, batch: &str, requests: &[(String, i64)], answers: usize) -> Result<String> {
    use collie_protocol::reference::Entity;
    let (title, entity) = if requests.len() == 1 && answers == 0 {
        (
            "Follow-up question".to_string(),
            Entity::Decision(&requests[0].0),
        )
    } else {
        let title = if answers != requests.len() {
            format!("{} responses", requests.len())
        } else if answers == 1 {
            "1 answer received".into()
        } else {
            format!("{answers} answers received")
        };
        (title, Entity::Inbox(batch))
    };
    let url = entity
        .url(host)
        .ok_or_else(|| anyhow::anyhow!("Invalid inbox reference"))?;
    Ok(format!("Collie · {title} · collie-hq inspect '{url}'"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Batch {
    activity: i64,
    session: String,
    block: String,
    conversation: String,
    trail: Option<handoffs::Notice>,
    requests: Vec<(String, i64)>,
}

// Keep discovery and the claim's recheck identical. The latter must bind
// q.agent directly so SQLite can seek questions_agent under the writer lock.
const ELIGIBLE: &str = "SELECT a.id,p.revision,a.session,a.block,a.agent_id,q.id,json_extract(d.value,'$.decision.revision')
        FROM active_questions q JOIN question_details d ON d.question=q.id
        JOIN agent_sessions a ON a.id=q.agent JOIN agent_activity p ON p.agent=a.id
        WHERE q.resolved IS NULL AND q.kind='question'
        AND json_extract(d.value,'$.decision.state') IN ('follow_up','answered')
        AND json_extract(d.value,'$.decision.delivery')='queued'";
const LIVE: &str =
    " AND a.archived_at IS NULL AND a.resume_ticket IS NULL AND a.background_viewer=0
        AND a.provider IN ('claude','codex')
        AND NOT EXISTS (SELECT 1 FROM agent_sessions other WHERE other.archived_at IS NULL
            AND other.block=a.block AND other.id<>a.id)";
const IDLE: &str =
    " AND p.phase IN ('idle','done')
        AND NOT EXISTS (SELECT 1 FROM codex_subagents WHERE conversation=a.agent_id AND returned=0)";

fn pending(db: &Connection, agent: Option<&str>) -> Result<BTreeMap<String, Batch>> {
    let filter = if agent.is_some() {
        "AND q.agent=?1"
    } else {
        ""
    };
    let sql = format!("{ELIGIBLE} {LIVE} {filter} ORDER BY a.id,q.created,q.id");
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(agent))?;
    let mut batches = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let batch = batches.entry(row.get::<_, String>(0)?).or_insert(Batch {
            activity: row.get(1)?,
            session: row.get(2)?,
            block: row.get(3)?,
            conversation: row.get(4)?,
            trail: None,
            requests: vec![],
        });
        batch.requests.push((row.get(5)?, row.get(6)?));
    }
    Ok(batches)
}

fn claim(db: &mut Connection, id: &str, batch: &Batch, host: &str) -> Result<(Agent, String)> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        pending(&tx, Some(id))?.get(id) == Some(batch),
        "Inbox changed"
    );
    let row = restart::interactive(&tx, id)?;
    decisions::delivery(&tx, &batch.requests, Delivery::Reserve)?;
    let key = decisions::batch::reserve(&tx, id, &batch.requests)?;
    let answers = tx.query_row(
        "SELECT count(*) FROM inbox_items WHERE batch=? AND state='answered'",
        [&key],
        |r| r.get(0),
    )?;
    let text = notice(host, &key, &batch.requests, answers)?;
    tx.commit()?;
    Ok((row, text))
}

fn trail_batch(db: &Connection, notice: &handoffs::Notice) -> Result<Option<Batch>> {
    use rusqlite::OptionalExtension;
    let sql = format!("SELECT p.revision,a.session,a.block,a.agent_id
        FROM agent_sessions a JOIN agent_activity p ON p.agent=a.id
        WHERE a.id=? {LIVE} {IDLE}
        AND NOT EXISTS (SELECT 1 FROM active_questions q WHERE q.agent=a.id AND q.resolved IS NULL)");
    Ok(db
        .query_row(&sql, [&notice.owner], |r| {
            Ok(Batch {
                activity: r.get(0)?,
                session: r.get(1)?,
                block: r.get(2)?,
                conversation: r.get(3)?,
                requests: vec![],
                trail: Some(notice.clone()),
            })
        })
        .optional()?)
}

fn reserve(root: &Path, db: &mut Connection, id: &str, batch: &Batch) -> Result<(Agent, String)> {
    let Some(notice) = &batch.trail else {
        return claim(db, id, batch, &crate::host::reference_id(root)?);
    };
    ensure!(
        notice.owner == id && trail_batch(db, notice)?.as_ref() == Some(batch),
        "Trail owner changed"
    );
    let row = restart::idle(db, id)?;
    notice.delivery(root, Delivery::Reserve)?;
    Ok((row, notice.message.clone()))
}

fn finish(root: &Path, db: &Connection, batch: &Batch, action: Delivery) -> Result<()> {
    match &batch.trail {
        Some(n) => n.delivery(root, action),
        None => decisions::delivery(db, &batch.requests, action),
    }
}

fn deliver(root: &Path, db: &mut Connection, id: &str, batch: &Batch) -> Result<()> {
    let message = batch.trail.is_none();
    let row = if message {
        restart::interactive(db, id).context(Hold::Input)?
    } else {
        restart::idle(db, id)?
    };
    ensure!(
        row.address == [batch.session.clone(), batch.block.clone()]
            && row.thread == batch.conversation,
        "Owner changed"
    );
    let pids = restart::running(&row, !message)?;
    let purpose = if message {
        Inspection::Message
    } else {
        Inspection::DeferredRestart
    };
    match row.inspect_for_restart(
        db,
        &super::config(&row.provider)?,
        None,
        Some(&pids),
        purpose,
    )? {
        super::Evidence::Resume => (),
        super::Evidence::Live(address) if address == row.address => (),
        _ => anyhow::bail!("Conversation moved"),
    }
    deferred::check_prompt(&row, message).context(Hold::Prompt)?;
    let (row, text) = reserve(root, db, id, batch)?;
    // Check again after reserving, in case the user started typing.
    if let Err(e) = deferred::check_prompt(&row, message) {
        finish(root, db, batch, Delivery::CancelBeforeSend)?;
        return Err(e.context(Hold::Prompt));
    }
    wait(send_notice(&row.address, &text))?;
    finish(root, db, batch, Delivery::Notified)
}

async fn send_notice(address: &[String; 2], text: &str) -> Result<()> {
    // Rex 1.0.1 exposes terminal.write. Frame the notice as a bracketed paste
    // so the provider treats the trailing Enter as submission, even in a burst.
    let data = format!("\x1b[200~{text}\x1b[201~\r");
    let reply = rex::call(
        "com.superlogical.terminal.write",
        json!({
            "session_id":address[0],"block_id":address[1],
            "args":{"data":data}
        }),
    )
    .await?;
    ensure!(
        reply["bytes_written"].as_u64() == Some(data.len() as u64),
        "Rex did not confirm the complete inbox notice"
    );
    Ok(())
}

fn trail_tick(root: &Path, previous: &mut BTreeMap<String, Batch>, feed: &Feed) -> Result<()> {
    if !hooks::briefs::explicit_only() {
        previous.clear();
        return Ok(());
    }
    let mut db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    let mut batches = BTreeMap::new();
    if let Ok(notices) = handoffs::queued(root) {
        for notice in notices {
            if !batches.contains_key(&notice.owner)
                && let Some(batch) = trail_batch(&db, &notice)?
            {
                batches.insert(notice.owner, batch);
            }
        }
    }
    for (id, batch) in &batches {
        // Two observations coalesce rapid replies and avoid interrupting a new turn.
        if previous.get(id) == Some(batch) && deliver(root, &mut db, id, batch).is_ok() {
            feed.wake();
        }
    }
    *previous = batches;
    Ok(())
}

#[derive(Debug)]
enum Hold {
    Input,
    Prompt,
}

impl std::fmt::Display for Hold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

// Publish a bounded reason, never provider diagnostics or screen contents.
// The revision and delivery guards prevent late errors from overwriting a
// newer response or making an ambiguous write eligible for replay.
fn record_hold(db: &Connection, batch: &Batch, error: &anyhow::Error) -> Result<bool> {
    let reason = match error.downcast_ref::<Hold>() {
        Some(Hold::Input) => "input",
        Some(Hold::Prompt) => "prompt",
        None => "session",
    };
    let mut changed = false;
    let mut stmt = db.prepare(
        "UPDATE question_details SET value=json_set(value,'$.decision.delivery_wait',?1)
        WHERE question=?2 AND json_extract(value,'$.decision.revision')=?3
        AND json_extract(value,'$.decision.delivery')='queued'
        AND json_extract(value,'$.decision.delivery_wait') IS NOT ?1",
    )?;
    for (id, rev) in &batch.requests {
        changed |= stmt.execute(rusqlite::params![reason, id, rev])? > 0;
    }
    Ok(changed)
}

fn scan(root: &Path) -> Result<BTreeMap<String, Batch>> {
    if !hooks::briefs::explicit_only() {
        return Ok(BTreeMap::new());
    }
    let db = database::open(root, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    database::check(&db)?;
    pending(&db, None)
}

fn dispatch(root: &Path, id: &str, batch: &Batch, feed: &Feed) -> Result<()> {
    let mut db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    match deliver(root, &mut db, id, batch) {
        Ok(()) => feed.wake(),
        Err(e) => {
            if record_hold(&db, batch, &e)? {
                feed.wake()
            }
        }
    }
    Ok(())
}

// Notify stores a permit even if a response commits during discovery. Scan on
// startup and periodically too, so a restart or blocked prompt cannot lose work.
async fn messages(root: Arc<PathBuf>, feed: Feed, wake: Arc<tokio::sync::Notify>) {
    let mut retry = tokio::time::interval(Duration::from_secs(2));
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut jobs = tokio::task::JoinSet::new();
    let mut active = BTreeMap::new();
    loop {
        tokio::select! {
            _ = wake.notified() => {},
            _ = retry.tick() => {},
            Some(result) = jobs.join_next_with_id(), if !jobs.is_empty() => {
                let key = match result {
                    Ok((key, _)) => key,
                    Err(e) => e.id(),
                };
                if active.remove(&key).is_some_and(|(_, _, again)| again) {
                    wake.notify_one();
                }
                continue;
            }
        }
        let path = root.clone();
        let batches = match tokio::task::spawn_blocking(move || scan(&path)).await {
            Ok(Ok(rows)) => rows,
            Ok(Err(e)) => {
                eprintln!("Could not check the inbox: {e:#}");
                continue;
            }
            Err(_) => continue,
        };
        for (id, batch) in batches {
            if let Some((_, prior, again)) = active.values_mut().find(|(owner, _, _)| *owner == id)
            {
                *again |= *prior != batch;
                continue;
            }
            let path = root.clone();
            let updates = feed.clone();
            let owner = id.clone();
            let prior = batch.clone();
            let job = jobs.spawn_blocking(move || {
                if let Err(e) = dispatch(&path, &owner, &batch, &updates) {
                    eprintln!("Could not deliver inbox update: {e:#}");
                }
            });
            active.insert(job.id(), (id, prior, false));
        }
    }
}

pub(crate) fn start(root: Arc<PathBuf>, feed: Feed, wake: Arc<tokio::sync::Notify>) {
    tokio::spawn(messages(root.clone(), feed.clone(), wake));
    // Trail notifications retain the idle grace period independently.
    tokio::spawn(async move {
        let mut previous = BTreeMap::new();
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let root = root.clone();
            let feed = feed.clone();
            previous = tokio::task::spawn_blocking(move || {
                if let Err(error) = trail_tick(&root, &mut previous, &feed) {
                    previous.clear();
                    eprintln!("Could not check the decision inbox: {error}");
                }
                previous
            })
            .await
            .unwrap_or_default();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires a running local Rex server"]
    async fn rex_submits_inbox_notice() -> Result<()> {
        use std::process::Command;

        // Capture one submitted line without running it as a shell command.
        let dir = tempfile::tempdir()?;
        let line = dir.path().join("line");
        let created = Command::new("rex")
            .args(["--autostart=false", "new", "--json", "--shell", "none"])
            .args([
                "--",
                "/bin/sh",
                "-c",
                r#"IFS= read -r text && printf %s "$text" > "$1""#,
                "capture",
            ])
            .arg(&line)
            .output()?;
        ensure!(created.status.success(), "Cannot create Rex test terminal");
        let info: serde_json::Value = serde_json::from_slice(&created.stdout)?;
        let session = info["session_id"].as_str().unwrap();
        let block = info["initial_windows"][0]["block_ids"][0].as_str().unwrap();
        let notice = notice("a123", &"a".repeat(32), &[("q".into(), 1)], 1)?;
        let sent = send_notice(&[session.into(), block.into()], &notice).await;
        let expected = format!("\x1b[200~{notice}\x1b[201~");
        if sent.is_ok() {
            for _ in 0..100 {
                if std::fs::read_to_string(&line).is_ok_and(|text| text == expected) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        let _ = Command::new("rex")
            .args(["--autostart=false", "kill", session])
            .output();
        sent?;
        assert_eq!(std::fs::read_to_string(line)?, expected);
        Ok(())
    }

    #[test]
    fn trail_delivery_waits_for_the_same_idle_owner_and_reserves_once() -> Result<()> {
        for provider in ["claude", "codex"] {
            let dir = tempfile::tempdir()?;
            let root = dir.path();
            let mut db = Connection::open_in_memory()?;
            db.execute_batch(include_str!("../../schema.sql"))?;
            db.execute(
                "INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title)
                VALUES('a',?,'thread','s','b','/','test')",
                [provider],
            )?;
            db.execute_batch("INSERT INTO agent_activity VALUES('a','done','x',1,1)")?;
            let notice = handoffs::test_notice(root)?;
            let batch = trail_batch(&db, &notice)?.unwrap();
            for sql in [
                "UPDATE agent_activity SET phase='working'",
                "UPDATE agent_activity SET revision=3",
                "UPDATE agent_sessions SET agent_id='another'",
                "UPDATE agent_sessions SET block='other'",
                "UPDATE agent_sessions SET background_viewer=1",
                "UPDATE agent_sessions SET archived_at=10",
                "INSERT INTO questions(id,session,block,event_key,body,created,agent)
                    VALUES('q','s','b','key','question',1,'a')",
            ] {
                db.execute_batch("SAVEPOINT test")?;
                assert_eq!(db.execute(sql, [])?, 1);
                assert!(reserve(root, &mut db, "a", &batch).is_err());
                db.execute_batch("ROLLBACK TO test; RELEASE test")?;
            }
            reserve(root, &mut db, "a", &batch)?;
            assert!(reserve(root, &mut db, "a", &batch).is_err());
            finish(root, &db, &batch, Delivery::Notified)?;
            assert!(handoffs::queued(root)?.is_empty());
        }
        Ok(())
    }

    #[test]
    fn notify_once_per_batch_and_recheck_ownership() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../schema.sql"))?;
        decisions::batch::initialize(&mut db)?;
        db.execute_batch("INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title)
            VALUES('a','codex','thread','s','b','/','test');
            INSERT INTO agent_activity VALUES('a','idle','x',1,1);
            INSERT INTO questions(id,session,block,event_key,body,created,agent)
            VALUES('q','s','b','key','question',1,'a'),('r','s','b','key2','other',2,'a');
            INSERT INTO question_details VALUES
            ('q','{\"decision\":{\"revision\":2,\"state\":\"answered\",\"delivery\":\"queued\"}}'),
            ('r','{\"decision\":{\"revision\":4,\"state\":\"follow_up\",\"delivery\":\"queued\"}}');")?;
        let batch = pending(&db, None)?.remove("a").unwrap();
        assert_eq!(batch.requests.len(), 2);
        db.execute_batch("UPDATE agent_activity SET phase='working';
            INSERT INTO codex_subagents(conversation,parent_turn,turn,child,returned) VALUES('thread','turn','sub','child',0);")?;
        assert_eq!(pending(&db, Some("a"))?.get("a"), Some(&batch));
        assert!(restart::idle(&db, "a").is_err());
        assert!(restart::interactive(&db, "a").is_ok());
        db.execute_batch("SAVEPOINT approval; INSERT INTO questions(id,session,block,event_key,body,created,agent,kind)
            VALUES('native','s','b','permission','approve',1,'a','approval');")?;
        assert!(claim(&mut db, "a", &batch, "a123").is_err());
        db.execute_batch("ROLLBACK TO approval; RELEASE approval;")?;
        for sql in [
            "UPDATE agent_activity SET revision=3",
            "UPDATE agent_sessions SET block='other'",
            "UPDATE agent_sessions SET agent_id='new'",
            "UPDATE questions SET resolved=2 WHERE id='q'",
            "UPDATE agent_sessions SET background_viewer=1",
            "UPDATE questions SET kind='approval' WHERE id='r'",
        ] {
            db.execute_batch("SAVEPOINT test")?;
            db.execute_batch(sql)?;
            assert_ne!(pending(&db, Some("a"))?.get("a"), Some(&batch));
            db.execute_batch("ROLLBACK TO test; RELEASE test")?;
        }
        db.execute_batch(r#"
            INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title)
                VALUES('b','claude','another','s','other','/','other');
            INSERT INTO agent_activity VALUES('b','done','x',1,1);
            INSERT INTO questions(id,session,block,event_key,body,created,agent)
                VALUES('other','s','other','new','other',1,'b');
            INSERT INTO question_details SELECT 'other',value FROM question_details WHERE question='q';
        "#)?;
        let other = pending(&db, None)?.remove("b").unwrap();
        let scoped = pending(&db, Some("a"))?;
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped.get("a"), Some(&batch));
        // A reply arriving after discovery invalidates the whole batch.
        db.execute_batch("INSERT INTO questions(id,session,block,event_key,body,created,agent)
            VALUES('added','s','b','new','added',2,'a');
            INSERT INTO question_details SELECT 'added',value FROM question_details WHERE question='q';")?;
        assert!(claim(&mut db, "a", &batch, "a123").is_err());
        let batch = pending(&db, Some("a"))?.remove("a").unwrap();
        assert_eq!(
            batch.requests,
            [("q".into(), 2), ("added".into(), 2), ("r".into(), 4)]
        );
        db.execute("UPDATE agent_activity SET revision=2 WHERE agent='a'", [])?;
        assert!(claim(&mut db, "a", &batch, "a123").is_err());
        let batch = pending(&db, Some("a"))?.remove("a").unwrap();
        let (_, text) = claim(&mut db, "a", &batch, "a123")?;
        assert!(text.contains("3 responses") && text.contains("collie://a123/inbox/"));
        assert!(claim(&mut db, "a", &batch, "a123").is_err());
        assert!(pending(&db, Some("a"))?.is_empty());
        decisions::delivery(&db, &batch.requests, Delivery::Notified)?;
        assert!(pending(&db, Some("a"))?.is_empty());
        assert_eq!(pending(&db, None)?.get("b"), Some(&other));
        claim(&mut db, "b", &other, "a123")?;
        assert!(pending(&db, None)?.is_empty());
        Ok(())
    }
}
