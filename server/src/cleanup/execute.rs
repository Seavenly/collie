//! One host-wide cleanup at a time. Commit the claim before acknowledging
//! start, and persist every external step before and after its side effects.
use super::{
    RUN_SECONDS,
    inventory::Usage,
    journal, open,
    plan::{Plan, Step},
    retire, wait,
};
use crate::{Service, attention::Feed, commands::close, review::registry, rex, terminal::hooks};
use anyhow::{Context, Result, ensure};
use collie_protocol::Workspace;
use rusqlite::{Connection, TransactionBehavior::Immediate, params};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::Path,
};

fn record(plan: &Plan, selected: &BTreeSet<String>, key: &str) -> Result<Value> {
    let mut steps = serde_json::to_value(&plan.body.steps)?;
    let mut outcomes = vec![];
    for step in steps.as_array_mut().context("Missing steps.")? {
        if step["kind"] == "wait" {
            step["detail"] = "".into();
        }
        outcomes
            .push(json!({"id":step["id"],"status":"pending","detail":null,"holding_folder":null}));
    }
    let protected = plan
        .checkouts
        .iter()
        .filter(|(id, _)| selected.contains(*id))
        .map(|(_, c)| &c.root)
        .chain(
            plan.reviews
                .iter()
                .filter(|(id, _)| selected.contains(*id))
                .map(|(_, r)| &r.root),
        )
        .collect::<BTreeSet<_>>();
    let identities = plan
        .checkouts
        .iter()
        .map(|(id, c)| (id, &c.identity[..3]))
        .collect::<BTreeMap<_, _>>();
    Ok(
        json!({"history_id":key,"title":plan.body.title,"space":plan.body.space,"steps":steps,
        "notes":plan.body.notes,"archived_at":plan.archived_at,"protected_worktrees":protected,
        "checkout_identities":identities,"progress":{"finished":false,"error":null,"steps":outcomes}}),
    )
}

pub(super) fn start(
    service: Service,
    feed: Feed,
    plan: Plan,
    selected: BTreeSet<String>,
    key: String,
) -> Result<()> {
    let mut db = open(&service.root)?;
    journal::recover(&service.root, &mut db)?;
    let lease = journal::lease(&service.root)?.context("Another cleanup is still running.")?;
    let mut record = record(&plan, &selected, &key)?;
    let tx = db.transaction_with_behavior(Immediate)?;
    ensure!(
        !tx.prepare("SELECT 1 FROM task_cleanups WHERE completed IS NULL")?
            .exists([])?,
        "Another cleanup needs recovery."
    );
    plan.check(&tx)?;
    if let Some(agent) = &plan.owner {
        hooks::require_idle(&tx, agent)?;
    }
    if plan.archived_at.is_some() {
        ensure!(
            wait(rex::session_for(&plan.address[1]))?.is_none(),
            "The original terminal is still open."
        );
    }
    tx.execute(
        "DELETE FROM task_cleanups WHERE completed<=?",
        [jiff::Timestamp::now().as_second() - RUN_SECONDS],
    )?;
    tx.execute(
        "INSERT INTO task_cleanups(id,agent,session,block,record) VALUES(?,?,?,?,?)",
        params![
            key,
            plan.owner,
            plan.address[0],
            plan.address[1],
            record.to_string()
        ],
    )?;

    // Isolate the job from request cancellation. A server shutdown can leave
    // a command alive with the lease. Recovery waits for that command to exit.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let (ready, committed) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("task-cleanup".into()).spawn(move||{
        let _guard=runtime.enter();
        if committed.recv().is_err(){return;}
        let job=Job{service:&service,plan:&plan,lease:&lease};
        if job.run(&key,&selected,&mut record).is_err(){
            eprintln!("Collie Server could not finish recording a cleanup. Recovery will check the journal.");
        }
        drop(lease);
        feed.wake();
        feed.refresh_workspace(Workspace::Review);
    })?;
    tx.commit()?;
    ready.send(())?;
    Ok(())
}

fn update(db: &Connection, key: &str, record: &Value) -> Result<()> {
    let completed =
        (record["progress"]["finished"] == true).then(|| jiff::Timestamp::now().as_second());
    ensure!(
        db.execute(
            "UPDATE task_cleanups SET record=?,completed=? WHERE id=? AND completed IS NULL",
            params![record.to_string(), completed, key]
        )? == 1,
        "Cleanup claim changed."
    );
    Ok(())
}

struct Job<'a> {
    service: &'a Service,
    plan: &'a Plan,
    lease: &'a File,
}

impl Job<'_> {
    fn run(&self, key: &str, selected: &BTreeSet<String>, record: &mut Value) -> Result<()> {
        let mut db = open(&self.service.root)?;
        let mut stopped = self.plan.archived_at.is_some();
        for (i, step) in self.plan.body.steps.iter().enumerate() {
            let outcome = &mut record["progress"]["steps"][i];
            if !selected.contains(&step.id) {
                outcome["status"] = "skipped".into();
                if !step.reasons.is_empty() {
                    outcome["detail"] = step.reasons.join(" ").into();
                }
            } else if !stopped && matches!(step.kind, "review" | "worktree") {
                outcome["status"] = "skipped".into();
                outcome["detail"] =
                    "Rex did not confirm that all the selected terminals stopped.".into();
            } else {
                outcome["status"] = "running".into();
                update(&db, key, record)?;
                let result = match step.kind {
                    "wait" => self.clear(&mut db, &step.id["wait/".len()..]),
                    "stop" => self.stop(&mut db).map(|()| {
                        stopped = true;
                        None
                    }),
                    "archive" => self.archive(&mut db, record, i).map(|()| None),
                    "review" => self.review(&db, step).map(|()| None),
                    "worktree" => self.remove(&db, step, key, record, i).map(|()| None),
                    _ => anyhow::bail!("Unknown step."),
                };
                let outcome = &mut record["progress"]["steps"][i];
                match result {
                    Ok(detail) => {
                        outcome["status"] = "done".into();
                        outcome["detail"] = detail.into();
                    }
                    Err(e) => {
                        outcome["status"] = "failed".into();
                        outcome["detail"] = e.to_string().into();
                    }
                }
            }
            update(&db, key, record)?;
        }
        record["progress"]["finished"] = true.into();
        let tx = db.transaction_with_behavior(Immediate)?;
        if self.plan.archived_at.is_some() {
            self.plan.check(&tx)?;
            journal::save(
                &tx,
                self.plan
                    .owner
                    .as_deref()
                    .context("Missing conversation.")?,
                record,
            )?;
        }
        update(&tx, key, record)?;
        tx.commit()?;
        Ok(())
    }

    fn clear(&self, db: &mut Connection, id: &str) -> Result<Option<String>> {
        let tx = db.transaction_with_behavior(Immediate)?;
        self.plan.check(&tx)?;
        let session = &self.plan.address[0];
        let mut query = tx.prepare("SELECT block FROM active_waits WHERE id=? AND session=?")?;
        let Some(block) = query
            .query_map([id, session], |r| r.get::<_, String>(0))?
            .next()
            .transpose()?
        else {
            return Ok(Some("The waiting note was already cleared.".into()));
        };
        drop(query);
        ensure!(
            self.plan.body.panes.contains(&block),
            "The waiting note moved to another terminal."
        );
        tx.execute(
            "DELETE FROM waits WHERE id=? AND session=? AND block=?",
            [id, session, &block],
        )?;
        tx.commit()?;
        Ok(None)
    }
    fn stop(&self, db: &mut Connection) -> Result<()> {
        let plan = self.plan;
        let [session, primary] = &plan.address;
        if let Some(agent) = &plan.owner {
            let view = wait(rex::call("session.view", json!({"session_id":session})))?;
            let position = close::window(&view, primary).context("The terminal moved.")?;
            let tx = db.transaction_with_behavior(Immediate)?;
            plan.check(&tx)?;
            tx.execute(
                "UPDATE agent_sessions SET window_position=? WHERE id=?",
                params![position, agent],
            )?;
            let cwd: String =
                tx.query_row("SELECT cwd FROM agent_sessions WHERE id=?", [agent], |r| {
                    r.get(0)
                })?;
            if Path::new(&cwd).is_absolute()
                && let Ok(path) = Path::new(&cwd).canonicalize()
                && let Some(c) = plan
                    .checkouts
                    .values()
                    .find(|c| c.main.is_some() && path.starts_with(&c.root))
            {
                let [dev, ino] = c.identity[2];
                tx.execute("UPDATE agent_sessions SET main_checkout=coalesce(main_checkout,?1),
                    checkout_root=coalesce(nullif(checkout_root,''),?2),checkout_identity=coalesce(checkout_identity,?3),
                    worktree_stamp=coalesce(worktree_stamp,?4) WHERE id=?5 AND (main_checkout IS NULL OR main_checkout=?1)",
                    params![c.main.as_deref().and_then(Path::to_str),c.root.to_str(),format!("{dev}:{ino}"),c.stamp(),agent])?;
            }
            tx.commit()?;
        }
        let tx = db.transaction_with_behavior(Immediate)?;
        plan.check(&tx)?;
        plan.tree.stop()?;
        let mut failed = 0;
        for pane in plan
            .body
            .panes
            .iter()
            .filter(|b| *b != primary)
            .chain(std::iter::once(primary))
        {
            if wait(rex::with_lease(
                "block.close",
                json!({"session_id":session,"block_id":pane}),
                Some(self.lease),
            ))
            .is_err()
            {
                failed += 1;
            }
        }
        tx.commit()?;
        ensure!(
            failed == 0,
            "Rex could not confirm closing {failed} terminal(s)."
        );
        plan.tree.wait_for_exit()
    }

    fn archive(&self, db: &mut Connection, record: &mut Value, i: usize) -> Result<()> {
        let [session, primary] = &self.plan.address;
        let owner = self
            .plan
            .owner
            .as_deref()
            .context("Missing conversation.")?;
        ensure!(
            wait(rex::session_for(primary))?.is_none(),
            "Rex still lists the primary terminal."
        );
        let tx = db.transaction_with_behavior(Immediate)?;
        ensure!(
            tx.prepare("SELECT 1 FROM agent_sessions WHERE id=? AND session=? AND block=?")?
                .exists([owner, session, primary])?,
            "The conversation moved before Collie Server could archive it."
        );
        if close::archive(&tx, owner, &self.plan.address, None)? {
            hooks::remove_markers(&self.service.root, &self.plan.address)?;
        }
        record["progress"]["steps"][i]["status"] = "done".into();
        let mut history = record.clone();
        history["progress"]["finished"] = true.into();
        journal::save(&tx, owner, &history)?;
        tx.commit()?;
        Ok(())
    }

    fn review(&self, db: &Connection, step: &Step) -> Result<()> {
        let entry = &self.plan.reviews[&step.id];
        let checkout = self
            .plan
            .checkouts
            .values()
            .find(|c| c.root == entry.root)
            .context("Missing checkout.")?;
        wait(checkout.unchanged(
            self.plan.stamp.as_deref(),
            "The worktree changed after the preview. Collie Server kept the local review.",
        ))?;
        if self.plan.archived_at.is_some() {
            wait(Usage::require_unused(&[&checkout.root], step.confirmation))?;
            self.plan.check(db)?;
        }
        wait(registry::change(
            self.service,
            &entry.slug,
            &entry.revision,
            "remove",
            Some(self.lease),
        ))
    }

    fn remove(
        &self,
        db: &Connection,
        step: &Step,
        key: &str,
        record: &mut Value,
        i: usize,
    ) -> Result<()> {
        let result = retire::remove(
            &self.plan.checkouts[&step.id],
            self.plan.stamp.as_deref(),
            step.confirmation,
            self.lease,
            |path| {
                if self.plan.archived_at.is_some() {
                    self.plan.check(db)?;
                }
                let outcome = &mut record["progress"]["steps"][i];
                outcome["holding_folder"] = json!(path);
                outcome["detail"] = format!("Holding folder: {}", path.display()).into();
                update(db, key, record)
            },
        );
        let outcome = &mut record["progress"]["steps"][i];
        if let Some(path) = outcome["holding_folder"].as_str()
            && matches!(Path::new(path).try_exists(), Ok(false))
        {
            outcome["holding_folder"] = Value::Null;
        }
        result
    }
}
