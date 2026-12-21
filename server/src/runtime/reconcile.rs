//! Read the entire observed catalog before writing anything. Rex can move a
//! pane between listing sessions and listing blocks, so a lost address always
//! requires a second lookup by block ID.
use crate::{commands::close, database, rex, terminal::hooks};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    path::Path,
};
use tokio::task::JoinSet;

type Address = [String; 2];
type Positions = HashMap<Address, Option<usize>>;
type Destinations = HashMap<String, String>;

struct Entry {
    address: Address,
    agent: Option<String>,
    generation: i64,
    pull: Option<String>,
    provider: Option<String>,
}

fn tracked(db: &Connection) -> Result<Vec<Entry>> {
    let mut query = db.prepare(
        "SELECT session,block,id,last_archived_at,NULL,NULL
        FROM agent_sessions WHERE archived_at IS NULL
        UNION ALL SELECT session,block,NULL,0,pr,provider FROM review_launches",
    )?;
    Ok(query
        .query_map([], |r| {
            Ok(Entry {
                address: [r.get(0)?, r.get(1)?],
                agent: r.get(2)?,
                generation: r.get(3)?,
                pull: r.get(4)?,
                provider: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

async fn describe(session: String, tracked: bool) -> Result<Positions> {
    let target = json!({"session_id":session});
    let reply = rex::call("session.list_blocks", target.clone()).await?;
    let blocks = reply["blocks"].as_array().context("Missing Rex blocks")?;
    let mut order = HashMap::new();
    if tracked
        && let Ok(view) = rex::call("session.view", target).await
        && let Some(windows) = view["windows"].as_array()
    {
        for (i, w) in windows.iter().enumerate() {
            if let Some(id) = w["window_id"].as_str() {
                order.insert(id.to_owned(), i);
            }
        }
    }
    let mut positions = HashMap::new();
    for block in blocks {
        let id = rex::target("block", block["block_id"].as_str())?;
        let position = block["window_id"]
            .as_str()
            .and_then(|w| order.get(w))
            .copied();
        ensure!(
            positions.insert([session.clone(), id], position).is_none(),
            "Duplicate Rex block"
        );
    }
    Ok(positions)
}

async fn positions(entries: &[Entry]) -> Result<Positions> {
    let sessions = rex::call("session.list", json!({})).await?;
    let mut live = HashSet::new();
    for session in sessions["sessions"]
        .as_array()
        .context("Missing Rex sessions")?
    {
        live.insert(rex::target("session", session["session_id"].as_str())?);
    }
    let mut needed = HashMap::new();
    for row in entries {
        let [session, _] = &row.address;
        if live.contains(session) {
            *needed.entry(session.clone()).or_insert(false) |= row.agent.is_some();
        }
    }
    let mut tasks = JoinSet::new();
    let mut result = Positions::new();
    for (session, tracked) in needed {
        if tasks.len() >= 6
            && let Some(next) = tasks.join_next().await
        {
            result.extend(next??);
        }
        tasks.spawn(describe(session, tracked));
    }
    while let Some(next) = tasks.join_next().await {
        result.extend(next??);
    }
    Ok(result)
}

fn resolved(queries: &[&str], reply: &Value) -> Result<Destinations> {
    let error = "Incomplete Rex block resolution";
    let rows = reply["results"].as_array().context(error)?;
    ensure!(queries.len() == rows.len(), error);
    let mut result = HashMap::new();
    for (&query, row) in queries.iter().zip(rows) {
        ensure!(row["query"] == query, error);
        if row["status"] == "not_found" {
            continue;
        }
        let target = &row["target"];
        ensure!(
            row["status"] == "resolved" && target["kind"] == "session",
            error
        );
        result.insert(
            query.into(),
            rex::target("session", target["session_id"].as_str())?,
        );
    }
    Ok(result)
}

async fn destinations(entries: &[Entry], present: &Positions) -> Result<Destinations> {
    let missing = entries
        .iter()
        .filter(|e| !present.contains_key(&e.address))
        .map(|e| e.address[1].as_str())
        .collect::<BTreeSet<_>>();
    let mut result = HashMap::new();
    for queries in missing.into_iter().collect::<Vec<_>>().chunks(32) {
        let reply = rex::call(
            "target.resolve",
            json!({"kinds":["session"],"queries":queries}),
        )
        .await?;
        result.extend(resolved(queries, &reply)?);
    }
    Ok(result)
}

fn update_pending(db: &Connection, row: &Entry, destination: Option<&String>) -> Result<()> {
    let [session, block] = &row.address;
    if let Some(target) = destination {
        db.execute("UPDATE OR IGNORE review_launches SET session=? WHERE session=? AND block=? AND pr=? AND provider=?",
            params![target,session,block,row.pull,row.provider])?;
    } else {
        db.execute(
            "DELETE FROM review_launches WHERE session=? AND block=? AND pr=? AND provider=?",
            params![session, block, row.pull, row.provider],
        )?;
    }
    Ok(())
}

fn apply(
    root: &Path,
    db: &Connection,
    entries: &[Entry],
    present: &Positions,
    destinations: &Destinations,
) -> Result<()> {
    let mut markers = Vec::new();
    for row in entries {
        let [session, block] = &row.address;
        let destination = destinations.get(block);
        let Some(agent) = &row.agent else {
            if !present.contains_key(&row.address) {
                update_pending(db, row, destination)?;
            }
            continue;
        };
        if let Some(position) = present.get(&row.address) {
            if let Some(position) = position {
                db.execute("UPDATE agent_sessions SET window_position=?1 WHERE id=?2 AND session=?3 AND block=?4
                    AND archived_at IS NULL AND last_archived_at=?5 AND window_position IS NOT ?1
                    AND NOT EXISTS(SELECT 1 FROM task_cleanups WHERE agent=?2 AND completed IS NULL)",
                    params![position,agent,session,block,row.generation])?;
            }
            continue;
        }
        if destination == Some(session)
            || !db
                .prepare_cached(
                    "SELECT 1 FROM agent_sessions
            WHERE id=?1 AND session=?2 AND block=?3 AND last_archived_at=?4 AND archived_at IS NULL
            AND NOT EXISTS(SELECT 1 FROM task_cleanups WHERE agent=?1 AND completed IS NULL)",
                )?
                .exists(params![agent, session, block, row.generation])?
        {
            continue;
        }
        if let Some(target) = destination {
            db.execute(
                "UPDATE agent_sessions SET session=?,window_position=NULL WHERE id=?",
                [target, agent],
            )?;
            hooks::relocate(db, agent, &[target.clone(), block.clone()])?;
            db.execute(
                "UPDATE review_tasks SET session=? WHERE session=? AND block=?",
                [target, session, block],
            )?;
        } else {
            close::archive(db, agent, &row.address, None)?;
        }
        markers.push((&row.address, destination));
    }
    // Only touch marker paths after all database statements have succeeded,
    // while the same write lock still excludes new provider registrations.
    for (address, destination) in markers {
        if let Some(target) = destination {
            let to = [target.clone(), address[1].clone()].join("_");
            for folder in ["claude-permissions", "codex-permissions"] {
                let dir = root.join(folder);
                if let Err(e) = fs::rename(dir.join(address.join("_")), dir.join(&to))
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(e.into());
                }
            }
        } else {
            hooks::remove_markers(root, address)?;
        }
    }
    Ok(())
}

pub(super) async fn run(root: &Path) -> Result<()> {
    let mut entries = database::with_connection(root, tracked).await?;
    // An unparseable legacy address must neither be archived nor prevent
    // reconciliation of unrelated, fully qualified Rex blocks.
    entries.retain(|e| {
        ["session", "block"]
            .iter()
            .zip(&e.address)
            .all(|(kind, id)| rex::target(kind, Some(id)).is_ok_and(|target| target == *id))
    });
    if entries.is_empty() {
        return Ok(());
    }
    let present = positions(&entries).await?;
    let destinations = destinations(&entries, &present).await?;
    let root = root.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut db = database::open(&root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        database::check(&tx)?;
        apply(&root, &tx, &entries, &present, &destinations)?;
        tx.commit()?;
        Ok(())
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_or_ambiguous_resolution_cannot_confirm_a_close() {
        let gone = json!({"query":"a","status":"not_found"});
        for other in [
            json!({"query":"b","status":"ambiguous"}),
            gone.clone(),
            json!({"query":"b","status":"resolved","target":{"kind":"block"}}),
        ] {
            assert!(resolved(&["a", "b"], &json!({"results":[gone,other]})).is_err());
        }
        assert!(resolved(&["a", "b"], &json!({"results":[gone]})).is_err());
        assert!(
            resolved(&["a"], &json!({"results":[gone]}))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn relocate_pending_reviews_and_attention_only_for_the_observed_generation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let mut db = database::initialize(root)?;
        db.execute_batch("INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title) VALUES
            ('agent','claude','thread','s','b','/','Task'),
            ('fresh','codex','new','s','c','/','Reopened'),
            ('busy','codex','clean','s','d','/','Cleaning');
            INSERT INTO review_launches VALUES('org/repo#7','claude','s','b');
            INSERT INTO waits(session,block,note,until,id,agent) VALUES('s','b','Wait',0,'w','agent');
            INSERT INTO questions(id,session,block,event_key,body,created,kind,agent)
              VALUES('q','s','b','k','Allow?',1,'approval','agent');")?;
        let observed = tracked(&db)?;
        let markers = root.join("claude-permissions");
        fs::create_dir(&markers)?;
        fs::write(markers.join("s_b"), "")?;
        db.execute_batch(
            "UPDATE agent_sessions SET last_archived_at=1 WHERE id='fresh';
            INSERT INTO task_cleanups VALUES('run','busy','s','d','{}',NULL)",
        )?;
        let tx = db.transaction()?;
        apply(
            root,
            &tx,
            &observed,
            &Positions::new(),
            &HashMap::from([("b".into(), "other".into())]),
        )?;
        tx.commit()?;
        assert!(markers.join("other_b").exists());
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM agent_sessions WHERE archived_at IS NULL",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            3
        );
        for table in ["waits", "questions", "review_launches", "agent_sessions"] {
            assert_eq!(
                db.query_row(
                    &format!("SELECT session FROM {table} WHERE block='b'"),
                    [],
                    |r| r.get::<_, String>(0)
                )?,
                "other"
            );
        }
        let observed = tracked(&db)?;
        let tx = db.transaction()?;
        apply(
            root,
            &tx,
            &observed,
            &Positions::new(),
            &Destinations::new(),
        )?;
        tx.commit()?;
        assert!(!markers.join("other_b").exists());
        assert!(
            db.prepare("SELECT 1 FROM questions WHERE resolved IS NOT NULL")?
                .exists([])?
        );
        assert!(!db.prepare("SELECT 1 FROM review_launches")?.exists([])?);
        assert!(
            db.prepare("SELECT 1 FROM agent_sessions WHERE id='busy' AND archived_at IS NULL")?
                .exists([])?
        );
        Ok(())
    }
}
