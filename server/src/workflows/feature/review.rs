//! Review both acceptance and design at a pinned head. The final auditor
//! receives neither the earlier findings nor the build journal. Missing
//! evidence remains visible, even if the analyst or report generator fails.
use super::*;

pub(super) fn reset(run: &mut Run) {
    for key in [
        "assessment",
        "reviewUncertain",
        "review",
        "final",
        "coverage",
        "decisionLog",
        "failureKind",
        "report",
        "notes",
        "outcome",
        "registered",
        "localReviewId",
        "posted",
        "escalate",
        "reason",
        "summary",
        "finished",
        "audit",
        "reviewedHead",
        "fixRounds",
        "postReviewFixes",
        "openFindings",
        "followups",
        "rejected",
        "reviewErrors",
    ] {
        run[key] = V::Null;
    }
    for stage in [
        "critic",
        "completeness",
        "triage-review",
        "final-review",
        "triage-final",
        "coverage-final",
        "report",
        "audit",
        "register",
    ] {
        if let Some(map) = run["stageStatus"].as_object_mut() {
            map.remove(stage);
        }
    }
    increment(&mut run["reviewCycle"]);
}

pub(super) fn reopen(run: &mut Run) -> Result<()> {
    let wt = run.tree();
    git::identity(run)?;
    git::check_config(run)?;
    let head = git::revision(&wt, "HEAD")?;
    git::read(
        &wt,
        &["merge-base", "--is-ancestor", text(run, "head")?, &head],
    )?;
    run["head"] = json!(head);
    let tree = git::content(&wt, &wt, &head, &run["gate"])?;
    let index = git::read(&wt, &["write-tree"])?;
    ensure!(
        index == git::tree_id(&wt, &head)? || index == tree,
        "Partially staged edits. Resolve the index before a review-only run."
    );
    if tree != git::tree_id(&wt, &head)? {
        if index != tree {
            // Include existing work explicitly for review. The gate marks it
            // unverified instead of treating it as a passing builder slice.
            git::read(&wt, &["read-tree", &tree])?;
        }
        let id = format!("human-{}", run["reviewCycle"].as_u64().unwrap_or_default());
        git::commit(run, &id, "Changes present before review", &tree, false)?;
    }
    brief::write(run)?;
    run.status("build", "skipped");
    run.stage("review")
}
fn diff(run: &Run) -> Result<String> {
    let base = text(run, "baseSha")?;
    let head = text(run, "head")?;
    let text = git::read(
        &run.tree(),
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--stat",
            "--patch",
            base,
            head,
            "--",
        ],
    )?;
    if text.len() <= 100 * 1024 {
        return Ok(text);
    }
    Ok(format!(
        "{}\n[Diff truncated. Inspect files and flag uncovered areas.]",
        &text[..text.floor_char_boundary(100 * 1024)]
    ))
}
fn coverage_prompt(run: &Run, changes: &str) -> String {
    format!(
        r#"Check acceptance at the pinned feature head. Return {{"coverage":[{{"criterion":"A1","status":"covered","evidence":"concrete proof"}}],"gaps":[]}}. Include every criterion exactly once. Status is covered, partial, uncovered or deferred. For missing CI or live evidence use deferred. Provide a gap for each missing behavior as {{"criterion":"A1","behavior":"...","evidence":"...","blocksMerge":true}}. Do not rerun checks.
Verified commits: {}
Unfinished slices: {}
Diff:
{changes}"#,
        run["commits"], run["stuck"]
    )
}
fn critic_prompt(changes: &str, final_round: bool) -> String {
    let perspective = if final_round {
        "Fresh final review. Check independently for defects, gaps and unintended behavior."
    } else {
        "Review design, correctness, simplicity, compatibility and test quality. Look for weakened assertions, bypasses and accidental scope expansion."
    };
    format!(
        r#"{perspective} Return {{"findings":[{{"title":"specific defect","severity":"important","confidence":"high","evidence":"file and line with consequence","fixDirection":"minimal repair"}}],"decisions":[]}}. Use critical, important or minor. Return an empty findings array only after checking the actual changes.
Diff:
{changes}"#
    )
}
fn validate_coverage(run: &Run, v: V) -> Result<V> {
    let rows = v["coverage"]
        .as_array()
        .context("Acceptance coverage missing")?;
    ensure!(
        rows.len() == array(&run["brief"]["acceptance"]).len(),
        "Coverage must include every criterion"
    );
    for criterion in array(&run["brief"]["acceptance"]) {
        let r = rows
            .iter()
            .find(|item| item["criterion"] == criterion["id"])
            .context("Missing acceptance criterion")?;
        ensure!(
            matches!(
                text(r, "status")?,
                "covered" | "partial" | "uncovered" | "deferred"
            ),
            "Invalid acceptance status"
        );
        text(r, "evidence")?;
    }
    if !v["gaps"].is_null() {
        for gap in v["gaps"]
            .as_array()
            .context("Expected a list of acceptance gaps")?
        {
            ensure!(
                rows.iter().any(|row| row["criterion"] == gap["criterion"]),
                "Unknown criterion in acceptance gap"
            );
            text(gap, "behavior")?;
            text(gap, "evidence")?;
            ensure!(gap["blocksMerge"].is_boolean(), "Missing gap priority");
        }
    }
    Ok(v)
}
fn validate_findings(v: V) -> Result<V> {
    let rows = v["findings"]
        .as_array()
        .context("Reviewer omitted findings")?;
    for f in rows {
        text(f, "title")?;
        text(f, "evidence")?;
        ensure!(
            matches!(text(f, "severity")?, "critical" | "important" | "minor"),
            "Invalid severity"
        );
    }
    Ok(v)
}
fn accepted(run: &mut Run, stage: &str, result: Result<V>) -> V {
    match result {
        Ok(item) => {
            run.status(stage, "ok");
            item
        }
        Err(e) => {
            if e.is::<flock::UncertainAssessment>() {
                run["reviewUncertain"] = json!(true);
            }
            run.status(stage, "failed");
            run["failureKind"] = json!("review");
            run["reviewErrors"][stage] = json!(format!("{e:#}"));
            V::Null
        }
    }
}
fn missing(run: &Run, coverage: &V) -> Vec<V> {
    let mut rows = array(&coverage["gaps"]).to_vec();
    for c in array(&run["brief"]["acceptance"]) {
        let result = array(&coverage["coverage"])
            .iter()
            .find(|row| row["criterion"] == c["id"]);
        if result.is_some_and(|r| r["status"] == "covered" || r["status"] == "deferred") {
            continue;
        }
        if rows.iter().any(|r| r["criterion"] == c["id"]) {
            continue;
        }
        rows.push(json!({"criterion":c["id"],"behavior":c["text"],"evidence":result.map(|v|&v["evidence"]),"blocksMerge":true}));
    }
    rows
}

fn inspect(run: &mut Run, phase: &str, final_round: bool) -> Result<()> {
    let wt = run.tree();
    let changes = diff(run)?;
    let prompt = critic_prompt(&changes, final_round);
    let stage = if final_round {
        nested::Assessment::Final
    } else {
        nested::Assessment::Implementation
    };
    stage.admit(run)?;
    let critique = if final_round {
        let result = if run["composition"] == 1 {
            increment(&mut run["runStats"]["agents"]);
            nested::invoke(run, "auditor", &prompt, &wt)
        } else {
            build::ask(run, "auditor", &prompt, wt, false)
        }
        .and_then(validate_findings);
        accepted(run, "final-review", result)
    } else {
        if run["composition"] != 1 {
            run.checkpoint("Acceptance and design review")?;
        }
        let acceptance = coverage_prompt(run, &changes);
        let (covered, critiqued) = match writable::step(run, "assess")["order"].as_str() {
            Some("acceptance-first") => (
                nested::invoke(run, "reviewer", &acceptance, &wt),
                nested::invoke(run, "critic", &prompt, &wt),
            ),
            Some("critique-first") => {
                let critique = nested::invoke(run, "critic", &prompt, &wt);
                (nested::invoke(run, "reviewer", &acceptance, &wt), critique)
            }
            _ => thread::scope(|scope| {
                let r = &*run;
                let covered = scope.spawn(|| nested::invoke(r, "reviewer", &acceptance, &wt));
                let critiqued = nested::invoke(r, "critic", &prompt, &wt);
                (
                    covered
                        .join()
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("Acceptance reviewer stopped"))),
                    critiqued,
                )
            }),
        };
        increment(&mut run["runStats"]["agents"]);
        increment(&mut run["runStats"]["agents"]);
        let result = covered.and_then(|v| validate_coverage(run, v));
        run["coverage"] = accepted(run, "completeness", result);
        accepted(run, "critic", critiqued.and_then(validate_findings))
    };
    run.active()?;
    let mut items: Vec<V> = array(&critique["findings"]).to_vec();
    // A missing assessment is a review failure, never evidence of a
    // software defect. Report it without commissioning speculative edits.
    if !final_round && !run["coverage"].is_null() {
        for gap in missing(run, &run["coverage"]) {
            items.push(json!({"title":gap["behavior"],"evidence":gap["evidence"],"criterion":gap["criterion"],"severity":if gap["blocksMerge"]==false{"important"}else{"critical"}}))
        }
    }
    for (i, item) in items.iter_mut().enumerate() {
        item["id"] = json!(format!("{phase}-{}", i + 1));
    }
    for d in array(&critique["decisions"]) {
        push(&mut run["decisionLog"], d.clone())
    }
    if run["composition"] == 1 {
        run["assessment"]["state"] = json!(if critique.is_null()
            || (!final_round && run["coverage"].is_null())
        {
            "failed"
        } else {
            "complete"
        });
    }
    run[phase] = json!({"head":run["head"],"findings":items,"report":critique});
    run.save()?;
    run["assessment"] = V::Null;
    Ok(())
}
fn triage(run: &mut Run, phase: &str) -> Result<()> {
    let stage = format!("triage-{phase}");
    let findings = run[phase]["findings"].clone();
    if array(&findings).is_empty() {
        run.status(&stage, "skipped");
        run[phase]["repairs"] = json!([]);
        return run.save();
    }
    let prompt = format!(
        r#"Independently verify each finding against this change. Return {{"decisions":[{{"id":"original ID","verdict":"fix","reason":"evidence"}}],"fixSlices":[],"userDecisions":[],"replan":""}}. Give every finding exactly one verdict of fix, followup or reject. For verified defects group fixes by root cause and supply fixSlices shaped like {}. Use verificationMode=verify only for configured verification commands. Set replan only when a must-fix issue requires redesign.
Gate: {}
Findings: {findings}
Diff:
{}"#,
        build::SPEC,
        run["gate"],
        diff(run)?
    );
    let wt = run.tree();
    let result = build::ask(run, "verifier", &prompt, wt, false).and_then(|v| {
        let rows = v["decisions"]
            .as_array()
            .context("Verifier omitted decisions")?;
        for item in rows {
            ensure!(
                matches!(text(item, "verdict")?, "fix" | "reject" | "followup"),
                "Invalid triage decision"
            );
            text(item, "reason")?;
        }
        Ok(v)
    });
    let decision = accepted(run, &stage, result);
    let mut fixes = vec![];
    for finding in array(&findings) {
        let mut item = finding.clone();
        let matching = array(&decision["decisions"])
            .iter()
            .filter(|v| v["id"] == finding["id"])
            .collect::<Vec<_>>();
        if matching.len() != 1 {
            run.status(&stage, "failed");
            item["reason"] = json!("Missing or duplicated triage decision");
            push(&mut run["openFindings"], item);
            continue;
        }
        let d = matching[0];
        item["reason"] = d["reason"].clone();
        match d["verdict"].as_str() {
            Some("fix") => fixes.push(item),
            Some("reject") => push(&mut run["rejected"], item),
            _ => push(&mut run["followups"], item),
        }
    }
    for d in array(&decision["userDecisions"]) {
        push(&mut run["decisionLog"], d.clone())
    }
    if let Some(reason) = decision["replan"].as_str().filter(|s| !s.trim().is_empty()) {
        run["escalate"] = json!("RE_PLAN");
        run["reason"] = json!(reason);
    }
    let rounds = run["fixRounds"].as_u64().unwrap_or_default();
    let repair = if !fixes.is_empty()
        && !array(&decision["fixSlices"]).is_empty()
        && run["escalate"].is_null()
        && rounds < run["maxFixRounds"].as_u64().unwrap_or_default()
    {
        let prefix = format!(
            "{}-{phase}-",
            run["reviewCycle"].as_u64().unwrap_or_default()
        );
        let items = build::slices(run, &decision, "fixSlices", &prefix)?;
        increment(&mut run["fixRounds"]);
        increment(&mut run["runStats"]["fixRounds"]);
        if phase == "final" {
            run["postReviewFixes"] = json!(items.iter().map(|s| &s["title"]).collect::<Vec<_>>());
        }
        items
    } else {
        for item in fixes {
            push(&mut run["openFindings"], item)
        }
        vec![]
    };
    run[phase]["triage"] = decision;
    run[phase]["repairs"] = json!(repair);
    run.save()
}

pub(super) fn assess(run: &mut Run, final_round: bool) -> Result<()> {
    git::clean(run)?;
    let phase = if final_round { "final" } else { "review" };
    if run[phase].is_null() {
        inspect(run, phase, final_round)?;
    }
    if run[phase]["repairs"].is_null() {
        triage(run, phase)?;
    }
    let repairs = array(&run[phase]["repairs"]).to_vec();
    if !repairs.is_empty() {
        build::batch(run, &repairs)?;
    }
    run.stage(if final_round || !run["escalate"].is_null() {
        "report"
    } else {
        "final-review"
    })
}

fn values(map: &V) -> Vec<&V> {
    map.as_object()
        .into_iter()
        .flat_map(|v| v.values())
        .collect()
}

fn outcome(run: &mut Run) -> Result<()> {
    let wt = run.tree();
    if run["head"] != run["review"]["head"] {
        let prompt = coverage_prompt(run, &diff(run)?);
        let result =
            build::ask(run, "reviewer", &prompt, wt, false).and_then(|v| validate_coverage(run, v));
        run["coverage"] = accepted(run, "coverage-final", result);
    } else {
        run.status("coverage-final", "skipped")
    }
    let audit = git::audit(run)?;
    run.status("audit", if audit["ok"] == true { "ok" } else { "failed" });
    run["audit"] = audit.clone();
    run["reviewedBase"] = run["baseSha"].clone();
    run["reviewedHead"] = run["head"].clone();
    let coverage = &run["coverage"];
    let gaps = missing(run, coverage);
    let uncovered = gaps
        .iter()
        .filter(|g| g["blocksMerge"] != false)
        .collect::<Vec<_>>();
    let deferred = array(&coverage["coverage"])
        .iter()
        .filter(|g| g["status"] == "deferred")
        .collect::<Vec<_>>();
    let mut followups = array(&run["followups"]).to_vec();
    followups.extend(gaps.iter().filter(|g| g["blocksMerge"] == false).cloned());
    for item in array(&run["journal"]) {
        followups.extend_from_slice(array(&item["handoff"]["followups"]));
    }
    run["outcome"] = json!({"stuck":values(&run["stuck"]),"notAttempted":values(&run["notAttempted"]),
        "uncoveredAcceptance":uncovered,"deferredProof":deferred,"decisions":array(&run["decisionLog"]),
        "unverifiedCommits":audit["unverified"],"unknownCommits":audit["unknown"],
        "openFindings":array(&run["openFindings"]),"postReviewFixes":array(&run["postReviewFixes"]),
        "followups":followups,"escalate":run["escalate"],"reason":run["reason"]});
    run.save()
}
pub(super) fn report(run: &mut Run) -> Result<()> {
    if run["outcome"].is_null() {
        run["slice"] = V::Null;
        gate::final_checks(run)?;
        outcome(run)?;
    }
    let wt = run.tree();
    let prompt = format!(
        r#"Write a short Markdown feature review summary as {{"reportContent":"..."}}. Lead with unmet acceptance, open decisions and deferred checks. Identify stuck or unverified work, describe what changed, include test evidence and distinguish post-review repairs. Do not claim CI or live verification without evidence.
Outcome: {}
Stage status: {}
Diff:
{}"#,
        run["outcome"],
        run["stageStatus"],
        diff(run)?
    );
    let response = build::ask(run, "explainer", &prompt, wt, false)
        .and_then(|v| Ok(text(&v, "reportContent")?.to_owned()));
    let summary = match response {
        Ok(content) => {
            run.status("report", "ok");
            content
        }
        Err(error) => {
            run.active()?;
            run.status("report", "failed");
            run["reviewErrors"]["report"] = json!(format!("{error:#}"));
            "The report generator did not finish. Review the recorded evidence below.".into()
        }
    };
    let outcome = serde_json::to_string_pretty(&run["outcome"])?;
    run["report"] = json!(format!(
        "{summary}\n{}\n## Recorded outcome\n\n```json\n{outcome}\n```\n",
        verification_summary(run)
    ));
    run["notes"] = json!(format!(
        "# Feature journal\n\n```json\n{}\n```\n",
        serde_json::to_string_pretty(&json!({
            "reviewer":run["execution"]["roles"]["auditor"],"stageStatus":run["stageStatus"],"journal":run["journal"],
            "rejected":run["rejected"],"reviewErrors":run["reviewErrors"],"testEdits":run["testEdits"],"red":run["red"],"runStats":run["runStats"]
        }))?
    ));
    run.stage("register")
}

// A failure may precede setup or leave a pending commit. Use only saved
// evidence, never Git, a provider, or the successful registration path.
pub(in crate::workflows) fn partial_report(run: &V) -> String {
    use std::fmt::Write;
    let mut report = format!(
        "# Partial feature report - {}\n\n{}\n\nStopped during {}. This report does not certify the final tree.\n\n{}\n",
        run["state"].as_str().unwrap_or_default(),
        run["goal"].as_str().unwrap_or_default(),
        run["stage"].as_str().unwrap_or_default(),
        run["error"].as_str().unwrap_or_default()
    );
    report.push_str("\n## Unfinished\n\n");
    if run["baseline"] != true {
        report.push_str("- Baseline has not passed.\n");
    }
    if run["pendingCommit"].is_object() {
        report.push_str("- Pending commit needs reconciliation before continuing.\n");
    }
    for spec in array(&run["plannedSlices"])
        .iter()
        .chain(array(&run["review"]["repairs"]))
        .chain(array(&run["final"]["repairs"]))
    {
        let id = spec["id"].as_str().unwrap_or_default();
        if run["completed"][id].is_null() {
            let _ = writeln!(
                report,
                "- {id} - {}",
                spec["title"].as_str().unwrap_or_default()
            );
        }
    }
    if run["stage"] == "register" {
        report
            .push_str("- Review handoff is incomplete. Check registration and delivery history.\n");
    } else {
        report.push_str("- Final verification and review handoff are incomplete.\n");
    }
    report.push_str("\n## Recorded commits\n\n");
    if array(&run["commits"]).is_empty() {
        report.push_str("No confirmed commits.\n");
    }
    for commit in array(&run["commits"]) {
        let _ = writeln!(
            report,
            "- {} - {} - {}",
            if commit["verified"] == true {
                "Verified"
            } else {
                "Unverified"
            },
            commit["sha"].as_str().unwrap_or_default(),
            commit["title"].as_str().unwrap_or_default()
        );
    }
    report.push_str(&verification_summary(run));
    report
}

pub(super) fn save_partial(run: &mut Run) {
    let report = partial_report(run);
    let file = run
        .dir()
        .join("out")
        .join(format!("partial-{}.md", run["revision"]));
    // A disk error must not hide the original error or prevent saving the run.
    run["partialReportPath"] = if save_file(&file, &report).is_ok() {
        json!(file)
    } else {
        V::Null
    };
    run["partialReport"] = json!(report);
}

fn verification_summary(run: &V) -> String {
    let ledger = array(&run["ledger"]);
    let reused = ledger
        .iter()
        .filter(|v| v["reusedFrom"].is_number())
        .count();
    let retries = ledger.iter().filter(|v| v["retryOf"].is_number()).count();
    format!(
        "\n## Verification history\n\n{} commands executed, {reused} results reused, {retries} retries for possible timing or resource issues. See individual checks for evidence.\n",
        ledger.len() - reused
    )
}
