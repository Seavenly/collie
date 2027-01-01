//! Drive ready work without occupying an agent slot. Humans approve the
//! exact researched wave. Unattended operation only covers local builds.
use super::*;
use std::thread;

pub(super) fn active(root: &Path, run: &V) -> Result<()> {
    let id = text(run, "id")?;
    ensure!(
        !root.join("workflows.disabled").exists(),
        "Trails is disabled"
    );
    let running: bool = db(root)?.query_row(
        "SELECT state='running' AND revision=? FROM flock_epics WHERE id=?",
        params![run["revision"].as_i64(), id],
        |r| r.get(0),
    )?;
    ensure!(running, "Epic stopped or changed");
    Ok(())
}

pub(super) fn spawn(root: &Path, run: V, lease: fs::File) -> Result<V> {
    let root = root.to_path_buf();
    let initial = run.clone();
    let work = crate::workflows::shutdown::Work::track();
    thread::Builder::new()
        .name("flock-epic".into())
        .spawn(move || {
            let _work = work;
            let _lease = lease;
            let mut run = run;
            if let Err(err) = drive(&root, &mut run) {
                if let Ok(mut pending) = store::load(&root, run["id"].as_str().unwrap_or(""))
                    && pending["state"] == "running"
                {
                    pending["error"] = format!("{err:#}").into();
                    pending["summary"] = "Epic paused. Inspect the failure and resume.".into();
                    pending["state"] = "failed".into();
                    delivery::record_failure(&mut pending);
                    if let Err(e) = store::save(&root, &mut pending) {
                        eprintln!("Could not record epic failure: {e:#}")
                    }
                }
            }
        })?;
    Ok(initial)
}

pub(super) fn cancel(root: &Path, id: &str, revision: &V) -> Result<V> {
    for _ in 0..5 {
        let mut run = store::load(root, id)?;
        // Stop can race a scheduler save. Recheck the confirmed revision on
        // every retry so an older decision cannot stop a later wave.
        ensure!(
            revision.is_null() || *revision == run["revision"],
            "Epic changed. Reopen it before stopping."
        );
        if run["state"] == "complete" {
            return Ok(run);
        }
        ensure!(
            run["delivery"].is_null() || run["state"] != "running",
            "Delivery is in progress. Inspect its receipt before stopping."
        );
        if run["state"] != "cancelled" {
            run["state"] = "cancelled".into();
            run["summary"] = "Stopped. Worktrees and reviews retained.".into();
            if store::save(root, &mut run).is_err() {
                continue;
            }
        }
        flock::cancel(root, id)?;
        children::cancel(root, &run)?;
        return Ok(run);
    }
    bail!("Epic changed while stopping. Reopen it.")
}

pub(super) fn has_children(run: &V) -> bool {
    names(&run["stories"])
        .iter()
        .any(|k| run["stories"][k]["state"] == "running")
}

pub(super) fn retryable(row: &V) -> bool {
    row["state"] == "needs-human"
        && matches!(row["label"].as_str(), Some("agent-auto" | "human-gate"))
        && row["jiraDone"] != true
        && row["landed"] != true
        && row["humanDone"] != true
        && row["failureKind"] != "uncertain-assessment"
}

pub(super) fn resume(root: &Path, run: &mut V, q: &V) -> Result<()> {
    ensure!(run["state"] != "running", "Epic is already running");
    // A story retry owns exactly one admission, even across a wave approval.
    run["retryTarget"] = q["story"].clone();
    run["deferredPass"] = json!([]);
    run["researchHeld"] = false.into();
    run["researchLimited"] = false.into();
    if let Some(key) = q["story"].as_str() {
        run["unattended"] = false.into();
        store::decision(run, json!({"retryStory":key}));
    }
    // Retain all effects and reservations. Interrupted child actions are
    // reconciled by launch key and revision inside the controller lease.
    run["recovering"] = true.into();
    if !run["delivery"].is_null() {
        ensure!(
            run["unattended"] != true,
            "Resolve the pending delivery before unattended work"
        );
        return flock::resume(root, text(run, "id")?);
    }
    for key in names(&run["stories"]) {
        if q["story"].is_string() && q["story"] != key {
            continue;
        }
        let row = &mut run["stories"][&key];
        if !retryable(row) {
            continue;
        }
        if row["platformFailure"] == true && row["child"].is_string() {
            row["state"] = "running".into();
            row["platformFailure"] = false.into();
            row["retryPlatform"] = true.into();
            if q["story"] == key {
                return flock::resume(root, text(run, "id")?);
            }
        }
        if row["retryResearch"] == true {
            row["retryResearch"] = false.into();
            row["state"] = "ready".into();
            row["needsHuman"] = V::Null;
            if q["story"] == key {
                return flock::resume(root, text(run, "id")?);
            }
        }
    }
    if let Some(key) = q["story"].as_str() {
        let row = run["stories"].get_mut(key).context("Unknown story")?;
        ensure!(retryable(row), "Only a blocked build can be reopened");
        if row["child"].is_string() {
            let child =
                feature::handle(root, &json!({"action":"feature_inspect","id":row["child"]}))?;
            ensure!(
                !matches!(
                    child["state"].as_str(),
                    Some("running" | "waiting" | "queued")
                ),
                "This story still has an active feature"
            );
        }
        for k in [
            "brief",
            "approvedHead",
            "ownerApproved",
            "agentApproved",
            "childRevision",
            "childState",
            "childStage",
            "pendingRetry",
            "platformFailure",
            "retryPlatform",
            "failureKind",
            "flockProgress",
            "stageStatus",
            "audit",
            "stackBase",
            "stackedOn",
            "child",
            "reservation",
            "reviewSlug",
            "localReviewId",
            "reviewedHead",
            "needsHuman",
            "staleBase",
            "reviewRetried",
            "outcome",
        ] {
            row[k] = V::Null;
        }
        row["continuations"] = 0.into();
        row["state"] = "ready".into();
        store::decision(run, json!({"rebuild":key}));
    }
    run["stage"] = "reconcile".into();
    flock::resume(root, text(run, "id")?)
}

fn approve(run: &mut V, q: &V) -> Result<()> {
    ensure!(
        writable::includes(run, "delegate"),
        "This strategy does not delegate builds"
    );
    let decision = text(q, "decision")?;
    ensure!(
        matches!(decision, "approve" | "reject"),
        "Approve or reject this wave"
    );
    let keys = planning::select(run, q)?;
    let mut approved = vec![];
    for key in strings(&run["wave"]).map(str::to_owned).collect::<Vec<_>>() {
        let row = &mut run["stories"][&key];
        if decision == "approve" && keys.contains(&key) {
            if let Some(goal) = q["edits"][&key].as_str() {
                ensure!(
                    !goal.trim().is_empty() && goal.len() <= 8192,
                    "Invalid brief edit for {key}"
                );
                row["brief"]["goal"] = goal.into();
            }
            approved.push(key);
        } else if decision == "approve" && q["defer_unselected"] == true {
            row["deferred"] = "Deferred until Resume Epic".into();
            if !run["deferredPass"].is_array() {
                run["deferredPass"] = json!([]);
            }
            run["deferredPass"].as_array_mut().unwrap().push(json!(key));
        } else {
            row["state"] = "needs-human".into();
            row["needsHuman"] = "Dropped from approved wave".into();
        }
    }
    if let Some(group) = q["group_approvals"].as_bool() {
        run["groupApprovals"] = group.into();
    }
    store::decision(
        run,
        json!({"wave":run["wave"],"approved":approved,"unattended":run["unattended"],
            "deferUnselected":q["defer_unselected"],"groupApprovals":run["groupApprovals"]}),
    );
    run["wave"] = json!([]);
    run["admitted"] = json!(approved);
    run["stage"] = "dispatch".into();
    Ok(())
}

pub(super) fn decide(root: &Path, run: &mut V, q: &V) -> Result<()> {
    ensure!(
        run["stage"] == "wave" && run["state"] == "waiting",
        "No pending wave"
    );
    if q["decision"] == "approve" {
        allowance::admit(root, run, planning::select(run, q)?.len())?;
    }
    approve(run, q)?;
    // A rolling wave can outlive a service restart. Reconcile siblings
    // before spending the newly approved slots.
    run["recovering"] = has_children(run).into();
    Ok(())
}

fn dispatch(root: &Path, run: &mut V) -> Result<()> {
    let Some(keys) = run["admitted"]
        .as_array()
        .cloned()
        .filter(|v| !v.is_empty())
    else {
        return Ok(());
    };
    check(root, run)?;
    git::observe(run, false)?;
    // A wave can sit with an operator for hours. A reassigned story or
    // label change must withdraw its earlier authorization before launch.
    tracker::refresh(root, run)?;
    if run["jiraReadWarning"].is_string() {
        store::decision(
            run,
            json!({"withdrawn":keys,"reason":"tracker unavailable"}),
        );
        run["admitted"] = json!([]);
        return store::save(root, run);
    }
    allowance::admit(root, run, keys.len())?;
    children::invalidate(run);
    planning::graph(run)?;
    let (_, free) = capacity(run);
    for key in &keys {
        let key = key.as_str().context("Invalid reservation")?;
        let row = &run["stories"][key];
        if keys.len() > free
            || !strings(&run["ready"]).any(|k| k == key)
            || run["stories"].as_object().is_some_and(|stories| {
                stories.values().any(|other| {
                    other["state"] == "running"
                        && research::overlap(&row["brief"]["areas"], &other["brief"]["areas"])
                })
            })
            || row["brief"]["pin"] != research::pin(run, key, &research::bases(run, key)?)
        {
            store::decision(
                run,
                json!({"withdrawn":keys,"reason":"eligibility or base changed"}),
            );
            run["admitted"] = json!([]);
            return store::save(root, run);
        }
        for dep in names(&row["brief"]["stackedOn"]) {
            children::current(root, &run["stories"][&dep])?;
        }
    }
    for key in keys {
        if crate::workflows::shutdown::draining() {
            return Ok(());
        }
        let key = key.as_str().unwrap();
        let row = &mut run["stories"][key];
        row["state"] = "running".into();
        row["reservation"] = format!("{}-{}", key, uuid::Uuid::new_v4()).into();
        row["stackedOn"] = row["brief"]["stackedOn"].clone();
        row["stackBase"] = row["brief"]["stackBase"].clone();
        run["admitted"].as_array_mut().unwrap().retain(|k| k != key);
        store::save(root, run)?;
        children::start(root, run, key)?;
    }
    run["stage"] = "building".into();
    store::save(root, run)?;
    tracker::flush(root, run)
}

pub(super) fn report(run: &V) -> String {
    let key = run["epic"].as_str().unwrap_or_default();
    let title = run["title"].as_str().unwrap_or_default().trim();
    let mut lines = vec![if title.is_empty() || title == key {
        format!("# {key}")
    } else {
        format!("# {key} · {title}")
    }];
    if !writable::includes(run, "delegate") {
        lines.push(format!(
            "\n{}\n\n## Story briefs",
            run["summary"].as_str().unwrap_or_default()
        ));
        for key in strings(&run["researched"]) {
            let goal = run["stories"][key]["brief"]["goal"]
                .as_str()
                .unwrap_or_default();
            lines.push(format!("- {key} · {goal}"));
        }
        for key in names(&run["stories"]) {
            let row = &run["stories"][&key];
            if row["retryResearch"] == true {
                lines.push(format!(
                    "- {key} · {}",
                    row["needsHuman"].as_str().unwrap_or("Research needs retry")
                ));
            }
        }
        return lines.join("\n");
    }
    lines.push(format!(
        "\n{}\n\n## Review and landing order",
        run["summary"].as_str().unwrap_or("")
    ));
    for wave in run["waves"].as_array().into_iter().flatten() {
        for key in strings(wave) {
            let s = &run["stories"][key];
            let next = s["needsHuman"]
                .as_str()
                .or(s["deferred"].as_str())
                .or(s["why"].as_str())
                .unwrap_or("");
            lines.push(format!(
                "- {key} · {} · {next} · {}",
                s["state"].as_str().unwrap_or(""),
                s["reviewSlug"].as_str().unwrap_or("no local review")
            ));
        }
    }
    if run["branch"] != run["target"] {
        lines.push("\nIntegrate approved blockers before their stacked dependents. Refreshes need a separate local review.".into());
    }
    lines.join("\n")
}

fn wait(root: &Path, run: &mut V, stage: &str, summary: String) -> Result<()> {
    run["stage"] = stage.into();
    run["summary"] = summary.into();
    run["report"] = report(run).into();
    if run["retryTarget"].is_null() {
        tracker::report_epic(run);
    }
    tracker::flush(root, run)?;
    run["state"] = "waiting".into();
    store::save(root, run)
}

// A research-only plan has no subsequent build or approval stage where
// the user could otherwise see and retry incomplete briefs.
fn finish_research(root: &Path, run: &mut V, mut wave: Vec<String>) -> Result<()> {
    if run["retryTarget"].is_string() {
        for key in strings(&run["researched"]) {
            if key != run["retryTarget"] && !wave.iter().any(|k| k == key) {
                wave.push(key.to_owned());
            }
        }
    }
    let summary = format!("Prepared {} story briefs. No builds requested.", wave.len());
    run["researched"] = json!(wave);
    if run["researchHeld"] == true {
        allowance::refresh(root, run)?;
        return wait(
            root,
            run,
            "allowance",
            format!("{summary} Research paused. Review limits before resuming."),
        );
    }
    if names(&run["stories"])
        .iter()
        .any(|key| run["stories"][key]["retryResearch"] == true)
    {
        return wait(
            root,
            run,
            "review",
            format!("{summary} Research failed for one or more stories. Resume to retry."),
        );
    }
    run["summary"] = summary.into();
    run["report"] = report(run).into();
    run["state"] = "complete".into();
    run["stage"] = "finished".into();
    store::save(root, run)
}

fn capacity(run: &V) -> (usize, usize) {
    let running = names(&run["stories"])
        .iter()
        .filter(|k| run["stories"][*k]["state"] == "running")
        .count();
    (
        running,
        (run["concurrency"].as_u64().unwrap_or(1) as usize).saturating_sub(running),
    )
}

fn drive(root: &Path, run: &mut V) -> Result<()> {
    active(root, run)?;
    if run["recovering"] == true {
        git::clean_interrupted(root, run)?;
    }
    if run["delivery"].is_object() {
        delivery::execute(root, run)?;
        planning::graph(run)?;
        let summary = run["summary"]
            .as_str()
            .unwrap_or("Delivery completed")
            .to_owned();
        return wait(root, run, "delivery-complete", summary);
    }
    let recovering = run["recovering"] == true;
    if recovering {
        if run["jiraReadWarning"].is_string() {
            tracker::refresh(root, run)?;
            if run["jiraReadWarning"].is_string() {
                return wait(
                    root,
                    run,
                    "tracker",
                    "Jira unavailable. Resume to recheck before launching work.".into(),
                );
            }
        }
        children::poll(root, run, true)?;
        if run["jiraReadWarning"].is_string() {
            return wait(
                root,
                run,
                "tracker",
                "Jira unavailable. Resume to recheck before launching work.".into(),
            );
        }
        run["recovering"] = false.into();
        if strings(&run["admitted"]).next().is_none() {
            tracker::refresh(root, run)?;
            if !has_children(run) && run["retryTarget"].is_null() {
                delivery::reconcile(run)?;
            }
        }
        run["wave"] = json!([]);
        store::save(root, run)?;
    }
    git::observe(run, true)?;
    if run["tip"].is_null() {
        return wait(
            root,
            run,
            "setup",
            "Integration branch missing. Preview its creation before launching work.".into(),
        );
    }
    // A preview may be approved minutes later. Dispatch never reads the
    // original UI fields or treats a changed branch as approved.
    if crate::workflows::shutdown::draining() {
        return Ok(());
    }
    dispatch(root, run)?;
    let mut idle = 0u32;
    let mut grouping = None;
    loop {
        active(root, run)?;
        if crate::workflows::shutdown::draining() {
            return Ok(());
        }
        let changed = children::poll(root, run, false)?;
        children::invalidate(run);
        let (running, slots) = capacity(run);
        if run["jiraReadWarning"].is_string() {
            return wait(
                root,
                run,
                "tracker",
                "Jira unavailable. Resume to recheck before launching work.".into(),
            );
        }
        if !changed && running > 0 && idle > 0 && grouping.is_none() {
            thread::sleep(Duration::from_millis(400));
            continue;
        }
        idle += 1;
        planning::graph(run)?;
        let candidates = research::candidates(run);
        if slots > 0 && !candidates.is_empty() {
            if slots == 1
                && running > 0
                && candidates.len() > 1
                && run["groupApprovals"] == true
                && run["unattended"] != true
                && grouping
                    .get_or_insert_with(std::time::Instant::now)
                    .elapsed()
                    < Duration::from_secs(5)
            {
                thread::sleep(Duration::from_millis(200));
                continue;
            }
            grouping = None;
            check(root, run)?;
            run["stage"] = "research".into();
            run["summary"] = if slots == 1 {
                "Researching one story".into()
            } else {
                format!("Researching up to {slots} stories").into()
            };
            store::save(root, run)?;
            let wave = research::wave(root, run, slots)?;
            if crate::workflows::shutdown::draining() {
                return Ok(());
            }
            if !writable::includes(run, "delegate") {
                return finish_research(root, run, wave);
            }
            if wave.is_empty() && run["researchHeld"] == true {
                allowance::refresh(root, run)?;
                return wait(root,run,"allowance","Research paused to preserve the build allowance. Review limits before resuming.".into());
            }
            if !wave.is_empty() {
                run["wave"] = json!(wave);
                allowance::refresh(root, run)?;
                if run["unattended"] != true
                    || run["waveBudget"]["fit"].as_u64().unwrap_or(0) < wave.len() as u64
                {
                    let mut summary = if wave.len() == 1 {
                        "Review one story brief before launching".to_owned()
                    } else {
                        format!("Review {} story briefs before launching", wave.len())
                    };
                    if running > 0 {
                        summary.push_str(&format!(" · Active builds: {running}"));
                    }
                    return wait(root, run, "wave", summary);
                }
                allowance::admit(root, run, wave.len())?;
                approve(run, &json!({"decision":"approve"}))?;
                dispatch(root, run)?;
                idle = 0;
                continue;
            }
        }
        if running == 0 {
            planning::graph(run)?;
            let built = names(&run["stories"])
                .iter()
                .filter(|k| run["stories"][*k]["state"] == "built")
                .count();
            let pending = names(&run["stories"])
                .iter()
                .filter(|k| run["stories"][*k]["state"] == "needs-human")
                .count();
            let next = if strings(&run["deferredPass"]).next().is_some() {
                "Resume to reconsider deferred stories."
            } else if run["researchLimited"] == true || run["retryTarget"].is_string() {
                "Resume to consider remaining eligible stories."
            } else {
                "Resume after external reviews or merges."
            };
            let summary = format!(
                "No active builds · {built} built · {pending} awaiting human input. {next}"
            );
            return wait(root, run, "review", summary);
        }
        let summary = format!("Active Feature runs: {running}");
        if run["summary"] != summary || run["stage"] != "building" {
            run["stage"] = "building".into();
            run["summary"] = summary.into();
            store::save(root, run)?;
        }
        thread::sleep(Duration::from_millis(300));
    }
}
