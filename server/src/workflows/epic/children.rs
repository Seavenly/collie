//! A reservation is durable before the first Feature request. Re-open the
//! child by its launch key after any interruption, even if the controller
//! had no chance to record the returned child ID.
use super::*;

fn request(run: &V, key: &str) -> Result<V> {
    let story = &run["stories"][key];
    let brief = &story["brief"];
    ensure!(
        run["tip"] == brief["tip"] && research::bases(run, key)? == brief["stackedOn"],
        "Base changed for {key}. Review the wave again."
    );
    let goal = format!("{}\n{}", text(story, "summary")?, text(brief, "goal")?);
    Ok(
        json!({"action":"feature_preview","program":run["program"],"definition":run["definition"],"childPlan":run["strategy"]["child"],"story":key,"goal":goal,"acceptance":brief["acceptance"],
        "story_evidence":story["description"],"constraints":brief["constraints"],"exclusions":brief["exclusions"],
        "base":brief["stackBase"],"repo":run["repo"],"owner":run["owner"],"parent":run["id"],
        "profile":run["profile"],"execution":run["execution"],"jira":false,"gate":run["gate"],
        "stackedOn":brief["stackedOn"],"max_retries":run["max_retries"],"max_fix_rounds":run["max_fix_rounds"]}),
    )
}

pub(super) fn start(root: &Path, run: &mut V, key: &str) -> Result<()> {
    if let Err(error) = launch(root, run, key) {
        scheduler::active(root, run)?;
        let reservation = text(&run["stories"][key], "reservation")?;
        if feature::by_key(root, reservation)?.is_some() {
            return Err(error);
        }
        // An invalid brief is local to this story. Do not strand the
        // reservation or prevent independent approved stories from starting.
        let row = &mut run["stories"][key];
        row["state"] = "needs-human".into();
        row["needsHuman"] = format!("Feature launch failed: {error:#}").into();
        store::save(root, run)?;
    }
    Ok(())
}

fn launch(root: &Path, run: &mut V, key: &str) -> Result<()> {
    let launch = text(&run["stories"][key], "reservation")?.to_owned();
    let child = if let Some(child) = feature::by_key(root, &launch)? {
        child
    } else {
        scheduler::active(root, run)?;
        let preview = feature::handle(root, &request(run, key)?)?;
        ensure!(
            preview["baseSha"] == run["stories"][key]["stackBase"]
                && preview["gate"] == run["gate"],
            "Feature preview changed"
        );
        scheduler::active(root, run)?;
        let created = feature::handle(
            root,
            &json!({"action":"feature_start","receipt":preview["receipt"],"key":launch}),
        )?;
        if scheduler::active(root, run).is_err() {
            let _ = feature::handle(root, &json!({"action":"feature_cancel","id":created["id"]}));
            bail!("Epic cancelled")
        }
        created
    };
    ensure!(
        child["parent"] == run["id"] && child["story"] == key,
        "Child identity mismatch"
    );
    let row = &mut run["stories"][key];
    row["child"] = child["id"].clone();
    row["branch"] = child["branch"].clone();
    row["worktree"] = child["worktree"].clone();
    row["runs"]
        .as_array_mut()
        .context("Missing story history")?
        .push(child["id"].clone());
    tracker::transition(run, key, "In Progress");
    store::save(root, run)
}

pub(super) fn cancel(root: &Path, run: &V) -> Result<()> {
    let mut failures = vec![];
    for key in names(&run["stories"]) {
        let story = &run["stories"][&key];
        if story["state"] != "running" {
            continue;
        }
        if let Some(launch) = story["reservation"].as_str()
            && let Some(child) = feature::by_key(root, launch)?
            && let Err(e) =
                feature::handle(root, &json!({"action":"feature_cancel","id":child["id"]}))
        {
            failures.push(format!("{key}: {e}"));
        }
    }
    ensure!(
        failures.is_empty(),
        "Review cancelled children: {}",
        failures.join(", ")
    );
    Ok(())
}

fn unfinished(v: &V) -> bool {
    v.as_array().is_some_and(|a| !a.is_empty()) || v.as_str().is_some_and(|s| !s.is_empty())
}

fn settle(run: &mut V, key: &str, child: &V) {
    let story = &mut run["stories"][key];
    for field in [
        "reviewedHead",
        "reviewSlug",
        "localReviewId",
        "outcome",
        "stageStatus",
        "audit",
        "branch",
        "worktree",
    ] {
        story[field] = child[field].clone();
    }
    let result = &child["outcome"];
    let reason = if child["reviewUncertain"] == true {
        Some("Interrupted assessment. Inspect the Feature before requesting a fresh review.")
    } else if child["state"] != "complete" {
        Some(child["error"].as_str().unwrap_or("Feature interrupted"))
    } else if unfinished(&result["uncoveredAcceptance"]) {
        Some("Uncovered acceptance criteria")
    } else if unfinished(&result["stuck"]) || unfinished(&result["notAttempted"]) {
        Some("Unfinished feature slices")
    } else if child["failureKind"] == "review" {
        Some("Review incomplete")
    } else if child["agentApproved"] != true {
        Some("Review the unresolved feature outcome")
    } else {
        None
    };
    story["state"] = if reason.is_none() {
        "built"
    } else {
        "needs-human"
    }
    .into();
    story["agentApproved"] = json!(reason.is_none() && story["continuations"] == 0);
    story["needsHuman"] = json!(reason);
    story["failureKind"] = child["failureKind"].clone();
    if reason.is_some() && child["failureKind"] == "provider" {
        story["platformFailure"] = true.into();
    }
    tracker::report_story(run, key);
}

// A partial review may need a human later. Keep the Feature's slot
// until the owner finishes its audit and records the terminal outcome.
fn active_child(child: &V) -> bool {
    matches!(
        child["state"].as_str(),
        Some("queued" | "running" | "waiting")
    )
}

fn retry(run: &V, key: &str, child: &V) -> Option<&'static str> {
    if child["reviewUncertain"] == true {
        return None;
    }
    let story = &run["stories"][key];
    if child["state"] == "complete"
        && story["continuations"] == 0
        && unfinished(&child["outcome"]["stuck"])
    {
        Some("feature_resume")
    } else if (child["state"] == "complete" || child["state"] == "failed")
        && child["failureKind"] == "review"
        && story["reviewRetried"] != true
    {
        Some("feature_review")
    } else {
        None
    }
}

// Record the expected revision before relaunch. A stale revision means the
// request already reached Feature or the human changed it in the meantime.
fn retry_child(root: &Path, run: &mut V, key: &str, child: &V, action: &str) -> Result<()> {
    run["stories"][key]["pendingRetry"] = json!({"action":action,"revision":child["revision"]});
    store::save(root, run)?;
    if crate::workflows::shutdown::draining() || !tracker::retry_allowed(root, run, key)? {
        return store::save(root, run);
    }
    scheduler::active(root, run)?;
    feature::handle(
        root,
        &json!({"action":action,"id":child["id"],"revision":child["revision"]}),
    )?;
    run["stories"][key]["pendingRetry"] = V::Null;
    store::save(root, run)
}

// A user can reopen Feature directly without touching the Epic revision.
// Delivery and stacking must never rely on an older review of the same SHA.
pub(super) fn current(root: &Path, story: &V) -> Result<()> {
    let id = text(story, "child")?;
    let result = feature::handle(
        root,
        &json!({"action":"feature_inspect","id":id,"since":story["childRevision"]}),
    )?;
    ensure!(
        result["unchanged"] == true,
        "Feature changed for {id}. Resume the epic before continuing."
    );
    Ok(())
}

pub(super) fn poll(root: &Path, run: &mut V, recovering: bool) -> Result<bool> {
    let mut changed = false;
    for key in names(&run["stories"]) {
        if run["jiraReadWarning"].is_string() {
            break;
        }
        if run["retryTarget"].is_string() && run["retryTarget"] != key {
            continue;
        }
        let row = &run["stories"][&key];
        if row["state"] != "running" {
            // A user can explicitly re-review an uncertain assessment in
            // the original Feature. Reconcile its revision without rebuilding.
            let manual_review = row["state"] == "needs-human"
                && row["failureKind"] == "uncertain-assessment"
                && row["child"].is_string();
            if !recovering || (row["state"] != "built" && !manual_review) {
                continue;
            }
            let child = feature::handle(
                root,
                &json!({"action":"feature_inspect","id":row["child"],"since":row["childRevision"]}),
            )?;
            if child["unchanged"] == true {
                continue;
            }
            let row = &mut run["stories"][&key];
            row["state"] = "running".into();
            row["agentApproved"] = false.into();
            row["ownerApproved"] = false.into();
        }
        if !run["stories"][&key]["child"].is_string() {
            // An interruption can precede Feature's atomic launch. Recheck
            // the original reservation against current Jira and Git evidence
            // at dispatch before issuing any previously unsent request.
            let launch = text(&run["stories"][&key], "reservation")?;
            if recovering && feature::by_key(root, launch)?.is_none() {
                let row = &mut run["stories"][&key];
                row["state"] = "ready".into();
                row["reservation"] = V::Null;
                if !run["admitted"].is_array() {
                    run["admitted"] = json!([]);
                }
                run["admitted"].as_array_mut().unwrap().push(json!(key));
                changed = true;
                continue;
            }
            start(root, run, &key)?;
            if run["stories"][&key]["state"] != "running" {
                changed = true;
                continue;
            }
        }
        let row = &run["stories"][&key];
        let child = feature::handle(root, &json!({"action":"feature_inspect","id":row["child"]}))?;
        ensure!(
            child["parent"] == run["id"] && child["story"] == key,
            "Feature belongs to a different epic"
        );
        let pending = row["pendingRetry"].clone();
        if pending.is_object() && pending["revision"] == child["revision"] {
            retry_child(root, run, &key, &child, text(&pending, "action")?)?;
            continue;
        }
        if row["childRevision"] != child["revision"] || pending.is_object() {
            let row = &mut run["stories"][&key];
            row["pendingRetry"] = V::Null;
            row["childRevision"] = child["revision"].clone();
            row["childState"] = child["state"].clone();
            row["childStage"] = child["stage"].clone();
            row["flockProgress"] = json!({
                "id":child["id"],
                "slices":child["plan"]["slices"].as_array().map_or(0,Vec::len),
                "done":child["completed"].as_object().map_or(0,serde_json::Map::len),
                "finished":child["state"]=="complete",
                "failing":child["state"]=="failed" || child["stuck"].as_object().is_some_and(|m| !m.is_empty())
            });
            changed = true;
        }
        if active_child(&child) {
            continue;
        }
        match child["state"].as_str() {
            _ if child["reviewUncertain"] == true => {
                settle(run, &key, &child);
                changed = true;
                continue;
            }
            Some("failed") if recovering && run["stories"][&key]["retryPlatform"] == true => {
                run["stories"][&key]["retryPlatform"] = false.into();
                retry_child(root, run, &key, &child, "feature_resume")?;
                continue;
            }
            Some("interrupted" | "cancelled") if recovering => {
                retry_child(root, run, &key, &child, "feature_resume")?;
                continue;
            }
            _ => {}
        }
        if let Some(action) = retry(run, &key, &child) {
            if action == "feature_resume" {
                run["stories"][&key]["continuations"] = 1.into();
            } else {
                run["stories"][&key]["reviewRetried"] = true.into();
            }
            retry_child(root, run, &key, &child, action)?;
        } else {
            settle(run, &key, &child);
            changed = true;
        }
    }
    if changed {
        store::save(root, run)?;
    }
    Ok(changed)
}

pub(super) fn invalidate(run: &mut V) {
    // Propagate invalidity transitively, even if iteration order differs
    // from dependency order. An accepted merge can legitimately include
    // owner fixes after the originally reviewed head.
    loop {
        let mut changed = false;
        for key in names(&run["stories"]) {
            let row = &run["stories"][&key];
            if matches!(
                row["state"].as_str(),
                Some("done" | "needs-human" | "integrated" | "follow-up" | "running")
            ) {
                continue;
            }
            for dep in names(&row["stackedOn"]) {
                let parent = &run["stories"][&dep];
                if parent["state"] == "done" || parent["state"] == "integrated" {
                    continue;
                }
                if parent["state"] != "built"
                    || parent["agentApproved"] != true
                    || parent["reviewedHead"] != row["stackedOn"][&dep]
                {
                    let row = &mut run["stories"][&key];
                    row["state"] = "needs-human".into();
                    row["agentApproved"] = false.into();
                    row["staleBase"] = dep.clone().into();
                    row["needsHuman"] = format!("Stale base: {dep}").into();
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_assessment_requires_explicit_review() {
        let mut run = json!({"stories":{"A":{"continuations":0}}});
        let child = json!({"reviewUncertain":true,"state":"complete","failureKind":"review"});
        for state in ["queued", "running", "waiting"] {
            assert!(active_child(&json!({"state":state,"reviewUncertain":true})));
        }
        assert!(!active_child(&child));
        assert!(retry(&run, "A", &child).is_none());
        settle(&mut run, "A", &child);
        assert_eq!(run["stories"]["A"]["state"], "needs-human");
    }

    #[test]
    fn rejection_invalidates_descendants() {
        let mut run = json!({"stories":{
            "E-1":{"state":"built","stackedOn":{"E-2":"b"},"agentApproved":true},
            "E-2":{"state":"built","stackedOn":{"E-3":"c"},"reviewedHead":"b","agentApproved":true},
            "E-3":{"state":"needs-human","reviewedHead":"c","agentApproved":false}
        }});
        invalidate(&mut run);
        assert_eq!(run["stories"]["E-1"]["staleBase"], "E-2");
        assert_eq!(run["stories"]["E-2"]["agentApproved"], false);
    }
}
