//! The nonblocking lease is shared with older servers and may be inherited
//! by an outstanding Git or registry command. Never replay an external step.
use crate::{commands::close, projection::rows, rex, terminal::hooks};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::Value;
use std::{
    fs::{File, TryLockError},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};
use tokio::runtime::Handle;

pub(super) fn lease(root: &Path) -> Result<Option<File>> {
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join("task-cleanup.lock"))?;
    ensure!(file.metadata()?.is_file(), "Invalid cleanup lock.");
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

fn interrupt(record: &mut Value) -> Result<()> {
    let progress = &mut record["progress"];
    for step in progress["steps"]
        .as_array_mut()
        .context("Missing cleanup steps")?
    {
        match step["status"].as_str() {
            Some("running") => {
                let mut detail = "Collie Server lost the result of this step.".to_owned();
                if let Some(saved) = step["detail"].as_str().filter(|s| !s.is_empty()) {
                    detail.push(' ');
                    detail.push_str(saved);
                }
                step["status"] = "failed".into();
                step["detail"] = detail.into();
            }
            Some("pending") => {
                step["status"] = "skipped".into();
                step["detail"] = "Cleanup was interrupted before this step.".into();
            }
            _ => (),
        }
    }
    progress["finished"] = true.into();
    progress["error"] =
        "Collie Server restarted during cleanup. Check the results before retrying.".into();
    Ok(())
}

pub(super) fn save(db: &Connection, agent: &str, record: &Value) -> Result<()> {
    let held = record["progress"]["steps"]
        .as_array()
        .context("Missing cleanup steps")?
        .iter()
        .any(|s| s["holding_folder"].as_str().is_some_and(|s| !s.is_empty()));
    db.execute("INSERT INTO task_cleanup_history(id,agent,archived_at,result,has_holding_folder)
        SELECT ?,id,archived_at,?,? FROM agent_sessions WHERE id=? AND archived_at IS NOT NULL
        ON CONFLICT(id) DO UPDATE SET result=excluded.result,has_holding_folder=excluded.has_holding_folder
        WHERE agent=excluded.agent AND archived_at=excluded.archived_at",
        params![record["history_id"].as_str(),record.to_string(),held,agent])?;
    Ok(())
}

pub(crate) fn recover(root: &Path, db: &mut Connection) -> Result<()> {
    if !db
        .prepare("SELECT 1 FROM task_cleanups WHERE completed IS NULL")?
        .exists([])?
    {
        return Ok(());
    }
    let Some(_lease) = lease(root)? else {
        return Ok(());
    };
    for row in rows(
        db,
        "SELECT * FROM task_cleanups WHERE completed IS NULL",
        [],
    )? {
        finish(root, db, &row)?;
    }
    Ok(())
}

fn finish(root: &Path, db: &mut Connection, row: &Value) -> Result<()> {
    let invalid = "Invalid cleanup journal.";
    let key = row["id"].as_str().context(invalid)?;
    let owner = row["agent"].as_str();
    let address = [
        rex::target("session", row["session"].as_str())?,
        rex::target("block", row["block"].as_str())?,
    ];
    let [session, block] = &address;
    let mut record: Value = serde_json::from_str(row["record"].as_str().context(invalid)?)?;
    ensure!(
        record.is_object() && record["progress"].is_object(),
        invalid
    );
    if record.get("history_id").is_none() {
        record["history_id"] = key.into();
    }
    ensure!(record["history_id"] == key, invalid);
    let archived = match &record["archived_at"] {
        Value::Null => None,
        value => Some(value.as_i64().filter(|n| *n >= 0).context(invalid)?),
    };
    // A pane moved to another session is still live. Only a confirmed
    // not_found can complete the archive step. Keep the claim on RPC errors.
    let gone = owner.is_some()
        && archived.is_none()
        && Handle::current()
            .block_on(rex::session_for(block))?
            .is_none();
    interrupt(&mut record)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let now = jiff::Timestamp::now().as_second();
    let mut retire = false;
    if let Some(agent) = owner {
        if let Some(at) = archived {
            if tx.prepare("SELECT 1 FROM agent_sessions WHERE id=? AND session=? AND block=?
                AND archived_at=? AND NOT background_viewer AND (ticket_at IS NULL OR ticket_at<=?)")?
                .exists(params![agent,session,block,at,now-30])?{
                save(&tx,agent,&record)?;
            }
        } else if gone {
            let step = record["progress"]["steps"]
                .as_array_mut()
                .context(invalid)?
                .iter_mut()
                .find(|s| s["id"] == "archive")
                .context(invalid)?;
            if tx
                .prepare("SELECT 1 FROM agent_sessions WHERE id=? AND session=? AND block=?")?
                .exists([agent, session, block])?
            {
                retire = close::archive(&tx, agent, &address, None)?;
                step["status"] = "done".into();
                step["detail"] = Value::Null;
                save(&tx, agent, &record)?;
            } else {
                step["status"] = "failed".into();
                step["detail"] =
                    "The conversation moved before Collie Server could archive it.".into();
            }
        }
    }
    ensure!(
        tx.execute(
            "UPDATE task_cleanups SET record=?,completed=? WHERE id=? AND completed IS NULL",
            params![record.to_string(), now, key]
        )? == 1,
        invalid
    );
    if retire {
        hooks::remove_markers(root, &address)?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_retains_exclusive_claim() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let file = lease(root)?.unwrap();
        let outstanding = file.try_clone()?;
        drop(file);
        assert!(lease(root)?.is_none());
        drop(outstanding);
        let free = || lease(root).unwrap().is_some();
        assert!(crate::testing::eventually(free));
        Ok(())
    }
    #[test]
    fn recovery_preserves_completed_steps_and_held_path() -> Result<()> {
        let mut record = serde_json::json!({"progress":{"steps":[{"status":"done"},{"status":"running","holding_folder":"/slot/checkout","detail":"Holding folder: /slot/checkout"},{"status":"pending"}]}});
        interrupt(&mut record)?;
        let once = record.clone();
        interrupt(&mut record)?;
        assert_eq!(once, record);
        let steps = &record["progress"]["steps"];
        assert_eq!(steps[0]["status"], "done");
        assert_eq!(steps[1]["status"], "failed");
        assert_eq!(steps[1]["holding_folder"], "/slot/checkout");
        assert_eq!(steps[2]["status"], "skipped");
        Ok(())
    }
}
