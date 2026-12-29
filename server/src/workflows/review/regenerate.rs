//! Report-only work uses the ordinary approval, worker budget and cancellation
//! path. Source evidence and findings never come from the client.
use super::*;

pub(in crate::workflows) fn request(c: &Connection, q: &V) -> Result<V> {
    ensure!(
        matches!(q["action"].as_str(), Some("preview" | "start")) && q["proposal"].is_null(),
        "Preview report regeneration in Trails"
    );
    let source = report::run(c, q["regenerate"].as_str().context("Choose a review")?)?;
    let active: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM trail_runs WHERE json_extract(body,'$.regenerate')=?
         AND state IN ('queued','running','cancelling'))",
        [source["id"].as_str()],
        |r| r.get(0),
    )?;
    ensure!(
        !active,
        "This report is already updating. Follow progress in Report history."
    );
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
    let source_id = original["id"].as_str().context("Missing review ID")?;
    let initial = if original["regenerated_by"].is_null() {
        // Retain the exact first export. Older jobs already have their own copies.
        if let Ok((file, _)) = trail_report(root, source_id) {
            use std::io::Read;
            let mut html = String::new();
            file.take(2_800_001).read_to_string(&mut html)?;
            ensure!(
                html.len() <= 2_800_000,
                "Previous report too large to archive"
            );
            Some(html)
        } else {
            None
        }
    } else {
        None
    };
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
    let steps = current["steps"]
        .as_array()
        .context("Missing report steps")?;
    // Only a rejected first walkthrough can be superseded. A failed check
    // or correction must still prevent publication.
    let required = match steps.as_slice() {
        [first, retry, ..] if first["pageRejected"] == true && retry["lens"] == "walkthrough" => {
            &steps[1..]
        }
        _ => steps.as_slice(),
    };
    ensure!(
        !required.is_empty() && required.iter().all(|step| step["state"] == "complete"),
        "Report step failed. The previous report is unchanged."
    );
    current["state"] = json!("complete");
    current["finished"] = json!(now());
    current["summary"] = json!("Regenerated from saved evidence. Findings and verdict unchanged.");
    current["report"] = json!({"summary":current["summary"],"original":original["id"]});
    if let Some(html) = initial {
        tx.execute(
            "INSERT INTO trail_report_versions VALUES(?,?,?,?)",
            params![
                uuid::Uuid::new_v4().to_string(),
                original["id"].as_str(),
                original["finished"]
                    .as_i64()
                    .or(original["created"].as_i64())
                    .unwrap_or_default(),
                html
            ],
        )?;
    }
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
