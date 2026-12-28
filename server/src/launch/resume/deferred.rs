//! One-shot, host-owned restart requests. Holding the same immediate transaction
//! for the final token check and terminal close makes cancellation definitive.
use super::{Agent, now, restart};
use crate::{attention::Feed, database};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

fn exists(db: &Connection) -> Result<bool> {
    Ok(db
        .prepare("SELECT 1 FROM sqlite_schema WHERE type='table' AND name='deferred_restarts'")?
        .exists([])?)
}

// This extension is optional so an older host can still open the workspace.
// Invalidate on archive, reassignment and relocation, including older writers.
fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS deferred_restarts(
        agent TEXT PRIMARY KEY, token TEXT NOT NULL UNIQUE, queued INTEGER NOT NULL);
        CREATE TRIGGER IF NOT EXISTS invalidate_deferred_restart AFTER UPDATE ON agent_sessions
        WHEN NEW.archived_at IS NOT NULL OR NEW.block IS NOT OLD.block
          OR NEW.session IS NOT OLD.session OR NEW.agent_id IS NOT OLD.agent_id
          OR NEW.provider IS NOT OLD.provider OR NEW.background_viewer != 0
        BEGIN DELETE FROM deferred_restarts WHERE agent=OLD.id; END;
        CREATE TRIGGER IF NOT EXISTS delete_deferred_restart AFTER DELETE ON agent_sessions
        BEGIN DELETE FROM deferred_restarts WHERE agent=OLD.id; END;",
    )?;
    Ok(())
}

pub(crate) fn change(db: &Connection, id: &str, data: &Value) -> Result<Value> {
    let row = Agent::get(db, id)?;
    ensure!(
        row.archived.is_none() && !row.viewer && row.ticket.is_none(),
        "Only a running agent can restart."
    );
    ensure!(
        data["session"] == row.address[0] && data["block"] == row.address[1],
        "The terminal changed. Refresh before retrying."
    );
    setup(db)?;
    match data["action"].as_str() {
        Some("queue") => {
            let token = uuid::Uuid::new_v4().simple().to_string();
            db.execute(
                "INSERT OR IGNORE INTO deferred_restarts VALUES(?,?,?)",
                params![id, token, now()],
            )?;
            Ok(json!({"queued":true}))
        }
        Some("cancel") => {
            let token = data["token"].as_str().context("Missing restart token.")?;
            ensure!(
                db.execute(
                    "DELETE FROM deferred_restarts WHERE agent=? AND token=?",
                    [id, token]
                )? == 1,
                "This restart was already canceled or started."
            );
            Ok(json!({"queued":false}))
        }
        _ => anyhow::bail!("Choose queue or cancel."),
    }
}

pub(crate) fn cli(db: &mut Connection, conversation: &str, cancel: bool) -> Result<Value> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let id: String = tx
        .query_row(
            "SELECT id FROM agent_sessions WHERE agent_id=? AND archived_at IS NULL",
            [conversation],
            |r| r.get(0),
        )
        .context("No live conversation with that ID.")?;
    let mut data = Agent::get(&tx, &id)?.target();
    if cancel {
        ensure!(exists(&tx)?, "No restart queued.");
        let token: String = tx
            .query_row(
                "SELECT token FROM deferred_restarts WHERE agent=?",
                [&id],
                |r| r.get(0),
            )
            .context("No restart queued.")?;
        data["action"] = "cancel".into();
        data["token"] = token.into();
    } else {
        data["action"] = "queue".into();
    }
    let result = change(&tx, &id, &data)?;
    tx.commit()?;
    Ok(result)
}

pub(crate) fn annotate(db: &Connection, entries: &mut [Value]) -> Result<()> {
    if !exists(db)? {
        return Ok(());
    }
    let mut stmt = db.prepare("SELECT agent,token FROM deferred_restarts")?;
    let tokens = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    for item in entries {
        if let Some(token) = item["id"].as_str().and_then(|id| tokens.get(id)) {
            item["deferred_restart"] = token.clone().into();
        }
    }
    Ok(())
}

// Include activity revision so even a short turn between probes resets the grace period.
// Open decisions survive the restart and the inbox notifies the resumed process.
// Wait only while a notice may be mid-write, since an uncertain one is never resent.
pub(super) fn current(db: &Connection, id: &str, token: &str, revision: i64) -> Result<()> {
    ensure!(db.prepare("SELECT 1 FROM deferred_restarts d JOIN agent_sessions a ON d.agent=a.id
        JOIN agent_activity p ON p.agent=a.id
        WHERE d.agent=?1 AND d.token=?2 AND p.revision=?3 AND p.phase IN ('idle','done')
        AND a.archived_at IS NULL AND a.resume_ticket IS NULL AND a.background_viewer=0
        AND NOT EXISTS (SELECT 1 FROM codex_subagents WHERE conversation=a.agent_id AND returned=0)
        AND NOT EXISTS (SELECT 1 FROM questions q JOIN question_details t ON t.question=q.id
            WHERE q.agent=a.id AND q.resolved IS NULL
            AND json_extract(t.value,'$.decision.delivery')='uncertain')")?
        .exists(params![id,token,revision])?, "Restart canceled or session changed.");
    Ok(())
}

fn tick(root: &Path, ready: &mut HashMap<String, i64>, feed: &Feed) -> Result<()> {
    let mut db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    if !exists(&db)? {
        ready.clear();
        return Ok(());
    }
    let requests = db
        .prepare(
            "SELECT d.agent,d.token,p.revision FROM deferred_restarts d
        JOIN agent_activity p ON p.agent=d.agent ORDER BY d.queued",
        )?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let previous = std::mem::take(ready);
    for (id, token, revision) in requests {
        if current(&db, &id, &token, revision).is_err() {
            continue;
        }
        let confirmed = previous.get(&token) == Some(&revision);
        // A busy provider, missing evidence or an offline Rex leaves the request queued.
        match restart::attempt(root, &mut db, &id, Some((&token, revision, confirmed))) {
            Ok(None) => {
                ready.insert(token, revision);
            }
            Ok(Some(_)) => feed.wake(),
            Err(e) => {
                if !db
                    .prepare("SELECT 1 FROM deferred_restarts WHERE token=?")?
                    .exists([token])?
                {
                    eprintln!("Deferred restart ended without launching: {e}");
                    feed.wake();
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn start(root: Arc<PathBuf>, feed: Feed) {
    tokio::spawn(async move {
        let mut ready = HashMap::new();
        loop {
            tokio::time::sleep(Duration::from_secs(12)).await;
            let root = root.clone();
            let feed = feed.clone();
            ready = tokio::task::spawn_blocking(move || {
                if let Err(e) = tick(&root, &mut ready, &feed) {
                    ready.clear();
                    eprintln!("Could not check deferred restarts: {e}");
                }
                ready
            })
            .await
            .unwrap_or_default();
        }
    });
}

// A provider may call itself idle while the user is typing. Read only the live
// screen, never scrollback. An unfamiliar layout or a nonempty prompt waits.
pub(super) fn prompt(row: &Agent) -> Result<()> {
    check_prompt(row, false)
}

pub(super) fn check_prompt(row: &Agent, allow_work: bool) -> Result<()> {
    let response = super::wait(crate::rex::call(
        "com.superlogical.terminal.format",
        json!({
            "session_id":row.address[0],"block_id":row.address[1],
            "args":{"format":"vt","trim":true,"area":{"from":{"tag":"active","x":0,"y":0}}}
        }),
    ))?;
    let content = response["content"].as_str().context("No live screen")?;
    ensure!(
        clear_input(&row.provider, content, allow_work),
        "Waiting for a clear prompt."
    );
    Ok(())
}

fn clear_input(provider: &str, screen: &str, allow_work: bool) -> bool {
    use std::sync::LazyLock;
    static ANSI: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\x1b\[[0-9;?]*[a-zA-Z]").unwrap());
    let mark = if provider == "claude" { '❯' } else { '›' };
    let lines = screen.lines().rev().take(12).collect::<Vec<_>>();
    if !allow_work
        && lines.iter().any(|line| {
            let plain = ANSI.replace_all(line, "");
            plain.contains("esc to interrupt") || plain.contains("background terminal")
        })
    {
        return false;
    }
    for (i, line) in lines.iter().enumerate() {
        let plain = ANSI.replace_all(line, "");
        if !allow_work && plain.contains("↓ to manage") {
            return false;
        }
        if !plain.trim_start().starts_with(mark) {
            continue;
        }
        if i == 0 || !ANSI.replace_all(lines[i - 1], "").trim().starts_with('─') {
            return false;
        }
        let tail = line.split_once(mark).unwrap().1;
        // Dim text is the provider's suggestion, not a submitted or typed draft.
        return ANSI.replace_all(tail, "").trim().is_empty()
            || tail
                .split_once("\x1b[2m")
                .is_some_and(|(prefix, _)| ANSI.replace_all(prefix, "").trim().is_empty());
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    fn empty_prompt(provider: &str, screen: &str) -> bool {
        clear_input(provider, screen, false)
    }

    #[test]
    fn messages_can_queue_during_work_but_never_in_a_draft() {
        for (provider, mark) in [("claude", "❯"), ("codex", "›")] {
            for status in [
                "esc to interrupt",
                "background terminal",
                "1 shell · ↓ to manage",
            ] {
                let screen = |input: &str| format!("{status}\n{mark} {input}\n─────\n{status}");
                assert!(clear_input(provider, &screen(""), true));
                assert!(!clear_input(provider, &screen("draft"), true));
                assert!(!clear_input(provider, &screen("draft\nmore"), true));
                assert!(!clear_input(provider, &screen(""), false));
            }
        }
    }

    #[test]
    fn requires_clear_input_and_no_work_indicator() {
        assert!(empty_prompt(
            "claude",
            "❯ \x1b[0m\x1b[2msuggestion\n─────\n"
        ));
        assert!(empty_prompt(
            "codex",
            "\x1b[1m›\x1b[1C\x1b[0m\x1b[2mAsk Codex\n─────\n"
        ));
        for s in [
            "❯ draft\n─────",
            "❯ draft\x1b[2mhint\n─────",
            "❯ \ncontinued draft\n─────",
            "❯ \n─────\n1 shell · ↓ to manage",
            "unknown",
        ] {
            assert!(!empty_prompt("claude", s));
        }
        assert!(!empty_prompt(
            "codex",
            "Working (esc to interrupt)\n› \n────"
        ));
    }

    #[test]
    fn cancellation_and_replacement_invalidate_observations() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../schema.sql"))?;
        db.execute_batch(
            "INSERT INTO agent_sessions (id,provider,agent_id,session,block,cwd,title)
            VALUES ('a','codex','t','s','b','/','test');
            INSERT INTO agent_activity VALUES('a','idle','turn',1,1);",
        )?;
        let request = json!({"session":"s","block":"b","action":"queue"});
        change(&db, "a", &request)?;
        let mut agents = [json!({"id":"a"})];
        annotate(&db, &mut agents)?;
        let token = agents[0]["deferred_restart"].as_str().unwrap();
        current(&db, "a", token, 1)?;
        db.execute(
            "INSERT INTO codex_subagents VALUES('t','turn','child-turn','child',0)",
            [],
        )?;
        assert!(current(&db, "a", token, 1).is_err());
        db.execute("UPDATE codex_subagents SET returned=1", [])?;
        db.execute("UPDATE agent_activity SET revision=2", [])?;
        assert!(current(&db, "a", token, 1).is_err());
        current(&db, "a", token, 2)?;
        let cancel = json!({"session":"s","block":"b","action":"cancel","token":token});
        change(&db, "a", &cancel)?;
        change(&db, "a", &request)?;
        assert!(change(&db, "a", &cancel).is_err());
        assert!(current(&db, "a", token, 2).is_err());
        db.execute("UPDATE agent_sessions SET block='replacement'", [])?;
        assert!(!db.prepare("SELECT 1 FROM deferred_restarts")?.exists([])?);
        assert!(change(&db, "a", &request).is_err());
        Ok(())
    }

    // Decisions live in SQLite and the inbox notifies the resumed process,
    // so only a notice mid-write to the old terminal holds a restart.
    #[test]
    fn open_decisions_wait_only_for_an_inflight_notice() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../schema.sql"))?;
        db.execute_batch(
            "INSERT INTO agent_sessions (id,provider,agent_id,session,block,cwd,title)
            VALUES ('a','claude','t','s','b','/','test');
            INSERT INTO agent_activity VALUES('a','idle','turn',1,1);
            INSERT INTO questions (id,session,block,event_key,body,created,agent)
            VALUES ('q','s','b','release-order','Which first?',1,'a');
            INSERT INTO question_details VALUES('q',
                '{\"decision\":{\"revision\":1,\"state\":\"open\"}}');",
        )?;
        change(&db, "a", &json!({"session":"s","block":"b","action":"queue"}))?;
        let mut agents = [json!({"id":"a"})];
        annotate(&db, &mut agents)?;
        let token = agents[0]["deferred_restart"].as_str().unwrap();
        current(&db, "a", token, 1)?;
        let mark = |state: &str| {
            db.execute(
                "UPDATE question_details SET value=json_set(value,
                '$.decision.state','answered','$.decision.delivery',?1)",
                [state],
            )
        };
        mark("queued")?;
        current(&db, "a", token, 1)?;
        mark("uncertain")?;
        assert!(current(&db, "a", token, 1).is_err());
        mark("notified")?;
        current(&db, "a", token, 1)?;
        Ok(())
    }
}
