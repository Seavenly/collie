//! Only the host can record a replayable check. Never infer permission to
//! repeat a provider call, install, commit or delivery from a stage name.
use super::*;

pub(super) fn prepare(run: &mut Run) -> Result<()> {
    ensure!(
        !shutdown::draining() && !run.root.join("workflows.disabled").exists(),
        "Trails is disabled."
    );
    ensure!(run["parent"].is_null(), "Resume from the parent Epic.");
    ensure!(
        run["question"].is_null()
            && run["pendingCommit"].is_null()
            && run["transition"].is_null()
            && run["delivery"].is_null(),
        "An action needs reconciliation."
    );
    ensure!(
        !db(&run.root)?.query_row(
            "SELECT EXISTS(SELECT 1 FROM flock_cancelled WHERE id=?)",
            [run.id()],
            |r| r.get::<_, bool>(0)
        )?,
        "Cancellation pending."
    );
    run.check_profile()?;
    match (run["stage"].as_str(), run["checking"].as_str()) {
        (Some("build"), Some("slice" | "green")) => {
            let id = text(run, "slice")?.to_owned();
            let attempt = &run["attempts"][&id];
            let candidate = text(attempt, "candidate")?;
            ensure!(
                run["baseline"] == true
                    && run["gateTree"] == candidate
                    && attempt["parent"] == run["head"]
                    && attempt["handoff"].is_object()
                    && attempt["stage"].is_null()
                    && run["completed"][&id].is_null()
                    && run["stuck"][&id].is_null()
                    && array(&run["plannedSlices"]).iter().any(|s| s["id"] == id),
                "Saved candidate no longer matches the approved slice."
            );
            git::identity(run)?;
            git::check_config(run)?;
            git::verify_index(&run.tree(), text(run, "head")?, candidate, &run["gate"])?;
            run["recheck"] = json!(id);
        }
        (Some("setup"), Some("baseline")) if run["head"] == run["baseSha"] => git::clean(run)?,
        (Some("setup" | "interview"), None) if run["parked"] == true && !run.tree().exists() => {
            git::check_base(run)?
        }

        (Some("plan" | "build" | "review" | "final-review" | "report"), None)
            if run["parked"] == true && run["baseline"] == true =>
        {
            git::clean(run)?
        }
        _ => bail!("The last operation cannot be replayed automatically."),
    }
    run["parked"] = V::Null;
    run["state"] = json!("queued");
    run["error"] = V::Null;
    run["restartCount"] = json!(run["restartCount"].as_u64().unwrap_or(0) + 1);
    run.save()
}
