//! One authoritative record per native epic. Holds a lease only during
//! transitions, never during a wait for the user.
use super::*;
use crate::workflows::trails;
use std::io::Write;

pub(super) fn initialize(root: &Path) -> Result<()> {
    db(root)?.execute_batch("CREATE TABLE IF NOT EXISTS flock_epics (
        id TEXT PRIMARY KEY, epic TEXT NOT NULL, state TEXT NOT NULL, updated INTEGER NOT NULL,
        receipt TEXT UNIQUE NOT NULL, revision INTEGER NOT NULL, body TEXT NOT NULL);
        CREATE UNIQUE INDEX IF NOT EXISTS flock_current_epic ON flock_epics(epic) WHERE state!='complete';
        CREATE TABLE IF NOT EXISTS flock_epic_plans(
            receipt TEXT PRIMARY KEY, action TEXT NOT NULL, expires INTEGER NOT NULL, body TEXT NOT NULL);")?;
    Ok(())
}

pub(super) fn seal(root: &Path, action: &str, mut draft: V) -> Result<V> {
    let receipt = uuid::Uuid::new_v4().to_string();
    let expires = now() + 900;
    let c = db(root)?;
    c.execute("DELETE FROM flock_epic_plans WHERE expires<=?", [now()])?;
    c.execute(
        "INSERT INTO flock_epic_plans VALUES(?,?,?,?)",
        params![receipt, action, expires, draft.to_string()],
    )?;
    draft["receipt"] = receipt.into();
    draft["expires"] = expires.into();
    Ok(draft)
}

pub(super) fn plan(root: &Path, receipt: &str, action: &str) -> Result<V> {
    let raw: String = db(root)?
        .query_row(
            "SELECT body FROM flock_epic_plans WHERE receipt=? AND action=? AND expires>?",
            params![receipt, action, now()],
            |row| row.get(0),
        )
        .optional()?
        .context("Preview expired. Check the epic again.")?;
    Ok(serde_json::from_str(&raw)?)
}

pub(super) fn dir(root: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        id.starts_with("epic-") && super::super::valid(id),
        "Invalid epic ID"
    );
    let path = root.join(id);
    if !path.exists() {
        host::create(&path)?;
    }
    ensure!(path.symlink_metadata()?.is_dir(), "Invalid epic directory");
    Ok(path)
}

pub(super) fn lease(root: &Path, id: &str) -> Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir(root, id)?.join("controller.lock"))?;
    file.try_lock()
        .context("This epic already has an active controller")?;
    Ok(file)
}

fn read(c: Connection, sql: &str, arg: &str) -> Result<Option<V>> {
    let raw = c
        .query_row(sql, [arg], |row| row.get::<_, String>(0))
        .optional()?;
    Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
}

pub(super) fn load(root: &Path, id: &str) -> Result<V> {
    read(db(root)?, "SELECT body FROM flock_epics WHERE id=?", id)?.context("Unknown epic run")
}

pub(super) fn existing(root: &Path, key: &str) -> Result<Option<V>> {
    if !root.join("workflows.sqlite3").exists() {
        return Ok(None);
    }
    let c = db(root)?;
    if !c.table_exists(None, "flock_epics")? {
        return Ok(None);
    }
    read(
        c,
        "SELECT body FROM flock_epics WHERE epic=? AND state!='complete'",
        key,
    )
}

pub(super) fn started(root: &Path, receipt: &str) -> Result<Option<V>> {
    read(
        db(root)?,
        "SELECT body FROM flock_epics WHERE receipt=?",
        receipt,
    )
}

pub(in crate::workflows) fn list(c: &Connection, active: bool) -> Result<Vec<V>> {
    let mut stmt = c.prepare(
        "SELECT id,epic,state,updated,revision,
        json_extract(body,'$.profile'),json_extract(body,'$.summary'),json_extract(body,'$.stage'),
        json_extract(body,'$.owner'),json_extract(body,'$.title')
        FROM flock_epics WHERE (?=0 OR state='running') ORDER BY state='waiting' DESC,state IN ('running','queued') DESC,updated DESC,rowid DESC LIMIT ?",
    )?;
    Ok(stmt.query_map(params![active,if active{-1}else{100}],|r|{
        Ok(json!({"id":r.get::<_,String>(0)?,"epic":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,
            "updated":r.get::<_,i64>(3)?,"revision":r.get::<_,i64>(4)?,"profile":r.get::<_,Option<String>>(5)?,
            "summary":r.get::<_,Option<String>>(6)?,"stage":r.get::<_,Option<String>>(7)?,
            "owner":r.get::<_,Option<String>>(8)?,"title":r.get::<_,Option<String>>(9)?}))
    })?.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn insert(root: &Path, receipt: &str, run: &mut V) -> Result<()> {
    let mut c = db(root)?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    writable::confirm(&tx, run)?;
    ensure!(
        tx.execute(
            "DELETE FROM flock_epic_plans WHERE receipt=? AND expires>?",
            params![receipt, now()]
        )? == 1,
        "Epic preview expired or already used"
    );
    run["revision"] = 1.into();
    run["updated"] = now().into();
    tx.execute(
        "INSERT INTO flock_epics VALUES(?,?,?,?,?,1,?)",
        params![
            run["id"].as_str(),
            run["epic"].as_str(),
            run["state"].as_str(),
            now(),
            receipt,
            run.to_string()
        ],
    )
    .context("An epic with that key is already active. Reopen it.")?;
    trails::record(&tx, run, trails::Change::Start)?;
    flock::admitted(&tx, receipt)?;
    tx.commit()?;
    publish(root, run);
    Ok(())
}

pub(super) fn save(root: &Path, run: &mut V) -> Result<()> {
    save_at_usage(root, run, None)
}

pub(super) fn save_at_usage(root: &Path, run: &mut V, spent: Option<u64>) -> Result<()> {
    let rev = run["revision"].as_u64().context("Missing revision")?;
    run["revision"] = (rev + 1).into();
    run["updated"] = now().into();
    let mut c = db(root)?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if let Some(spent) = spent {
        let count: u64 = tx.query_row(
            "SELECT count(*) FROM flock_calls WHERE run=?1 OR parent=?1",
            [text(run, "id")?],
            |r| r.get(0),
        )?;
        ensure!(count == spent, "Usage changed. Recheck the allowance.");
    }
    let changed=tx.execute("UPDATE flock_epics SET state=?,updated=?,revision=revision+1,body=? WHERE id=? AND revision=?",
        params![run["state"].as_str(),now(),run.to_string(),run["id"].as_str(),rev])?;
    ensure!(changed == 1, "Epic revision changed");
    trails::record(&tx, run, trails::Change::Save)?;
    tx.commit()?;
    publish(root, run);
    Ok(())
}

pub(super) fn decision(run: &mut V, mut item: V) {
    item["at"] = now().into();
    if let Some(rows) = run["decisions"].as_array_mut() {
        rows.push(item)
    }
}

fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing run directory")?)?;
    file.write_all(data)?;
    file.persist(path)?;
    Ok(())
}

// Keep the existing reader and legacy run files usable. Never let a failed
// projection cause an already committed operation to run again.
fn publish(root: &Path, run: &V) {
    if let Err(e) = project(root, run) {
        eprintln!("Trails epic workspace projection failed: {e:#}");
    }
}

fn project(root: &Path, run: &V) -> Result<()> {
    let id = text(run, "id")?;
    let path = epics::root()?.join(format!("epic-flock-{id}"));
    host::create(&path)?;
    ensure!(path.symlink_metadata()?.is_dir(), "Invalid projection path");
    let mut data = json!({"epic":run["epic"],"title":run["title"],"repo":run["repo"],
        "branch":run["branch"],"target":run["target"],"holder":run["holder"],"flock":id,
        "flockActive":run["state"] != "complete","stories":{}});
    for key in names(&run["stories"]) {
        let s = &run["stories"][&key];
        let mut row = json!({});
        for field in [
            "summary",
            "state",
            "label",
            "blockedBy",
            "agentApproved",
            "needsHuman",
            "humanAction",
            "stackedOn",
            "reviewedHead",
            "approvedHead",
            "reviewSlug",
            "runs",
            "flockProgress",
            "pr",
        ] {
            if !s[field].is_null() {
                row[field] = s[field].clone();
            }
        }
        data["stories"][key] = row;
    }
    let payload = serde_json::to_vec(&data)?;
    ensure!(
        payload.len() <= 2 * 1024 * 1024,
        "Epic workspace document too large"
    );
    atomic(&path.join("epic.json"), &payload)?;
    if let Some(summary) = run["report"].as_str() {
        atomic(&dir(root, id)?.join("summary.md"), summary.as_bytes())?;
        atomic(&path.join("summary.md"), summary.as_bytes())?;
    }
    Ok(())
}
