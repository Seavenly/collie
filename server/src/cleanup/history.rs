use crate::{commands, git, projection::rows};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::Value;
use std::{os::unix::fs::MetadataExt, path::Path};
use tokio::runtime::Handle;

pub(super) fn selection(query: &str) -> Option<(i64, Option<String>)> {
    let (mut at, mut attempt) = (None, None);
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "at" if at.is_none()
                && (1..=18).contains(&value.len())
                && value.bytes().all(|b| b.is_ascii_digit()) =>
            {
                at = Some(value.parse().ok()?)
            }
            "attempt" if attempt.is_none() && commands::valid(&value) => {
                attempt = Some(value.into_owned())
            }
            "at" | "attempt" => return None,
            _ => (),
        }
    }
    Some((at?, attempt))
}

pub(super) fn identity(path: &Path) -> Result<[u64; 2]> {
    let metadata = path.metadata()?;
    ensure!(metadata.is_dir(), "Missing Git directory.");
    Ok([metadata.dev(), metadata.ino()])
}

fn verified(path: &Path, expected: &Value) -> Result<bool> {
    let ids: [[u64; 2]; 3] = serde_json::from_value(expected.clone())?;
    if !path.is_absolute()
        || path.canonicalize()? != path
        || !git::same_inode(ids[0], identity(path)?)
    {
        return Ok(false);
    }
    let Some(paths) = Handle::current().block_on(git::paths(path))? else {
        return Ok(false);
    };
    if paths[0].canonicalize()? != path {
        return Ok(false);
    }
    for (actual, expected) in paths.iter().zip(ids) {
        if !git::same_inode(expected, identity(actual)?) {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn read(
    db: &mut Connection,
    agent: &str,
    at: i64,
    attempt: Option<&str>,
) -> Result<Option<Value>> {
    let tx = db.transaction()?;
    let Some(row)=rows(&tx,"SELECT a.title,c.id,c.rowid AS position,c.result FROM task_cleanup_history c
        JOIN agent_sessions a ON a.id=c.agent WHERE c.agent=? AND c.archived_at=? AND (? IS NULL OR c.id=?)
        ORDER BY c.rowid DESC LIMIT 1",params![agent,at,attempt,attempt])?.pop() else{return Ok(None)};
    let position = row["position"]
        .as_i64()
        .context("Invalid history position")?;
    let mut result: Value =
        serde_json::from_str(row["result"].as_str().context("Missing cleanup receipt")?)?;
    let ids = result
        .as_object_mut()
        .context("Invalid receipt")?
        .remove("checkout_identities")
        .unwrap_or_default();
    result["title"] = row["title"].clone();
    result["attempt"] = row["id"].clone();
    for (key, direction) in [
        ("older", "< ? ORDER BY rowid DESC"),
        ("newer", "> ? ORDER BY rowid ASC"),
    ] {
        result[key]=rows(&tx,&format!("SELECT id AS attempt, archived_at FROM task_cleanup_history WHERE agent=? AND rowid {direction} LIMIT 1"),params![agent,position])?.pop().unwrap_or_default();
    }
    tx.commit()?;
    // A recorded path is historical evidence. Only offer it as a recovery
    // target if the worktree, private and shared Git directories still match.
    let mut holders = Vec::new();
    for step in result["progress"]["steps"]
        .as_array()
        .context("Invalid cleanup steps")?
    {
        if let (Some(folder), Some(id)) = (step["holding_folder"].as_str(), step["id"].as_str())
            && verified(Path::new(folder), &ids[id]).unwrap_or(false)
        {
            holders.push(Value::from(folder));
        }
    }
    result["verified_holders"] = Value::Array(holders);
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{RENUMBERED, blocking, recreate, repository};
    use serde_json::json;

    fn saved(main: &Path) -> Value {
        let git = main.join(".git");
        let ids = [identity(main), identity(&git), identity(&git)].map(|id| {
            let [device, inode] = id.unwrap();
            [device + RENUMBERED, inode]
        });
        json!(ids)
    }

    fn verify(main: std::path::PathBuf, expected: Value) -> bool {
        blocking(move || verified(&main, &expected).unwrap())
    }

    #[test]
    fn a_cleanup_receipt_still_verifies_after_the_disk_is_renumbered() {
        let (_dir, main) = repository();
        let expected = saved(&main);
        assert!(verify(main, expected));
    }

    #[test]
    fn a_cleanup_receipt_does_not_verify_a_replaced_checkout() {
        let (_dir, main) = repository();
        let expected = saved(&main);
        recreate(&main);
        assert!(!verify(main, expected));
    }
}
