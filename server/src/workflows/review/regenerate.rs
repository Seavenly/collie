//! Report-only work uses the ordinary approval, worker budget and cancellation
//! path. Source evidence and findings never come from the client.
use super::*;

pub(in crate::workflows) fn request(c: &Connection, q: &V) -> Result<V> {
    ensure!(
        matches!(q["action"].as_str(), Some("preview" | "start")) && q["proposal"].is_null(),
        "Preview report regeneration in Trails"
    );
    let source = report::run(c, q["regenerate"].as_str().context("Choose a review")?)?;
    let mut options = source["input"]["review"].clone();
    options["no_ledger"] = json!(!source["report"]["ledger"]["entries"].is_array());
    options["page"] = json!("v2");
    options["urgency"] = json!("standard");
    options["prepare_draft"] = json!(false);
    let profile = q["profile"]
        .as_str()
        .unwrap_or_else(|| source["profile"].as_str().unwrap_or_default());
    Ok(
        json!({"regenerate":source["id"],"source_revision":source["revision"],
        "target":source["target"],"program":source["program"],"profile":profile,
        "focus":source["focus"],"delta":source["delta"],"input":{"review":options}}),
    )
}

pub(in crate::workflows) fn source(c: &Connection, job: &V) -> Result<V> {
    let v = report::run(
        c,
        job["regenerate"]
            .as_str()
            .context("Missing original review")?,
    )?;
    ensure!(
        v["revision"] == job["source_revision"],
        "Review changed. Preview regeneration again."
    );
    Ok(v)
}

pub(in crate::workflows) fn context(c: &Connection, job: &V) -> Result<V> {
    let v = source(c, job)?;
    let report = &v["report"];
    let audit = report.get("audited").unwrap_or(report);
    Ok(
        json!({"ledger":report["ledger"],"audited":{"findings":audit["findings"],"contested":audit["contested"],
        "missed":audit["missed"],"summary":audit["summary"],"posture":audit["posture"],
        "audit_status":audit["audit_status"]}}),
    )
}

// Render outside the writer lock. Both revisions are checked again when
// committing, so a cancellation or intervening edit always wins.
pub(in crate::workflows) fn finish(root: &Path, job: &V, mut output: V) -> Result<()> {
    let mut c = db(root)?;
    let mut original = source(&c, job)?;
    let plan = &job["input"]["review_plan"];
    ensure!(
        output["overview"]["page"].is_object(),
        "No usable overview returned"
    );
    ensure!(
        plan["check"] != true || output["page_check"].is_object(),
        "Overview check failed"
    );
    for field in ["overview", "ledger", "page_check", "corrected"] {
        original["report"][field] = output[field].take();
    }
    original["report_plan"] = plan.clone();
    original["regenerated_by"] = job["id"].clone();
    let revision = original["revision"]
        .as_u64()
        .context("Missing review revision")?;
    original["revision"] = json!(revision + 1);
    let view = report::rendered(&original)?;
    ensure!(view["html"].is_string(), "{}", view["warning"]);
    original["revision"] = json!(revision);
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut current = read(&tx, job["id"].as_str().context("Missing job")?)?;
    ensure!(current["state"] == "running", "Regeneration stopped");
    source(&tx, job)?;
    ensure!(
        current["steps"]
            .as_array()
            .is_some_and(|s| s.iter().all(|step| step["state"] == "complete")),
        "Report step failed. The previous report is unchanged."
    );
    current["state"] = json!("complete");
    current["finished"] = json!(now());
    current["summary"] = json!("Regenerated from saved evidence. Findings and verdict unchanged.");
    current["report"] = json!({"summary":current["summary"],"original":original["id"]});
    write(&tx, &mut original)?;
    write(&tx, &mut current)?;
    tx.commit()?;
    // The linked job keeps a copy. Do not replace a conversation's current
    // report when regenerating an older review.
    original["owner"] = V::Null;
    let mut errors = Vec::new();
    for run in [&original, &current] {
        if let Err(e) = render::save(root, run, &view) {
            errors.push(format!("{}: {e:#}", run["id"]));
        }
    }
    if !errors.is_empty() {
        // The DB revision has committed. Surface export failures without
        // treating this as a worker failure or attempting to undo newer edits.
        let warning = format!(
            "Report saved, but local export failed for {}",
            errors.join(", ")
        );
        current["error"] = json!(warning);
        if let Err(e) = write(&c, &mut current) {
            eprintln!("{warning}. Recording the warning failed: {e:#}");
        }
    }
    Ok(())
}
