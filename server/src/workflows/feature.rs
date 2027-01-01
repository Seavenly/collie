//! Trusted feature controller. The preview binds a repository, routes and
//! checks to one launch. Only the host can stage a tree, commit or publish
//! a local review. A pinned strategy selects among these transactions.
use super::*;
use std::{
    ops::{Deref, DerefMut},
    path::PathBuf,
    thread,
};
mod brief;
mod build;
mod chat;
mod gate;
mod git;
mod handoff;
mod nested;
mod process;
mod recovery;
mod review;

pub(super) use brief::section;
pub(super) use review::partial_report;

pub(super) fn store(root: &Path) -> Result<Connection> {
    let c = db(root)?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS feature_previews(
            receipt TEXT PRIMARY KEY, expires INTEGER NOT NULL, body TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS feature_chat_receipts(
            receipt TEXT PRIMARY KEY, expires INTEGER NOT NULL, body TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS feature_runs(
            id TEXT PRIMARY KEY, request TEXT NOT NULL UNIQUE, receipt TEXT NOT NULL UNIQUE,
            state TEXT NOT NULL, revision INTEGER NOT NULL, updated INTEGER NOT NULL, body TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS feature_recent ON feature_runs(updated);"
    )?;
    Ok(c)
}

pub(super) fn recover(root: &Path) -> Result<()> {
    let c = store(root)?;
    let ids = c
        .prepare("SELECT id FROM feature_runs WHERE state IN ('running','queued')")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in ids {
        let mut run = Run::load(root, &id)?;
        let Ok(lock) = run.lock() else { continue };
        if matches!(run["state"].as_str(), Some("running" | "queued")) {
            match recovery::prepare(&mut run) {
                Ok(()) => {
                    if let Err(e) = run.spawn(lock) {
                        eprintln!("Unable to restart {id}: {e:#}");
                    }
                }
                Err(reason) => {
                    run["state"] = json!("interrupted");
                    run["error"] = json!(format!(
                        "Server restarted. {reason} Inspect the run before resuming."
                    ));
                    run.save()?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn by_key(root: &Path, key: &str) -> Result<Option<V>> {
    let body: Option<String> = store(root)?
        .query_row(
            "SELECT body FROM feature_runs WHERE request=?",
            [key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(body.map(|b| serde_json::from_str(&b)).transpose()?)
}

/// A parent may renew its own inactive children when its former
/// conversation has gone away. Never transfer a live owner's work.
pub(super) fn reauthorize(root: &Path, id: &str, parent: &str) -> Result<()> {
    let mut run = Run::load(root, id)?;
    ensure!(
        run["parent"] == parent && !parent.is_empty(),
        "Feature belongs to another epic"
    );
    let _lease = run.lock()?;
    if run.release_stale_owner()? {
        run.save()?;
    }
    Ok(())
}

pub(super) fn gate_config(q: &V) -> Result<V> {
    gate::config(q)
}
pub(super) fn candidate_gate(root: &Path, q: &V, worktree: &Path) -> Result<()> {
    gate::candidate(root, q, worktree)
}

fn text<'a>(v: &'a V, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
        .with_context(|| format!("Missing or invalid {key}"))
}
fn array(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn push(v: &mut V, item: V) {
    if let Some(items) = v.as_array_mut() {
        items.push(item)
    } else {
        *v = json!([item])
    }
}
fn increment(v: &mut V) {
    *v = json!(v.as_u64().unwrap_or_default() + 1)
}
fn save_file(path: &Path, content: &str) -> Result<()> {
    use std::io::Write;
    let dir = path.parent().context("Missing output directory")?;
    fs::create_dir_all(dir)?;
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    f.write_all(content.as_bytes())?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    Ok(())
}

fn preview(root: &Path, q: &V) -> Result<V> {
    let mut result = brief::preview(root, q)?;
    let receipt = uuid::Uuid::new_v4().to_string();
    let expires = now() + 900;
    let c = store(root)?;
    c.execute("DELETE FROM feature_previews WHERE expires<=?", [now()])?;
    result["expires"] = json!(expires);
    result["receipt"] = json!(receipt);
    let body = result.to_string();
    ensure!(body.len() <= 512 * 1024, "Feature inputs are too large");
    c.execute(
        "INSERT INTO feature_previews VALUES(?,?,?)",
        params![receipt, expires, body],
    )?;
    Ok(result)
}

pub(super) fn list(c: &Connection, q: &V) -> Result<V> {
    let mut stmt = c.prepare(
        "SELECT json_object(
        'id',id,'state',state,'revision',revision,'updated',updated,
        'stage',json_extract(body,'$.stage'),'story',json_extract(body,'$.story'),
        'goal',substr(json_extract(body,'$.goal'),1,256),'profile',json_extract(body,'$.profile'),
        'owner',json_extract(body,'$.owner'),'parent',json_extract(body,'$.parent'),
        'branch',json_extract(body,'$.branch'),'worktree',json_extract(body,'$.worktree'))
        FROM feature_runs WHERE (?1 IS NULL OR json_extract(body,'$.parent')=?1)
        ORDER BY state='waiting' DESC,state IN ('running','queued') DESC,updated DESC,rowid DESC LIMIT 100",
    )?;
    let mut rows = stmt.query([q["parent"].as_str()])?;
    let mut runs = Vec::<V>::new();
    while let Some(row) = rows.next()? {
        runs.push(serde_json::from_str(&row.get::<_, String>(0)?)?)
    }
    Ok(json!({"runs":runs}))
}

// Only one thread holds a run's local writer lock. Progress checkpoints use
// revision comparison so a late worker can never resurrect a cancelled run.
struct Run {
    root: PathBuf,
    value: V,
}
impl Deref for Run {
    type Target = V;
    fn deref(&self) -> &V {
        &self.value
    }
}
impl DerefMut for Run {
    fn deref_mut(&mut self) -> &mut V {
        &mut self.value
    }
}

impl Run {
    fn load(root: &Path, id: &str) -> Result<Self> {
        let body: String = store(root)?
            .query_row("SELECT body FROM feature_runs WHERE id=?", [id], |r| {
                r.get(0)
            })
            .context("Unknown feature run")?;
        Ok(Self {
            root: root.into(),
            value: serde_json::from_str(&body)?,
        })
    }
    fn dir(&self) -> PathBuf {
        PathBuf::from(self["runDir"].as_str().unwrap())
    }
    fn tree(&self) -> PathBuf {
        PathBuf::from(self["worktree"].as_str().unwrap())
    }
    fn id(&self) -> &str {
        self["id"].as_str().unwrap()
    }
    fn lock(&self) -> Result<fs::File> {
        fs::create_dir_all(self.dir())?;
        let f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(self.dir().join("writer.lock"))?;
        f.try_lock()
            .context("Feature run is still stopping. Retry shortly.")?;
        Ok(f)
    }
    fn save(&mut self) -> Result<()> {
        match self["state"].as_str() {
            Some("failed" | "cancelled" | "interrupted") => review::save_partial(self),
            Some("queued") => {
                self["partialReport"] = V::Null;
                self["partialReportPath"] = V::Null;
            }
            _ => {}
        }
        self.persist(trails::Change::Save)
    }
    fn persist(&mut self, change: trails::Change) -> Result<()> {
        let mut conn = db(&self.root)?;
        let c = conn.transaction()?;
        let rev = self["revision"].as_i64().context("Missing run revision")?;
        let at = now();
        self["updated"] = json!(at);
        self["revision"] = json!(rev + 1);
        let changed=c.execute("UPDATE feature_runs SET state=?,revision=revision+1,updated=?,body=? WHERE id=? AND revision=?",
            params![self["state"].as_str(),at,self.value.to_string(),self.id(),rev]);
        if !matches!(changed, Ok(1)) {
            self["revision"] = json!(rev);
            changed?;
            bail!("Feature changed. Reopen the run.");
        }
        if let Err(e) = trails::record(&c, self, change).and_then(|_| Ok(c.commit()?)) {
            self["revision"] = json!(rev);
            return Err(e);
        }
        Ok(())
    }
    fn stage(&mut self, name: &str) -> Result<()> {
        self["stage"] = json!(name);
        self["step"] = V::Null;
        self.save()
    }
    fn status(&mut self, name: &str, status: &str) {
        self["stageStatus"][name] = json!({"status":status,"head":self["head"],"at":now()});
    }
    fn checkpoint(&mut self, step: &str) -> Result<()> {
        self["step"] = json!(step);
        self.persist(trails::Change::Checkpoint)?;
        if shutdown::draining() {
            return Err(shutdown::Paused.into());
        }
        Ok(())
    }
    fn active(&self) -> Result<()> {
        ensure!(
            !self.root.join("workflows.disabled").exists(),
            "Trails is disabled"
        );
        let active: bool = db(&self.root)?.query_row(
            "SELECT state='running' FROM feature_runs WHERE id=?",
            [self.id()],
            |r| r.get(0),
        )?;
        ensure!(active, "Feature cancelled");
        Ok(())
    }
    fn stale_owner(&self) -> Result<bool> {
        if let Some(owner) = self["owner"].as_str() {
            Ok(!owner_current(&self.root, owner)?)
        } else {
            Ok(false)
        }
    }
    fn release_stale_owner(&mut self) -> Result<bool> {
        ensure!(
            !matches!(self["state"].as_str(), Some("running" | "queued")),
            "Wait until the feature stops"
        );
        if !self.stale_owner()? {
            return Ok(false);
        }
        let event = json!({"owner":self["owner"],"at":now(),"revision":self["revision"]});
        push(&mut self["priorOwners"], event);
        self["owner"] = V::Null;
        Ok(true)
    }
    fn check_profile(&self) -> Result<()> {
        if let Some(owner) = self["owner"].as_str() {
            owner_live(&self.root, owner)?;
        }
        let current = flock::profile(&self.root, self)?;
        ensure!(
            current == self["execution"],
            "Feature profile or project policy changed. Preview a new run."
        );
        Ok(())
    }
    fn execute(&mut self) -> Result<()> {
        self["state"] = json!("running");
        self.save()?;
        self.check_profile()?;
        if self["stage"] != "setup" && self["stage"] != "interview" {
            git::identity(self)?;
            if git::pending_build(self) {
                git::check_config(self)?;
            } else {
                git::reconcile(self)?;
            }
        }
        while self["state"] == "running" {
            self.active()?;
            if shutdown::draining() {
                self["parked"] = json!(true);
                self.save()?;
                return Ok(());
            }
            self["failureKind"] = json!("gate");
            match text(self, "stage")? {
                "interview" => brief::interview(self)?,
                "setup" => git::setup(self)?,
                "plan" => build::plan(self)?,
                "build" if !writable::includes(self, "build") => {
                    self["summary"] = json!("Plan ready for review. No change requested.");
                    self["state"] = json!("complete");
                    self["finished"] = json!(now());
                    self.stage("done")?;
                }
                "build" => build::planned(self)?,
                "review-only" => review::reopen(self)?,
                "review" => review::assess(self, false)?,
                "final-review" => review::assess(self, true)?,
                "report" => review::report(self)?,
                "register" => handoff::register(self)?,
                other => bail!("Unknown feature stage {other}"),
            }
        }
        Ok(())
    }
    fn spawn(mut self, lock: fs::File) -> Result<V> {
        let result = self.value.clone();
        let id = self.id().to_owned();
        let root = self.root.clone();
        let work = shutdown::Work::track();
        let start = thread::Builder::new()
            .name(format!("flock-{id}"))
            .spawn(move || {
                let _work = work;
                let _lock = lock;
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.execute()))
                        .unwrap_or_else(|_| {
                            Err(anyhow::anyhow!("Feature controller stopped unexpectedly"))
                        });
                if let Err(error) = result {
                    if error.is::<shutdown::Paused>() {
                        return;
                    }
                    self["state"] = json!("failed");
                    self["error"] = json!(format!("{error:#}"));
                    self["agentApproved"] = json!(false);
                    let _ = self.save();
                }
            });
        if let Err(e) = start {
            let mut run = Self::load(&root, &id)?;
            run["state"] = json!("failed");
            run["error"] = json!(e.to_string());
            run.save()?;
            return Err(e.into());
        }
        Ok(result)
    }
}

// A confirmed pin mismatch invalidates both ways of opening the plan.
// Never hold the database writer lock while invoking Git.
pub(super) fn validate_preview(c: &mut Connection, preview: &V) -> Result<()> {
    ensure!(
        current_preview(c, preview)?,
        "Repository or base changed. This plan was retired. Preview the feature again."
    );
    Ok(())
}

fn current_preview(c: &mut Connection, preview: &V) -> Result<bool> {
    // An unavailable checkout does not prove a changed base.
    if git::matches_base(preview)? {
        return Ok(true);
    }
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    revoke(&tx, text(preview, "receipt")?)?;
    tx.commit()?;
    Ok(false)
}

pub(super) fn revoke(c: &Connection, receipt: &str) -> Result<()> {
    c.execute("DELETE FROM feature_previews WHERE receipt=?", [receipt])?;
    flock::admitted(c, receipt)
}

pub(super) fn retire_stale(root: &Path) -> Result<()> {
    let mut c = db(root)?;
    let plans = c.prepare(
        "SELECT body FROM flock_plans WHERE expires>? AND json_extract(body,'$.flock')='feature'"
    )?.query_map([now()], |r| r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for raw in plans {
        let plan: V = serde_json::from_str(&raw)?;
        if let Err(error) = current_preview(&mut c, &plan) {
            eprintln!("Could not validate pending feature: {error:#}");
        }
    }
    Ok(())
}

fn launch(root: &Path, q: &V) -> Result<V> {
    let receipt = text(q, "receipt")?;
    let key = q["key"].as_str().unwrap_or(receipt);
    ensure!((1..=256).contains(&key.len()), "Invalid feature launch key");
    if let Some(existing) = by_key(root, key)? {
        ensure!(
            existing["receipt"] == receipt,
            "Launch key reused for a different feature"
        );
        return Ok(existing);
    }
    let mut c = store(root)?;
    let body: String = c
        .query_row(
            "SELECT body FROM feature_previews WHERE receipt=? AND expires>?",
            params![receipt, now()],
            |r| r.get(0),
        )
        .context("Preview expired, replaced or already started. Open the latest plan.")?;
    let mut run = Run {
        root: root.to_owned(),
        value: serde_json::from_str(&body)?,
    };
    validate_preview(&mut c, &run)?;
    run.check_profile()?;
    run["revision"] = json!(1);
    run["composition"] = json!(1);
    run["created"] = json!(now());
    run["updated"] = run["created"].clone();
    run["state"] = json!("queued");
    run["stage"] = json!(if run["grill"] == true {
        "interview"
    } else {
        "setup"
    });
    run["head"] = run["baseSha"].clone();
    run["agentApproved"] = json!(false);
    let lock = run.lock()?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    writable::confirm(&tx, &run)?;
    ensure!(
        tx.execute(
            "DELETE FROM feature_previews WHERE receipt=? AND expires>?",
            params![receipt, now()]
        )? == 1,
        "Feature preview was already consumed"
    );
    tx.execute(
        "INSERT INTO feature_runs VALUES(?,?,?,'queued',1,?,?)",
        params![run.id(), key, receipt, now(), run.value.to_string()],
    )?;
    trails::record(&tx, &run, trails::Change::Start)?;
    flock::admitted(&tx, receipt)?;
    tx.commit()?;
    run.spawn(lock)
}

const BASELINE_FAILURE: &str = "Baseline did not pass. No builder launched.";

// Existing runs predate the retry control. Require the recorded failed check
// as well as its context so install and checkout failures stay distinct.
fn failed_baseline(run: &V) -> bool {
    run["state"] == "failed"
        && run["stage"] == "setup"
        && run["error"]
            .as_str()
            .is_some_and(|e| e.starts_with(BASELINE_FAILURE))
        && run["ledger"]
            .as_array()
            .and_then(|items| items.last())
            .is_some_and(|check| {
                check["label"] == "baseline" && (check["timedOut"] == true || check["exit"] != 0)
            })
}

// Only project known labels and numeric durations. Commands and logs stay in the inspector.
pub(super) fn failure_title(stage: &str, error: &str) -> String {
    if stage == "build" && error.contains("pre-commit script failed") {
        return "Commit blocked by pre-commit checks".into();
    }
    if stage == "setup" && error.starts_with(BASELINE_FAILURE) {
        if let Some(ms) = error
            .split_once("Test timed out in ")
            .and_then(|(_, s)| s.split_once("ms"))
            .and_then(|(n, _)| n.parse::<u32>().ok())
        {
            return format!("Baseline test timed out ({}s)", ms as f64 / 1000.);
        }
        if error
            .strip_prefix(BASELINE_FAILURE)
            .is_some_and(|cause| cause.starts_with(": Check timed out:"))
        {
            return "Baseline check timed out".into();
        }
        return "Baseline check failed".into();
    }
    match stage {
        "setup" => "Feature setup failed",
        "build" => "Feature build failed",
        "plan" => "Feature planning failed",
        "review" | "final-review" => "Feature review failed",
        _ => "Feature run failed",
    }
    .into()
}

fn control(root: &Path, q: &V, action: &str, chat: Option<V>) -> Result<V> {
    let id = text(q, "id")?;
    if action == "feature_inspect"
        && let Some(since) = q["since"].as_i64()
    {
        let (current, owner): (i64, Option<String>) = store(root)?.query_row(
            "SELECT revision,json_extract(body,'$.owner') FROM feature_runs WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if current == since
            && match owner {
                Some(owner) => owner_current(root, &owner)?,
                None => true,
            }
        {
            return Ok(json!({"id":id,"unchanged":true}));
        }
    }
    let mut run = Run::load(root, id)?;
    if action == "feature_inspect" {
        if failed_baseline(&run) {
            run["baselineFailure"] = json!(failure_title("setup", text(&run, "error")?));
        }
        run["ownerExpired"] = json!(run.stale_owner()?);
        return Ok(run.value);
    }
    if (action == "feature_resume" && failed_baseline(&run))
        || !q["revision"].is_null()
        || action == "feature_decide"
        || q["reauthorize"] == true
    {
        ensure!(
            q["revision"] == run["revision"],
            "Feature changed. Reload the latest state."
        );
    }
    let state = text(&run, "state")?.to_owned();
    if action == "feature_cancel" || (action == "feature_decide" && q["decision"] == "cancel") {
        if matches!(state.as_str(), "queued" | "running" | "waiting") {
            run["state"] = json!("cancelled");
            run["agentApproved"] = json!(false);
            run.save()?;
            flock::cancel(root, id)?;
        }
        return Ok(run.value);
    }
    let lock = run.lock()?;
    if q["reauthorize"] == true {
        run.release_stale_owner()?;
    }
    run.check_profile()?;
    match action {
        "feature_decide" => {
            ensure!(state == "waiting", "No pending feature decision");
            brief::decide(&mut run, q)?;
        }
        "feature_resume" => {
            if failed_baseline(&run) {
                ensure!(
                    run["head"] == run["baseSha"],
                    "The approved base no longer matches the run."
                );
                git::clean(&run)?;
            }
            if state == "complete" {
                build::continue_stuck(&mut run)?;
            } else {
                ensure!(
                    matches!(state.as_str(), "failed" | "cancelled" | "interrupted"),
                    "Only interrupted or failed work can resume"
                );
                ensure!(
                    run["question"].is_null(),
                    "A cancelled plan needs a fresh approval"
                );
            }
        }
        "feature_review" => {
            ensure!(
                matches!(
                    state.as_str(),
                    "complete" | "failed" | "interrupted" | "cancelled"
                ) && run["baseline"] == true
                    && run["stageStatus"]["build"].is_object()
                    && run["stage"] != "build",
                "Finish the approved build before starting review"
            );
            ensure!(
                run["pendingCommit"].is_null(),
                "Resume the outstanding commit first"
            );
            if let Some(instruction) = q["text"].as_str().filter(|s| !s.trim().is_empty()) {
                push(
                    &mut run["brief"]["constraints"],
                    json!({"source":"reviewer","text":instruction}),
                );
            }
            review::reset(&mut run);
            run["stage"] = json!("review-only");
        }
        _ => bail!("Unknown feature operation"),
    }
    if let Some(source) = chat {
        push(&mut run["chatResumes"], source);
    }
    flock::resume(root, id)?;
    run["parked"] = V::Null;
    run["checking"] = V::Null;
    run["state"] = json!("queued");
    run["error"] = V::Null;
    run["failureKind"] = V::Null;
    run["agentApproved"] = json!(false);
    run.save()?;
    run.spawn(lock)
}

pub(super) fn handle(root: &Path, q: &V) -> Result<V> {
    let action = text(q, "action")?;
    match action {
        "feature_chat_targets" | "feature_chat_resume" => chat::handle(root, q),
        "feature_preview" => preview(root, q),
        "feature_list" => list(&store(root)?, q),
        "feature_start" => launch(root, q),
        _ => control(root, q, action, None),
    }
}
