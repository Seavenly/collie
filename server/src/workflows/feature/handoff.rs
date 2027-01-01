//! Local reviews use the same identity that Review approves. Re-reading the
//! registry on every retry avoids clearing a user's approval after a crash.
use super::*;

fn existing(run: &Run) -> Result<Option<V>> {
    let raw = process::tool("tuicr-reviews", &["list", "--json"], &run.tree())?;
    let rows: Vec<V> = serde_json::from_str(&raw)?;
    let mut entries = rows.into_iter().filter(|v| {
        v["worktree"] == run["worktree"]
            && v["base"] == run["baseSha"]
            && v["branch"] == run["branch"]
    });
    let first = entries.next();
    ensure!(
        entries.next().is_none(),
        "Multiple local reviews match this worktree"
    );
    if let Some(row) = &first {
        ensure!(
            row["kind"] == "legacy" && row["slug"] == run["reviewSlug"],
            "Another review owns the worktree"
        );
    }
    Ok(first)
}
fn register_local(run: &Run, summary: &str) -> Result<V> {
    if let Some(row) = existing(run)?.filter(|row| row["summary"] == summary) {
        return Ok(row);
    }
    run.active()?;
    process::tool(
        "tuicr-reviews",
        &[
            "add",
            "--repo",
            text(run, "repo")?,
            "--worktree",
            text(run, "worktree")?,
            "--branch",
            text(run, "branch")?,
            "--base",
            text(run, "baseSha")?,
            "--slug",
            text(run, "reviewSlug")?,
            "--summary",
            summary,
        ],
        &run.tree(),
    )?;
    existing(run)?.context("Local review registry did not retain the feature")
}
fn publish_story(run: &Run, summary: &str) -> Result<()> {
    let story = text(run, "story")?;
    let origin = text(run, "jiraOrigin")?;
    let body = format!(
        "{summary}\nBranch {}\nUncovered acceptance: {}. Stuck slices: {}. Open findings: {}.",
        text(run, "branch")?,
        array(&run["outcome"]["uncoveredAcceptance"]).len(),
        array(&run["outcome"]["stuck"]).len(),
        array(&run["outcome"]["openFindings"]).len()
    );
    let keys = regex::Regex::new(r"\b[A-Z][A-Z0-9_]*-\d+\b|#[a-zA-Z]+")?;
    let body = keys.replace_all(
        &body,
        |m: &regex::Captures<'_>| if &m[0] == story { story } else { "…" },
    );
    run.active()?;
    epic::update_story(
        &run.root,
        story,
        origin,
        &body,
        &format!("{}:{}", run.id(), text(run, "reviewedHead")?),
    )
}

pub(super) fn register(run: &mut Run) -> Result<()> {
    run["failureKind"] = json!("handoff");
    run.checkpoint("Prepare local review")?;
    let dir = run.dir().join("out");
    save_file(&dir.join("report.md"), text(run, "report")?)?;
    save_file(&dir.join("notes.md"), text(run, "notes")?)?;
    run["reportPath"] = json!(dir.join("report.md"));
    run["notesPath"] = json!(dir.join("notes.md"));
    let audit = git::audit(run)?;
    ensure!(
        audit == run["audit"] && audit["head"] == run["reviewedHead"],
        "Feature changed since review"
    );
    let failed = run["stageStatus"]
        .as_object()
        .context("Missing stage status")?
        .iter()
        .filter(|(_, v)| !matches!(v["status"].as_str(), Some("ok" | "skipped")))
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    let unresolved = [
        "uncoveredAcceptance",
        "openFindings",
        "stuck",
        "notAttempted",
        "unverifiedCommits",
        "unknownCommits",
    ]
    .iter()
    .any(|key| !array(&run["outcome"][*key]).is_empty())
        || run["escalate"].is_string()
        // A successful gate and renewed coverage cannot substitute for
        // independent review of a repair made after the final audit.
        || run["final"]["head"] != run["reviewedHead"];
    let clean = failed.is_empty() && !unresolved && audit["clean"] == true;
    if !writable::includes(run, "propose")
        || writable::step(run, "propose")["when"] == "clean" && !clean
    {
        run["summary"] = json!("Report saved without registering a local review.");
        run["registered"] = false.into();
        run["agentApproved"] = false.into();
        run.status("register", "skipped");
        run["state"] = json!("complete");
        run["finished"] = json!(now());
        return run.stage("done");
    }
    let prefix = if !failed.is_empty() {
        format!("UNREVIEWED: {} - ", failed.join(", "))
    } else if unresolved {
        "NEEDS HUMAN: ".to_owned()
    } else {
        String::new()
    };
    let stack = if run["stackedOn"].as_object().is_some_and(|v| !v.is_empty()) {
        "Stacked - "
    } else {
        ""
    };
    let subject = text(run, "goal")?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let short = text(run, "reviewedHead")?
        .chars()
        .take(10)
        .collect::<String>();
    let summary = format!(
        "{prefix}{stack}{short} {}",
        subject.chars().take(130).collect::<String>()
    );
    run["summary"] = json!(summary);
    run.checkpoint("Register local review")?;
    let row = register_local(run, &summary)?;
    ensure!(
        row["health"] == "current",
        "Local review worktree is unavailable"
    );
    run["localReviewId"] = json!(
        crate::review::registry::local_slug(&row)
            .context("The local review is no longer available")?
    );
    run["registered"] = json!(true);
    run.status("register", "ok");
    run.save()?;
    if run["jira"] == true && run["posted"] != true {
        run.checkpoint("Update Jira story")?;
        publish_story(run, &summary)?;
        run["posted"] = json!(true);
    }
    run["failureKind"] = if run["reviewUncertain"] == true {
        json!("uncertain-assessment")
    } else if run["reviewErrors"].is_object() {
        json!("review")
    } else {
        V::Null
    };
    run["agentApproved"] = json!(clean);
    run["state"] = json!("complete");
    run["finished"] = json!(now());
    run.stage("done")
}
