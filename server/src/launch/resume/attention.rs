//! A resumed conversation already has a Chat transcript before the provider
//! starts. Track this specific launch until a hook confirms the live session.
//! Keep this advisory state separate from restart eligibility and delivery.
use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::Value;
use std::collections::HashSet;

const GRACE: i64 = 15;

pub(super) fn started(db: &Connection, agent: &str) -> Result<()> {
    // Optional extension. Registration always writes launch_stamp, including
    // registration by an older hook after a server upgrade or rollback.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending_startups(
            agent TEXT PRIMARY KEY, started INTEGER NOT NULL);
         CREATE TRIGGER IF NOT EXISTS clear_pending_startup
         AFTER UPDATE OF launch_stamp,block,archived_at ON agent_sessions
         BEGIN DELETE FROM pending_startups WHERE agent=NEW.id; END;
         CREATE TRIGGER IF NOT EXISTS remove_pending_startup
         AFTER DELETE ON agent_sessions
         BEGIN DELETE FROM pending_startups WHERE agent=OLD.id; END;",
    )?;
    db.execute(
        "INSERT OR REPLACE INTO pending_startups VALUES(?,?)",
        params![agent, super::now()],
    )?;
    Ok(())
}

fn installed(db: &Connection) -> Result<bool> {
    Ok(db
        .prepare_cached(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='pending_startups'",
        )?
        .exists([])?)
}

// Some providers begin a turn without emitting SessionStart.
pub(crate) fn confirmed(db: &Connection, agent: &str) -> Result<()> {
    if installed(db)? {
        db.execute("DELETE FROM pending_startups WHERE agent=?", [agent])?;
    }
    Ok(())
}

// The normal attention feed reconciles elapsed time even without a new write.
// Use host time, including for clients with a different clock.
pub(crate) fn annotate(
    db: &Connection,
    entries: &mut [Value],
    questions: &[Value],
    now: i64,
) -> Result<()> {
    let mut delayed = HashSet::new();
    if installed(db)? {
        let mut query = db.prepare("SELECT agent FROM pending_startups WHERE started<=?")?;
        for id in query.query_map([now - GRACE], |r| r.get::<_, String>(0))? {
            delayed.insert(id?);
        }
    }
    let queued: HashSet<_> = questions
        .iter()
        .filter_map(|q| {
            let d = &q["details"]["decision"];
            if d["delivery"] != "queued" {
                return None;
            }
            let last = d["messages"].as_array()?.last()?;
            (last["role"] == "user" && last["at"].as_i64()? <= now - GRACE)
                .then_some(q["agent"].as_str()?)
        })
        .collect();
    for a in entries {
        if !a["archived_at"].is_null() || a["background_viewer"] == 1 {
            continue;
        }
        let Some(id) = a["id"].as_str() else { continue };
        if delayed.contains(id) {
            a["terminal_attention"] = "startup".into();
        } else if queued.contains(id) {
            a["terminal_attention"] = "inbox".into();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn grace_is_scoped_to_the_launch_and_only_submitted_messages() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../schema.sql"))?;
        db.execute_batch(
            "INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title)
            VALUES('a','codex','t','s','b','/','test')",
        )?;
        let check = |now, delivery: &str| -> Result<Value> {
            let mut entries = [json!({"id":"a"}), json!({"id":"b"})];
            let q = json!({"agent":"a","details":{"decision":{"delivery":delivery,"messages":[{"role":"user","at":100}]}}});
            annotate(&db, &mut entries, &[q], now)?;
            assert!(entries[1]["terminal_attention"].is_null());
            Ok(entries[0]["terminal_attention"].clone())
        };
        assert!(check(114, "queued")?.is_null());
        assert_eq!(check(115, "queued")?, "inbox");
        assert!(check(120, "notified")?.is_null());
        started(&db, "a")?;
        let at: i64 = db.query_row("SELECT started FROM pending_startups", [], |r| r.get(0))?;
        assert!(check(at + 14, "")?.is_null());
        assert_eq!(check(at + 15, "")?, "startup");
        let owner: String = db.query_row(
            include_str!("../../terminal/hooks/register.sql"),
            params![
                "new",
                "codex",
                "t",
                "s",
                "b",
                "/",
                "test",
                None::<String>,
                None::<String>,
                None::<String>,
                None::<String>,
                None::<String>,
                false,
                "same"
            ],
            |r| r.get(0),
        )?;
        assert_eq!(owner, "a");
        assert!(check(at + 20, "")?.is_null());
        started(&db, "a")?;
        confirmed(&db, "a")?;
        assert!(check(at + 25, "")?.is_null());
        Ok(())
    }
}
