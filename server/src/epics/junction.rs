//! Resolve native links against one database snapshot. The discovery index
//! intentionally keeps only the newest record per ticket.
use super::*;
use rusqlite::{Connection, OpenFlags};

pub(super) fn resolve(root: &Path, key: &str, source: &str, live: Option<Value>) -> Result<Value> {
    ensure!(
        source.starts_with("epic-") && source.len() <= 96,
        "Invalid Epic source"
    );
    let mut db = Connection::open_with_flags(
        root.join("workflows.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let tx = db.transaction()?;
    let (raw, updated): (String, i64) = tx.query_row(
        "SELECT body,updated FROM flock_epics WHERE id=? AND epic=?",
        [source, key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let run: Value = serde_json::from_str(&raw)?;
    ensure!(
        run["id"] == source && run["epic"] == key,
        "Epic source changed"
    );
    let mut detail = if let Some(model) = live {
        ensure!(
            model["flock"] == source && model["key"] == key,
            "Epic projection changed"
        );
        model
    } else {
        let mut model = flock_graph(&run)?;
        let total = model["stories"].as_object().map_or(0, |s| s.len());
        let title = run["title"]
            .as_str()
            .filter(|title| !title.is_empty() && *title != key)
            .unwrap_or("Epic");
        model.as_object_mut().unwrap().extend(
            json!({"key":key,"title":title,"total":total,
            "updated":updated,"flock":source,"repo":run["repo"],"issues":["Recorded execution"]})
            .as_object()
            .unwrap()
            .clone(),
        );
        model
    };
    let mut check=tx.prepare("SELECT EXISTS(SELECT 1 FROM feature_runs WHERE id=? AND json_extract(body,'$.parent')=? AND json_extract(body,'$.story')=?)")?;
    for (story, row) in run["stories"].as_object().into_iter().flatten() {
        if !detail["stories"][story].is_object() {
            continue;
        }
        // Keep gaps so an expired or mismatched attempt can never renumber
        // later executions or turn an earlier child into the current one.
        let mut ids = Vec::new();
        let mut current = None;
        for candidate in row["runs"].as_array().into_iter().flatten() {
            let id = match candidate.as_str() {
                Some(id) if check.query_row([id, source, story], |r| r.get::<_, bool>(0))? => {
                    Some(id)
                }
                _ => None,
            };
            ids.push(id);
            if id.is_some() && candidate == &row["child"] {
                current = Some(ids.len());
            }
        }
        detail["stories"][story]["current_trail"] = json!(current);
        detail["stories"][story]["trails"] = json!(ids);
    }
    detail["newStories"] = json!(run["newStories"].as_array().map_or(0, Vec::len));
    Ok(detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn junction_lookup_ignores_newer_same_key_and_unrelated_children() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Connection::open(dir.path().join("workflows.sqlite3"))?;
        db.execute_batch(
            "CREATE TABLE flock_epics(id TEXT PRIMARY KEY,epic TEXT,updated INTEGER,body TEXT);
            CREATE TABLE feature_runs(id TEXT PRIMARY KEY,body TEXT);",
        )?;
        for (source, updated) in [("epic-old", 1), ("epic-new", 2)] {
            let run = json!({"id":source,"epic":"DEV-3","title":source,"stories":{
                "DEV-4":{"summary":"Edit","state":"ready","child":"feature-old","runs":["feature-missing","feature-old","feature-new"]}}});
            db.execute(
                "INSERT INTO flock_epics VALUES(?, 'DEV-3', ?, ?)",
                rusqlite::params![source, updated, run.to_string()],
            )?;
            db.execute(
                "INSERT INTO feature_runs VALUES(?,?)",
                [
                    source.replace("epic", "feature"),
                    json!({"parent":source,"story":"DEV-4"}).to_string(),
                ],
            )?;
        }
        let detail = resolve(dir.path(), "DEV-3", "epic-old", None)?;
        assert_eq!(detail["title"], "epic-old");
        assert_eq!(
            detail["stories"]["DEV-4"]["trails"],
            json!([null, "feature-old", null])
        );
        assert_eq!(detail["stories"]["DEV-4"]["current_trail"], 2);
        assert!(resolve(dir.path(), "DEV-9", "epic-old", None).is_err());
        assert!(resolve(dir.path(), "DEV-3", "epic-removed", None).is_err());
        Ok(())
    }
}
