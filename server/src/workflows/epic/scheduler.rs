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

pub(super) fn resume(root: &Path, run: &mut V, q: &V) -> Result<()> {
    ensure!(run["state"] != "running", "Epic is already running");
    flock::resume(root, text(run, "id")?)?;
    // Retain all effects and reservations. Interrupted child actions are
    // reconciled by launch key and revision inside the controller lease.
    run["recovering"] = true.into();
    if !run["delivery"].is_null() {
        ensure!(
            run["unattended"] != true,
            "Resolve the pending delivery before unattended work"
        );
        return Ok(());
    }
    for key in names(&run["stories"]) {
        let row = &mut run["stories"][&key];
        if row["platformFailure"] == true && row["child"].is_string() {
            row["state"] = "running".into();
            row["platformFailure"] = false.into();
            row["retryPlatform"] = true.into();
            if q["story"] == key {
                return Ok(());
            }
        }
        if row["retryResearch"] == true {
            row["retryResearch"] = false.into();
            row["state"] = "ready".into();
            row["needsHuman"] = V::Null;
            if q["story"] == key {
                return Ok(());
            }
        }
    }
    if let Some(key) = q["story"].as_str() {
        let row = run["stories"].get_mut(key).context("Unknown story")?;
        ensure!(
            row["state"] == "needs-human" && row["label"] != "human-only",
            "Only a blocked build can be reopened"
        );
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
    Ok(())
}

fn approve(run: &mut V, q: &V) -> Result<()> {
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
        } else {
            row["state"] = "needs-human".into();
            row["needsHuman"] = "Dropped from approved wave".into();
        }
    }
    store::decision(
        run,
        json!({"wave":run["wave"],"approved":approved,"unattended":run["unattended"]}),
    );
    run["wave"] = json!([]);
    run["admitted"] = json!(approved);
    run["stage"] = "dispatch".into();
    Ok(())
}

pub(super) fn decide(run: &mut V, q: &V) -> Result<()> {
    ensure!(
        run["stage"] == "wave" && run["state"] == "waiting",
        "No pending wave"
    );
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

fn report(run: &V) -> String {
    let key = run["epic"].as_str().unwrap_or_default();
    let title = run["title"].as_str().unwrap_or_default().trim();
    let mut lines = vec![if title.is_empty() || title == key {
        format!("# {key}")
    } else {
        format!("# {key} · {title}")
    }];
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
    tracker::report_epic(run);
    tracker::flush(root, run)?;
    run["state"] = "waiting".into();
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
        children::poll(root, run, true)?;
        run["recovering"] = false.into();
        if !has_children(run) && strings(&run["admitted"]).next().is_none() {
            tracker::refresh(root, run)?;
            delivery::reconcile(run)?;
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
    loop {
        active(root, run)?;
        if crate::workflows::shutdown::draining() {
            return Ok(());
        }
        let changed = children::poll(root, run, false)?;
        children::invalidate(run);
        let (running, slots) = capacity(run);
        if !changed && running > 0 && idle > 0 {
            thread::sleep(Duration::from_millis(400));
            continue;
        }
        idle += 1;
        planning::graph(run)?;
        if slots > 0 && strings(&run["ready"]).next().is_some() {
            check(root, run)?;
            run["stage"] = "research".into();
            run["summary"] = if slots == 1 {
                "Researching one story".into()
            } else {
                format!("Researching up to {slots} stories").into()
            };
            store::save(root, run)?;
            let wave = research::wave(root, run, slots)?;
            if !wave.is_empty() {
                run["wave"] = json!(wave);
                if run["unattended"] != true {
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
            let summary = format!(
                "No active builds · {built} built · {pending} awaiting human input. Resume after external reviews or merges."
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
