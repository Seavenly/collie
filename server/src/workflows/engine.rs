use super::*;
use futures_util::{StreamExt, stream::FuturesUnordered};
use std::process::Stdio;
use tokio::sync::Semaphore;

// All controllers in this server share one worker pool. Holds and previews
// never borrow a permit, even while an Epic has several paused children.
pub(super) static WORKERS: Semaphore = Semaphore::const_new(6);

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::sleep,
};

fn update<F: FnOnce(&mut V) -> Result<()>>(root: &Path, id: &str, f: F) -> Result<V> {
    let mut db = db(root)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut v = read(&tx, id)?;
    f(&mut v)?;
    write(&tx, &mut v)?;
    tx.commit()?;
    Ok(v)
}
pub(super) fn active(root: &Path, id: &str, f: impl FnOnce(&mut V) -> Result<()>) -> Result<V> {
    update(root, id, |v| {
        ensure!(v["state"] == "running", "Run stopped");
        f(v)
    })
}

fn close_gate(root: &Path, run: &V) {
    if run["decisions"] == true
        && let (Some(owner), Some(id), Some(program)) = (
            run["owner"].as_str(),
            run["id"].as_str(),
            run["program"].as_str(),
        )
    {
        if let Err(e) = crate::terminal::workflow_gate::poll(root, owner, id, program, true) {
            eprintln!("Workflow {id} inbox cleanup: {e}");
        }
    }
}

pub(super) async fn serve(root: &Path, ready: &tokio::sync::watch::Sender<bool>) -> Result<()> {
    let lease = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("workflows.lock"))?;
    initialize(root)?;
    while lease.try_lock().is_err() {
        sleep(Duration::from_secs(1)).await
    }
    let c = db(root)?;
    flock::recover(&c)?;
    // Prepare history before a recovered writer can checkpoint.
    feature::store(root)?;
    if let Err(e) = epic::recover(root) {
        eprintln!("Trails Epic recovery: {e:#}");
    }
    flock::activity::install(&c)?;
    trails::seed(&c)?;
    let interrupted = c
        .prepare("SELECT id FROM runs WHERE state IN ('running','cancelling')")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in interrupted {
        if let Ok(run) = read(&c, &id) {
            close_gate(root, &run);
        }
        settle(
            root,
            &id,
            "Server restarted. Verify prior work before retrying.",
        )?;
    }
    if let Err(e) = feature::recover(root) {
        eprintln!("Trails Feature recovery: {e:#}");
    }
    // A manual run claimed before startup recovery would be marked interrupted.
    ready.send_replace(true);
    // A run waiting for an inbox decision consumes no worker permit. Admission
    // bounds the number of resident VMs independently from provider concurrency.
    let mut running = tokio::task::JoinSet::new();
    let mut next_refresh = std::time::Instant::now();
    loop {
        if !shutdown::draining() && running.len() < 8 {
            if std::time::Instant::now() >= next_refresh {
                next_refresh = std::time::Instant::now() + Duration::from_secs(15);
                let path = root.to_owned();
                tokio::task::spawn_blocking(move || {
                    let _work = shutdown::Work::track();
                    if !shutdown::draining()
                        && let Err(error) = research::notebook::tick(&path)
                    {
                        eprintln!("Research refresh deferred: {error}");
                    }
                });
            }
            let next: Option<String> = c
                .query_row(
                    "SELECT id FROM runs WHERE state='queued' ORDER BY rowid LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = next {
                let work = shutdown::Work::track();
                if shutdown::draining() {
                    continue;
                }
                let run = match update(root, &id, mark_running) {
                    Ok(v) => v,
                    Err(e) => {
                        settle(root, &id, &e.to_string())?;
                        continue;
                    }
                };
                let path = root.to_owned();
                running.spawn(async move {
                    let _work = work;
                    let outcome = futures_util::FutureExt::catch_unwind(
                        std::panic::AssertUnwindSafe(execute(&path, &id, run, &WORKERS)),
                    )
                    .await;
                    if !matches!(outcome, Ok(Ok(()))) {
                        if let Ok(run) = read(&db(&path)?, &id) {
                            close_gate(&path, &run);
                        }
                        settle(
                            &path,
                            &id,
                            "Execution interrupted. Inspect before retrying.",
                        )?;
                    }
                    Ok::<(), anyhow::Error>(())
                });
                continue;
            }
        }
        tokio::select! {
            result=running.join_next(), if !running.is_empty()=>{if let Some(result)=result{result??;}},
            _=sleep(Duration::from_millis(250))=>{}
        }
    }
}

fn finish_steps(run: &mut V) -> Result<()> {
    let finished = json!(now());
    run["finished"] = finished.clone();
    for step in run["steps"].as_array_mut().context("Invalid step list")? {
        if matches!(step["state"].as_str(), Some("running" | "queued")) {
            step["state"] = json!("interrupted");
            step["finished"] = finished.clone();
        }
    }
    Ok(())
}

fn settle(root: &Path, id: &str, reason: &str) -> Result<()> {
    if let Err(error) = update(root, id, |v| {
        if matches!(
            v["state"].as_str(),
            Some("queued" | "running" | "cancelling")
        ) {
            v["state"] = json!("interrupted");
            v["error"] = json!(reason);
            finish_steps(v)?;
        }
        Ok(())
    }) {
        if error.downcast_ref::<rusqlite::Error>().is_some() {
            return Err(error);
        }
        // Retain unreadable evidence for recovery without blocking healthy rows.
        db(root)?.execute("UPDATE runs SET state='invalid' WHERE id=? AND state IN ('running','queued','cancelling')",[id])?;
        eprintln!("Could not recover workflow {id}: {error:#}");
    }
    Ok(())
}

fn mark_running(v: &mut V) -> Result<()> {
    ensure!(v["state"] == "queued", "Not queued");
    v["state"] = json!("running");
    v["started"] = json!(now());
    v["phase"] = json!("Preparing");
    v["stage"] = v["phase"].clone();
    Ok(())
}

// A manual producer owns its request and publication. Admit and claim in
// one transaction so the scheduler cannot also launch this run. Only the
// executing VM receives the producer's transient context.
pub(crate) struct ManualInvestigation {
    run: V,
    _work: shutdown::Work,
}

impl ManualInvestigation {
    pub(crate) fn begin(
        root: &Path,
        id: &str,
        program: &'static str,
        input: V,
        model: &str,
        seconds: u64,
    ) -> Result<Self> {
        let _work = shutdown::Work::track();
        ensure!(!shutdown::draining(), "Server restarting");
        let route = json!({"provider":"codex","model":if model.is_empty() {"default"} else {model},"effort":"medium"});
        let profile = json!({"roles":{"planner":route,"researcher":route,"critic":route},
        "allowed":["codex"],"calls":6,"parallel":2,"seconds":seconds});
        let cfg = json!({"profiles":{"Manual":profile}});
        let mut run = plan(
            &cfg,
            &json!({"program":program,"target":"input","input":input,"profile":"Manual"}),
        )?;
        ensure!(
            run["manifest"]["output"] == "investigation"
                && run["local"].is_null()
                && run["research"]["continue_from"].is_null(),
            "Expected a standalone investigation"
        );
        run["providerDefault"] = model.is_empty().into();
        let mut c = db(root)?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        enqueue_with_id(&tx, &mut run, &format!("manual-{id}"), "", id)?;
        mark_running(&mut run)?;
        write(&tx, &mut run)?;
        tx.commit()?;
        Ok(Self { run, _work })
    }

    pub(crate) async fn execute(mut self, root: &Path, context: V) -> Result<V> {
        let id = self.run["id"].as_str().unwrap().to_owned();
        self.run["research"]["context"] = context.to_string().into();
        let outcome = futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(execute(
            root, &id, self.run, &WORKERS,
        )))
        .await;
        if !matches!(outcome, Ok(Ok(()))) {
            settle(root, &id, "Execution interrupted. Inspect before retrying.")?;
        }
        read(&db(root)?, &id)
    }
}

// Link only an edition committed by Today. A Library copy or JS report
// cannot grant itself a publication, even if it uses the same strategy.
pub(crate) fn record_edition(root: &Path, id: &str, edition: i64) -> Result<()> {
    update(root, id, |run| {
        run["engineeringEdition"] = edition.into();
        Ok(())
    })?;
    Ok(())
}

pub(crate) fn engineering_links(root: &Path, page: &mut V) -> Result<()> {
    let c = db(root)?;
    if let Some(id) = page["run"].as_str().filter(|s| !s.is_empty())
        && c.query_row(
            "SELECT EXISTS(SELECT 1 FROM trail_runs WHERE id=?)",
            [id],
            |r| r.get::<_, bool>(0),
        )?
    {
        page["trail"] = json!(id);
    }
    if let Some(edition) = page["edition"].as_i64().filter(|n| *n > 0)
        && let Some(id) = c
            .query_row(
                "SELECT id FROM trail_runs WHERE json_extract(body,'$.engineeringEdition')=?",
                [edition],
                |row| row.get::<_, String>(0),
            )
            .optional()?
    {
        page["edition_trail"] = json!(id);
    }
    Ok(())
}

async fn execute(root: &Path, id: &str, run: V, slots: &Semaphore) -> Result<()> {
    let work = async {
        ensure!(
            run["definition"] == definitions::digest(&run)?,
            "Workflow changed. Preview again."
        );
        if let Some(owner) = run["owner"].as_str() {
            owner_live(root, owner)?;
        }
        ensure!(
            run["research"].is_null() || run["manifest"]["output"] == "investigation",
            "This investigation predates JavaScript strategies. Preview and approve a new run."
        );
        let frozen = evaluation::original(&db(root)?, &run)?;
        let evidence = if let Some(mut old) = frozen {
            ensure!(
                old["digest"] == run["pin"]["digest"],
                "Comparison input changed"
            );
            old["evidence"].take()
        } else {
            review::prepare(&run).await?
        };
        if run["regenerate"].is_null() && review::is_review(&run) {
            db(root)?.execute(
                "INSERT INTO workflow_evidence VALUES(?,?)",
                params![id, evidence.to_string()],
            )?;
        }
        active(root, id, |v| {
            v["snapshot"] = json!({
                "evidence_bytes":evidence.to_string().len(),
                "evidence_limit":budget::evidence(&run),
                "candidate_count":evidence["removed_candidates"]["items"].as_array().map(Vec::len),
                "candidate_total":evidence["removed_candidates"]["total"],
                "diff_base":evidence["diff_base"],"base":evidence["base"],"head":evidence["head"],
                "digest":hash(&evidence),"gaps":evidence["gaps"],"census":evidence["census"],
                "ci_annotations":evidence["ci_annotations"],"title":evidence["title"]
            });
            Ok(())
        })?;
        if run["research"].is_object() {
            return Ok((research::execute(root, &run, slots).await?, true));
        }
        let mut report = vm(root, id, &run, &evidence, slots, None).await?;
        if review::is_review(&run) && run["manifest"].is_object() {
            let c = db(root)?;
            let saved = run["regenerate"]
                .is_string()
                .then(|| review::regenerate::context(&c, &run))
                .transpose()?;
            review::contract::validate(&read(&c, id)?, &report, saved.as_ref())
                .context("Review evidence mismatch")?;
        }
        if run["regenerate"].is_string() {
            return Ok((report, false));
        }
        if review::is_review(&run) {
            ensure!(report.is_object(), "Expected a review report");
            let audit = if review::full(&run) {
                &mut report["audited"]
            } else {
                &mut report
            };
            ensure!(audit.is_object(), "Expected an audit result");
            // A finding without a changed-line anchor is not a coverage gap.
            // The reviewer already placed it, and the draft posts it in the
            // review body as a comment outside the diff.
            for group in ["findings", "contested", "missed"] {
                for f in audit[group].as_array_mut().into_iter().flatten() {
                    ensure!(f.is_object(), "Invalid finding");
                    f["context"] = json!(review::anchor(
                        &evidence["patch"],
                        f["path"].as_str().unwrap_or(""),
                        f["line"].as_u64().unwrap_or(0)
                    ));
                }
            }
        }
        let fresh = review::fresh(&run, &evidence).await.unwrap_or(false);
        Ok::<_, anyhow::Error>((report, fresh))
    };
    let stop = async {
        loop {
            sleep(Duration::from_millis(150)).await;
            if !db(root)?.query_row("SELECT state='running' FROM runs WHERE id=?", [id], |r| {
                r.get::<_, bool>(0)
            })? {
                bail!("Stopped")
            }
        }
    };
    let result = tokio::select! {
        result=work=>result,
        stopped=stop=>stopped,
        _=sleep(Duration::from_secs(run["seconds"].as_u64().unwrap()))=>Err(anyhow::anyhow!("Run deadline exceeded"))
    };
    if result
        .as_ref()
        .is_err_and(|error| error.is::<shutdown::Paused>())
    {
        return Ok(());
    }
    close_gate(root, &run);
    if run["regenerate"].is_string() {
        if let Err(error) = result.and_then(|(out, _)| review::regenerate::finish(root, &run, out))
        {
            update(root, id, |v| {
                finish_steps(v)?;
                if v["state"] == "cancelling" {
                    v["state"] = json!("cancelled");
                } else {
                    v["state"] = json!("failed");
                    v["error"] = json!(format!("{error:#}"));
                }
                Ok(())
            })?;
        }
        return Ok(());
    }
    update(root, id, |v| {
        finish_steps(v)?;
        if v["state"] == "cancelling" {
            v["state"] = json!("cancelled")
        } else if v["state"] == "running" {
            match result {
                Ok((report, fresh)) => {
                    if review::full(v) {
                        let missing = review::unmatched(&v["steps"], &report["audited"]);
                        if !missing.is_empty() {
                            v["snapshot"]["gaps"].as_array_mut().context("Missing coverage")?
                                .push(json!(format!("Review locations absent from audit. Check the original steps for exclusions or moved findings: {}",missing.join(", "))));
                        }
                    }
                    // A native review reports worker gaps and optional steps
                    // as coverage notes. Other programs keep their contract.
                    let native = review::native(v);
                    let gaps = if v["research"].is_object() {
                        report["gaps"].as_array().is_some_and(|a| !a.is_empty())
                    } else if native {
                        review::partial(v)
                    } else {
                        v["snapshot"]["gaps"]
                            .as_array()
                            .is_some_and(|g| !g.is_empty())
                            || v["steps"].as_array().unwrap().iter().any(|s| {
                                s["state"] != "complete"
                                    || s["output"]["gaps"]
                                        .as_array()
                                        .is_some_and(|a| !a.is_empty())
                            })
                    };
                    let mut report = report;
                    if (!fresh || gaps) && review::is_review(v) {
                        let audit = if review::full(v) {
                            &mut report["audited"]
                        } else {
                            &mut report
                        };
                        audit["posture"] = json!("Incomplete review");
                    }
                    v["report"] = report;
                    v["stale"] = json!(!fresh);
                    v["state"] = json!(if fresh && !gaps {
                        "complete"
                    } else {
                        "incomplete"
                    });
                    if native && v["report"].is_object() {
                        let posture = review::posture(v);
                        let audit = if review::full(v) {
                            &mut v["report"]["audited"]
                        } else {
                            &mut v["report"]
                        };
                        if audit.is_object() {
                            audit["posture"] = posture;
                        }
                    }
                }
                Err(e) => {
                    v["error"] = json!(format!("{e:#}"));
                    let native = review::native(v);
                    v["state"] = json!(if v["steps"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|s| s["state"] == "complete" && (!native || review::core(s)))
                    {
                        "incomplete"
                    } else {
                        "failed"
                    })
                }
            }
        }
        Ok(())
    })?;
    if review::is_review(&run)
        && run["input"]["review"].is_object()
        && let Err(error) = review::publish(root, id)
    {
        eprintln!("Trails review output: {error:#}");
    }
    Ok(())
}

fn answer_is_yes(root: &Path, id: &str) -> Result<bool> {
    Ok(read(&db(root)?, id)?["verification"] == true)
}
pub(super) async fn vm(
    root: &Path,
    id: &str,
    run: &V,
    evidence: &V,
    slots: &Semaphore,
    mut investigation: Option<&mut research::Investigation<'_>>,
) -> Result<V> {
    let dir = tempfile::tempdir_in(root)?;
    let mut child = Command::new(host::current_exe()?)
        .arg("workflow-vm")
        .current_dir(dir.path())
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut answer = json!({"source":run["source"],"input":{"target":run["target"],"focus":run["focus"],"data":run["input"]}});
    if run["regenerate"].is_string() {
        answer["input"]["savedReview"] = review::regenerate::context(&db(root)?, run)?;
    }
    let prior = if run["reuse"] == true {
        let old = read(
            &db(root)?,
            run["retry_of"].as_str().context("Missing prior run")?,
        )?;
        ensure!(
            old["snapshot"]["digest"] == hash(evidence)
                && [
                    "definition",
                    "focus",
                    "delta",
                    "routes",
                    "phases",
                    "owner",
                    "input"
                ]
                .iter()
                .all(|key| old[*key] == run[*key]),
            "Inputs or routes changed. Start a fresh review."
        );
        old
    } else {
        V::Null
    };
    answer["input"]["review"] = review::native(run).into();
    if investigation.is_some() {
        answer["input"]["data"] = run["research"].clone();
        answer["investigation"] = true.into();
    }
    // Pending attempts belong to this VM, so cancellation/deadline drops both
    // branches and their process guards together. Never detach a worker.
    let legacy = run["manifest"].is_null()
        && review::native(run)
        && review::full(run)
        && run["regenerate"].is_null()
        && run["input"]["review_plan"]["ledger"] == true;
    let overlap = legacy || definitions::capability(run, "overlap");
    answer["overlap"] = overlap.into();
    let limit = Semaphore::new(run["parallel"].as_u64().unwrap() as usize);
    let lead = &worker::Lead::default();
    let permits = &limit;
    let mut pending = FuturesUnordered::new();
    let mut background: Option<usize> = None;
    let mut saved = None;
    let mut frontier = Vec::<usize>::new();
    let mut batch = 0;
    let mut decided = false;
    for _ in 0..if investigation.is_some() { 256 } else { 80 } {
        let bytes = answer.to_string();
        ensure!(
            bytes.len() < script::LIMIT as usize,
            "Batch response too large"
        );
        input.write_all(bytes.as_bytes()).await?;
        input.write_all(b"\n").await?;
        let mut buf = String::new();
        (&mut output)
            .take(script::LIMIT + 1)
            .read_line(&mut buf)
            .await?;
        ensure!(
            !buf.is_empty() && buf.len() <= script::LIMIT as usize,
            "Program failed or exceeded VM limits"
        );
        let message: V = serde_json::from_str(&buf)?;
        ensure!(
            within_depth(&message, 32),
            "Workflow message exceeds nesting limit"
        );
        if let Some(inv) = investigation.as_deref_mut()
            && let Some(reply) = inv.request(&message).await?
        {
            answer = reply;
            continue;
        }
        let fields = message.as_object().context("Expected a workflow command")?;
        ensure!(
            fields.len() == 1 && !fields.contains_key("artifact")
                || fields.len() == 2
                    && fields.contains_key("artifact")
                    && fields.contains_key("value"),
            "Invalid workflow command"
        );
        if let Some(reason) = message["error"].as_str() {
            bail!(
                "Program error: {}",
                reason
                    .chars()
                    .take(240)
                    .filter(|c| !c.is_control())
                    .collect::<String>()
            )
        }
        if let Some(v) = message.get("done") {
            ensure!(background.is_none(), "Missing background join");
            drop(input);
            ensure!(child.wait().await?.success(), "VM failed");
            return Ok(v.clone());
        }
        if let Some(phase) = message["phase"].as_str() {
            ensure!(phase.len() <= 100, "Invalid phase");
            active(root, id, |r| {
                r["phase"] = json!(phase);
                r["stage"] = r["phase"].clone();
                Ok(())
            })?;
            answer = V::Null;
            continue;
        }
        if message["decision"] == "verification" {
            ensure!(
                !decided && run["decisions"] == true && run["routes"]["verifier"].is_object(),
                "Verification decision unavailable"
            );
            decided = true;
            active(root, id, |r| {
                r["phase"] = json!("Waiting for verification choice");
                r["pendingVerification"] = true.into();
                Ok(())
            })?;
            loop {
                if let Some(choice) = crate::terminal::workflow_gate::poll(
                    root,
                    run["owner"].as_str().context("No conversation")?,
                    id,
                    run["program"].as_str().unwrap(),
                    false,
                )? {
                    answer = json!(choice);
                    active(root, id, |r| {
                        r["verification"] = json!(choice);
                        r["pendingVerification"] = false.into();
                        r["phase"] = r["stage"].clone();
                        Ok(())
                    })?;
                    break;
                }
                sleep(Duration::from_secs(1)).await
            }
            continue;
        }
        if let Some(name) = message["artifact"].as_str() {
            ensure!(
                valid(name)
                    && !message["value"].is_null()
                    && message["value"].to_string().len() <= 16384,
                "Invalid artifact"
            );
            active(root, id, |r| {
                ensure!(
                    r["artifacts"][name].is_null()
                        && r["artifacts"].as_object().map_or(0, |o| o.len()) < 8,
                    "Duplicate artifact or limit exceeded"
                );
                r["artifacts"][name] = message["value"].clone();
                Ok(())
            })?;
            answer = V::Null;
            continue;
        }
        if message["join"] == true {
            let index = background.take().context("No background job in progress")?;
            frontier.push(index);
            answer = if let Some(output) = saved.take() {
                output
            } else {
                active(root, id, |v| {
                    v["phase"] = if v["steps"][index]["branch"] == "walkthrough" {
                        "Waiting for walkthrough"
                    } else {
                        "Waiting for background job"
                    }
                    .into();
                    Ok(())
                })?;
                let (completed, result) = pending.next().await.context("Missing background job")?;
                ensure!(completed == index, "Unexpected unfinished job");
                result?
            };
            continue;
        }
        let split = fields.contains_key("overlap");
        let spec = &message["overlap"];
        let deps = &spec["dependencies"];
        let jobs = if split {
            ensure!(
                overlap && background.is_none() && saved.is_none(),
                "Overlap unavailable or already pending"
            );
            let pair = if spec.is_object() {
                ensure!(
                    spec.as_object().unwrap().len() == 2
                        && deps.as_array().is_some_and(|a| a.len() == 2
                            && a.iter()
                                .all(|d| d.as_array().is_some_and(|indices| indices.len()
                                    <= frontier.len()
                                    && indices.iter().all(|v| v
                                        .as_u64()
                                        .is_some_and(|k| k < frontier.len() as u64))))),
                    "Invalid overlap dependencies"
                );
                &spec["jobs"]
            } else {
                spec
            };
            pair.as_array()
                .filter(|a| a.len() == 2)
                .context("Expected a job pair")?
        } else {
            message["jobs"].as_array().context("Expected jobs")?
        };
        for job in jobs {
            ensure!(
                job["role"] != "verifier" || run["decisions"] != true || answer_is_yes(root, id)?,
                "Verification requires approval"
            );
            ensure!(
                job.as_object().is_some_and(|o| o
                    .keys()
                    .all(|k| matches!(k.as_str(), "role" | "task" | "lens" | "data")))
                    && job["role"]
                        .as_str()
                        .is_some_and(|r| run["routes"][r].is_object())
                    && job["task"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 8192)
                    && (job["lens"].is_null() || job["lens"].as_str().is_some_and(valid)),
                "Invalid job or undeclared role"
            );
        }
        let current = read(&db(root)?, id)?;
        ensure!(
            current["steps"].as_array().unwrap().len() + jobs.len()
                <= run["calls"].as_u64().unwrap() as usize,
            "Call allowance exceeded"
        );
        for (provider, cap) in run["provider_calls"].as_object().into_iter().flatten() {
            let used = current["steps"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|step| {
                    run["routes"][step["role"].as_str().unwrap()]["provider"] == *provider
                })
                .count();
            let requested = jobs
                .iter()
                .filter(|job| run["routes"][job["role"].as_str().unwrap()]["provider"] == *provider)
                .count();
            ensure!(
                used + requested <= cap.as_u64().unwrap() as usize,
                "{provider} call allowance exceeded"
            );
        }
        batch += 1;
        let start = current["steps"].as_array().unwrap().len();
        let mut cached = vec![];
        let mut queued = vec![];
        for (i, job) in jobs.iter().enumerate() {
            let step = &prior["steps"][start + i];
            // A newer FAMILY-latest release is a different worker.
            let route = routing::effective(run, &json!(batch), job["role"].as_str().unwrap())?;
            let parents = frontier
                .iter()
                .enumerate()
                .filter_map(|(index, &k)| {
                    let selected = if legacy && split {
                        (current["steps"][k]["lens"] == "ledger") == (i == 1)
                    } else {
                        deps[i]
                            .as_array()
                            .is_none_or(|d| d.iter().any(|v| v == index as u64))
                    };
                    selected.then_some(k)
                })
                .collect::<Vec<_>>();
            let depends = json!(
                parents
                    .iter()
                    .map(|k| format!("step-{k}"))
                    .collect::<Vec<_>>()
            );
            let digest = hash(job);
            let reuse = step["state"] == "complete"
                && step["input"] == digest
                && step["route"] == route
                && step["batch"] == batch
                && (step["dependsOn"].is_null() || step["dependsOn"] == depends)
                && parents
                    .iter()
                    .all(|&k| current["steps"][k]["reused"] == true)
                && step["output"]["gaps"].as_array().is_some_and(Vec::is_empty);
            cached.push(reuse.then(|| step["output"].clone()));
            let data = &job["data"];
            let input = if data.to_string().len() <= 4096 {
                data.clone()
            } else {
                json!({"digest":hash(data),"omitted":true})
            };
            let mut record = json!({"batch":batch,"route":route,"role":job["role"],"lens":job["lens"],"task":job["task"],"data":input,
                "input":digest,"state":"queued","reused":reuse,"dependsOn":depends});
            if split && i == 1 {
                background = Some(start + i);
                record["branch"] = if job["lens"] == "walkthrough" {
                    "walkthrough"
                } else {
                    "background"
                }
                .into();
            }
            queued.push(record);
        }
        active(root, id, |r| {
            let steps = r["steps"].as_array_mut().context("Missing steps")?;
            ensure!(steps.len() == start, "Concurrent step admission");
            steps.extend(queued);
            Ok(())
        })?;
        for (i, (job, cache)) in jobs.iter().cloned().zip(cached).enumerate() {
            let index = start + i;
            pending.push(async move {
                let _permit = permits
                    .acquire()
                    .await
                    .expect("run semaphore is never closed");
                (
                    index,
                    attempt(root, id, run, &job, evidence, index, cache, slots, lead).await,
                )
            });
        }
        // Keep polling the independent job alongside each subsequent request.
        // Its completed result can arrive before or after any foreground batch.
        let mut remaining = jobs.len() - usize::from(split);
        if remaining > 0 {
            frontier = (start..start + remaining).collect();
        }
        let mut results = vec![V::Null; remaining];
        while remaining > 0 {
            let (index, result) = pending.next().await.context("Missing workflow job")?;
            if Some(index) == background {
                saved = Some(result?);
            } else {
                results[index - start] = result?;
                remaining -= 1;
            }
        }
        answer = if split {
            results.remove(0)
        } else {
            V::Array(results)
        };
    }
    bail!("Program exceeded phase limit")
}
pub(super) async fn attempt(
    root: &Path,
    id: &str,
    run: &V,
    job: &V,
    evidence: &V,
    index: usize,
    cache: Option<V>,
    slots: &Semaphore,
    lead: &worker::Lead,
) -> Result<V> {
    let role = job["role"].as_str().context("Expected role")?;
    let current = read(&db(root)?, id)?;
    let route = &current["steps"][index]["route"];
    ensure!(
        route.is_object()
            && job["task"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.len() <= 8192),
        "Undeclared role or oversized instruction"
    );
    let _permit = if cache.is_none() {
        Some(slots.acquire().await?)
    } else {
        None
    };
    // A VM may request its next phase while the service is draining.
    // Leave the saved steps for startup reconciliation instead of dispatching.
    if shutdown::draining() {
        return Err(shutdown::Paused.into());
    }
    if let Some(owner) = run["owner"].as_str() {
        owner_live(root, owner)?;
    }
    active(root, id, |v| {
        if run["fixture"] != true {
            let cfg = settings(&db(root)?)?;
            if let Some(alt) = run["switched"][role]["profile"].as_str() {
                let selected = &cfg["profiles"][run["profile"].as_str().unwrap()];
                ensure!(
                    selected["fallback"] == alt
                        && models::concrete(
                            &run["models"],
                            &catalog::resolve(&cfg, alt)?["roles"][role]
                        )? == *route,
                    "Fallback revoked"
                );
            }
            let project = if let Some(project) = run["researchProject"].as_str() {
                project.to_string()
            } else if run["target"] == "input" {
                String::new()
            } else {
                review::coordinate(run["target"].as_str().unwrap())?
                    .0
                    .to_lowercase()
            };
            for a in [
                &cfg["profiles"][run["profile"].as_str().unwrap()]["allowed"],
                &cfg["projects"][project]["allowed"],
            ] {
                if let Some(list) = a.as_array() {
                    ensure!(list.contains(&route["provider"]), "Access revoked")
                }
            }
        }
        v["phase"] = if run["research"].is_object() {
            json!(research::title(job))
        } else {
            json!(role)
        };
        v["steps"][index]["state"] = json!("running");
        v["steps"][index]["started"] = json!(now());
        Ok(())
    })?;
    let mut usage = V::Null;
    let mut sizes = V::Null;
    let result = match cache {
        Some(value) => Ok(value),
        None => {
            worker::call(
                root, run, job, evidence, route, &mut usage, &mut sizes, lead,
            )
            .await
        }
    };
    let mut value = V::Null;
    active(root, id, |v| {
        let s = &mut v["steps"][index];
        s["finished"] = json!(now());
        s["usage"] = usage;
        if !sizes.is_null() {
            s["bytes"] = sizes;
        }
        match result {
            Ok(output) => {
                s["state"] = json!("complete");
                s["output"] = output.clone();
                value = output
            }
            Err(e) => {
                s["state"] = json!("failed");
                s["error"] = json!(format!("{e:#}"));
                // Only the approved report program receives validation feedback.
                // Transport, quota and provider failures are never retried here.
                if run["regenerate"].is_string()
                    && job["lens"] == "walkthrough"
                    && let Some(error) = e.downcast_ref::<review::structure::InvalidPage>()
                {
                    s["pageRejected"] = json!(true);
                    value = json!({"invalidPage":error.0.chars().take(1800).collect::<String>()});
                }
            }
        }
        Ok(())
    })?;
    Ok(value)
}
