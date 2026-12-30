use super::*;

#[derive(Debug)]
pub(in crate::workflows) struct UncertainAssessment;

impl std::fmt::Display for UncertainAssessment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Assessment dispatch cannot be reconciled. Inspect the Feature before requesting a fresh review.")
    }
}
impl std::error::Error for UncertainAssessment {}

pub(in crate::workflows) fn recover(c: &Connection) -> Result<()> {
    c.execute(
        "UPDATE flock_calls SET state='interrupted',finished=? WHERE finished IS NULL",
        [now()],
    )?;
    Ok(())
}
pub(in crate::workflows) fn cancel(root: &Path, id: &str) -> Result<()> {
    db(root)?.execute("INSERT OR IGNORE INTO flock_cancelled VALUES(?)", [id])?;
    Ok(())
}
pub(in crate::workflows) fn resume(root: &Path, id: &str) -> Result<()> {
    db(root)?.execute("DELETE FROM flock_cancelled WHERE id=?", [id])?;
    Ok(())
}
pub(super) fn cancelled(c: &Connection, q: &V) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM flock_cancelled WHERE id IN (?,?))",
        params![q["id"].as_str(), q["parent"].as_str()],
        |r| r.get(0),
    )?)
}

pub(super) fn usage(root: &Path, id: &str) -> Result<V> {
    let c = db(root)?;
    let mut s=c.prepare("SELECT provider,model,effort,role,count(*),sum(finished IS NULL),sum(COALESCE(json_extract(usage,'$.input_tokens'),0)),sum(COALESCE(json_extract(usage,'$.output_tokens'),0)),count(usage) FROM flock_calls WHERE run=?1 OR parent=?1 GROUP BY provider,model,effort,role")?;
    let mut rows = s.query([id])?;
    let mut calls = 0;
    let mut items = vec![];
    while let Some(row) = rows.next()? {
        let n = row.get::<_, u64>(4)?;
        calls += n;
        items.push(json!({"provider":row.get::<_,String>(0)?,"model":row.get::<_,String>(1)?,"effort":row.get::<_,String>(2)?,"role":row.get::<_,String>(3)?,"calls":n,"active":row.get::<_,u64>(5)?,"input":row.get::<_,u64>(6)?,"output":row.get::<_,u64>(7)?,"known":row.get::<_,u64>(8)?}));
    }
    Ok(json!({"calls":calls,"items":items}))
}

// Reserve before spawn. A failed attempt consumes a call just like a successful one.
pub(super) fn reserve(
    root: &Path,
    q: &V,
    role: &str,
    route: &V,
    story: Option<&str>,
) -> Result<Option<i64>> {
    let id = q["id"].as_str().context("Missing Trails run")?;
    let p = &q["execution"];
    let provider = route["provider"].as_str().context("Missing provider")?;
    let mut db = db(root)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    ensure!(!cancelled(&tx, q)?, "Trails run cancelled");
    let slot = q["assessment"]["id"]
        .as_str()
        .filter(|_| q["assessment"]["state"] == "running");
    if let Some(child) = slot {
        // The accounting ledger is authoritative. Check older projections as
        // well during upgrade, before charging or acquiring a second worker.
        let available: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM feature_runs f JOIN trail_runs t ON t.id=?1
            WHERE f.id=?2 AND f.state='running' AND json_extract(f.body,'$.assessment.id')=?1
              AND json_extract(t.body,'$.parent')=f.id)
            AND NOT EXISTS(SELECT 1 FROM flock_slots WHERE child=?1 AND role=?3)
            AND NOT EXISTS(SELECT 1 FROM trail_nodes n JOIN flock_calls c ON c.seq=n.call_id
                           WHERE n.run=?1 AND c.role=?3)",
            params![child, id, role],
            |r| r.get(0),
        )?;
        ensure!(available, UncertainAssessment);
    }
    let all: i64 = tx.query_row(
        "SELECT count(*) FROM flock_calls WHERE finished IS NULL",
        [],
        |r| r.get(0),
    )?;
    if all >= 6 {
        return Ok(None);
    }
    for key in [Some(id), q["parent"].as_str()].into_iter().flatten() {
        let parent = key != id || q["epic"].is_string() && !q["parent"].is_string();
        let limit = p[if parent {
            "epic_calls"
        } else {
            "feature_calls"
        }]
        .as_u64()
        .context("Missing call budget")?;
        let (count,running,used):(u64,u64,u64)=tx.query_row("SELECT count(*),count(*) FILTER (WHERE finished IS NULL),count(*) FILTER (WHERE provider=?2) FROM flock_calls WHERE run=?1 OR parent=?1",params![key,provider],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        ensure!(
            count < limit,
            "{} call limit reached ({limit})",
            if parent { "Epic" } else { "Feature" }
        );
        ensure!(
            used < p["provider_calls"][provider].as_u64().unwrap_or(limit),
            "{provider} call limit reached"
        );
        if running >= p["parallel"].as_u64().context("Missing worker limit")? {
            return Ok(None);
        }
    }
    tx.execute("INSERT INTO flock_calls(run,parent,role,provider,model,effort,started,state) VALUES(?,?,?,?,?,?,?,'running')",params![id,q["parent"].as_str(),role,provider,route["model"].as_str(),route["effort"].as_str(),now()])?;
    let seq = tx.last_insert_rowid();
    if let Some(child) = slot {
        tx.execute(
            "INSERT INTO flock_slots(child,role,call_id) VALUES(?,?,?)",
            params![child, role, seq],
        )?;
    }
    trails::reserve(&tx, q, role, story, seq)?;
    tx.commit()?;
    Ok(Some(seq))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn siblings_share_parallelism_and_provider_budget_across_restarts() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        initialize(root)?;
        let mut q = json!({"id":"feature-a","parent":"epic-1","execution":{
            "feature_calls":2,"epic_calls":3,"parallel":1,"provider_calls":{"codex":1}}});
        let route = json!({"provider":"codex","model":"fixture","effort":"high"});
        let other = json!({"provider":"claude","model":"fixture","effort":"high"});
        assert!(reserve(root, &q, "builder", &route, None)?.is_some());
        q["id"] = json!("feature-b");
        assert!(reserve(root, &q, "builder", &other, None)?.is_none());
        recover(&db(root)?)?;
        assert!(reserve(root, &q, "builder", &route, None).is_err());
        assert!(reserve(root, &q, "builder", &other, None)?.is_some());
        recover(&db(root)?)?;
        cancel(root, "epic-1")?;
        assert!(reserve(root, &q, "reviewer", &other, None).is_err());
        resume(root, "epic-1")?;
        assert!(reserve(root, &q, "reviewer", &other, None)?.is_some());
        recover(&db(root)?)?;
        q["id"] = json!("feature-c");
        assert!(reserve(root, &q, "planner", &other, None).is_err());
        assert_eq!(usage(root, "epic-1")?["calls"], 3);
        assert_eq!(usage(root, "feature-b")?["calls"], 2);
        Ok(())
    }
}
