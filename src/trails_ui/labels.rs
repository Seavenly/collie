//! Only translate known host vocabulary. Custom programs, identifiers and
//! author-provided step titles should be recognizable in the execution log.
use super::{Node, color, ink, label, theme};
use rune::{El, Span};

pub(super) fn name(value: &str) -> &str {
    match value {
        "checkpoint" => "Checkpoint",
        "feature" => "Feature",
        "review" => "Review",
        "epic" => "Epic",
        "script" => "Script",
        "step" => "Step",
        "decision" => "Decision",
        "check" => "Check",
        "story" => "Story",
        "call" => "Call",
        "stage" => "Stage",
        "waiting" => "Waiting",
        "queued" => "Queued",
        "running" => "Running",
        "active" => "Active",
        "complete" | "completed" => "Complete",
        "done" => "Done",
        "finished" => "Finished",
        "approved" => "Approved",
        "proposed" => "Proposed",
        "admitted" => "Admitted",
        "error" => "Error",
        "incomplete" => "Incomplete",
        "failed" => "Failed",
        "passed" => "Passed",
        "interrupted" => "Interrupted",
        "held" => "Held",
        "ready" => "Ready",
        "blocked" => "Blocked",
        "skipped" => "Skipped",
        "cancelled" => "Cancelled",
        "cancelling" => "Cancelling",
        "pending" => "Pending",
        "needs-human" => "Needs human",
        "dry-run" => "Dry run",
        "setup" => "Setup",
        "final-review" => "Final review",
        "register" => "Register review",
        "report" => "Prepare report",
        "interview" => "Interview",
        "plan" => "Plan",
        "build" => "Build",
        "building" => "Building",
        "built" => "Built",
        "verify" => "Verify",
        "verification" => "Verification",
        "prepare" => "Prepare",
        "research" => "Research",
        "wave" => "Wave",
        "dispatch" => "Dispatch",
        "delivery" => "Delivery",
        "planner" => "Planner",
        "builder" => "Builder",
        "reviewer" => "Reviewer",
        "auditor" => "Auditor",
        "critic" => "Critic",
        "verifier" => "Verifier",
        "researcher" => "Researcher",
        "explainer" => "Explainer",
        "verdict" => "Verdict",
        "placement" => "Placement",
        "overview" => "Overview",
        "correction" => "Correction",
        "recheck" => "Recheck",
        "ok" => "OK",
        "success" => "Success",
        other => other,
    }
}

#[derive(PartialEq, Eq, Debug)]
pub(super) enum Phase {
    Proposed,
    Active,
    Waiting,
    Finished,
    Unknown,
}

pub(super) fn phase(state: &str) -> Phase {
    match state {
        "planned" | "proposed" | "ready" => Phase::Proposed,
        "approved" | "admitted" | "queued" | "running" | "active" | "cancelling" => Phase::Active,
        "waiting" | "held" | "pending" | "blocked" | "needs-human" => Phase::Waiting,
        "built" | "done" | "landed" | "reviewed" | "complete" | "completed" | "finished"
        | "passed" | "ok" | "success" | "failed" | "skipped" | "incomplete" | "cancelled"
        | "interrupted" | "error" => Phase::Finished,
        _ => Phase::Unknown,
    }
}

// A child can settle while its controller is parked on a different approval.
pub(super) fn activity(n: &Node) -> (&str, String) {
    if n.state == "running" && !n.child_state.is_empty() {
        let state = &n.child_state;
        let detail = if phase(state) == Phase::Finished {
            pair(name(state), "Awaiting Epic reconciliation")
        } else {
            status(state, &n.child_stage)
        };
        (state, pair(&detail, &n.outcome))
    } else {
        (&n.state, pair(name(&n.state), &n.outcome))
    }
}

pub(super) fn pair(first: &str, second: &str) -> String {
    match (first, second) {
        ("", value) | (value, "") => value.into(),
        (a, b) if a == b => a.into(),
        _ => format!("{first} · {second}"),
    }
}

pub(crate) fn status(state: &str, stage: &str) -> String {
    let state = name(state);
    let stage = name(stage);
    if matches!(
        (state, stage),
        ("Complete", "Done" | "Finished") | ("Done", "Complete")
    ) {
        return state.into();
    }
    pair(state, stage)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Emphasis {
    Normal,
    Selected,
    Routine,
}

/// Keep the state and its metadata on one truncation line. Only the state
/// conveys urgency. Repeated successful steps can use quiet secondary text.
pub(super) fn status_label(state: &str, detail: &str, emphasis: Emphasis) -> El {
    let tone = ink(state);
    let secondary = theme::secondary_text(emphasis == Emphasis::Selected);
    let description = label(detail)
        .color(color(secondary))
        .help_when_truncated(detail);
    if state.is_empty()
        || tone == theme::MUTED
        || emphasis == Emphasis::Routine && tone == theme::GREEN
    {
        return description;
    }
    let word = name(state);
    let Some(start) = detail.find(word) else {
        return description;
    };
    description.spans(vec![
        Span::new(start, start + word.len()).color(color(tone)),
    ])
}

fn generated_title(n: &Node) -> Option<&str> {
    if n.kind != "step" {
        return None;
    }
    if n.key.starts_with("checkpoint-")
        && matches!(
            n.title.as_str(),
            "planner" | "builder" | "reviewer" | "auditor" | "verifier" | "researcher"
        )
    {
        return Some(name(&n.title));
    }
    Some(match (n.role.as_str(), n.title.as_str()) {
        ("reviewer", "security") => "Security",
        ("reviewer", "correctness") => "Correctness",
        ("reviewer", "design") => "Design",
        ("reviewer", "tests") => "Tests",
        ("reviewer", "observability") => "Observability",
        ("reviewer", "defence") => "Defence",
        ("explainer", "walkthrough") => "Walkthrough",
        ("explainer", "ledger") => "Ledger",
        ("reviewer", "placement")
        | ("explainer", "correction")
        | ("verifier", "overview" | "recheck")
        | ("auditor", "verdict") => name(&n.title),
        _ => return None,
    })
}

pub(super) fn step_title(n: &Node) -> String {
    if n.kind == "checkpoint"
        && let Some((event, stage)) = n.title.split_once(" · ")
    {
        return match event {
            "Entered stage" => name(stage).to_owned(),
            "complete" if stage == "done" => "Completed".into(),
            "Retry" => format!("Retry {stage} · Attempt {}", n.attempt.unwrap_or(1)),
            _ => pair(name(event), name(stage)),
        };
    }
    if n.kind == "decision" && n.stage == n.title {
        return match n.stage.as_str() {
            "wave" => "Review proposed wave".to_string(),
            "review" => "Review delivery and next steps".to_string(),
            _ => pair("Decision", name(&n.stage)),
        };
    }
    let mut title = if n.kind == "stage" && n.title == n.stage {
        name(&n.stage).to_owned()
    } else if let Some(generated) = generated_title(n) {
        generated.to_owned()
    } else if n.title == n.role && !n.role.is_empty() {
        if n.kind == "call" {
            format!("{} call", name(&n.role))
        } else {
            name(&n.role).to_owned()
        }
    } else if n.kind == "call"
        && !n.role.is_empty()
        && let Some((story, role)) = n.title.rsplit_once(" · ")
        && role == n.role
    {
        pair(story, name(role))
    } else {
        n.title.clone()
    };
    if let Some(number) = n.attempt.filter(|i| n.kind != "story" || *i > 1) {
        if n.kind == "story" {
            title.push_str(&format!(" · Attempt {number}"));
        } else {
            title.push_str(&format!(" · {number}"));
        }
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_preserves_custom_titles_and_distinct_states() {
        assert_eq!(status("complete", "done"), "Complete");
        assert_eq!(status("complete", "finished"), "Complete");
        assert_eq!(status("waiting", "plan"), "Waiting · Plan");
        assert_eq!(status("", "Gate-2"), "Gate-2");
        assert_eq!(status("needs-human", ""), "Needs human");
        assert_eq!(status("retry-later", "Gate-2"), "retry-later · Gate-2");
        let mut n = Node {
            kind: "step".into(),
            title: "plan".into(),
            stage: "plan".into(),
            ..Default::default()
        };
        assert_eq!(step_title(&n), "plan");
        n.kind = "stage".into();
        assert_eq!(step_title(&n), "Plan");
        for (raw, title) in [
            ("register", "Register review"),
            ("report", "Prepare report"),
            ("final-review", "Final review"),
        ] {
            n.title = raw.into();
            n.stage = raw.into();
            assert_eq!(step_title(&n), title);
            n.title = "Publish findings".into();
            assert_eq!(step_title(&n), "Publish findings");
        }
        n.kind = "step".into();
        n.title = "security".into();
        assert_eq!(step_title(&n), "security");
        n.role = "reviewer".into();
        assert_eq!(step_title(&n), "Security");
        n.title = "custom lens".into();
        assert_eq!(step_title(&n), "custom lens");
        n.title = "planner".into();
        n.key = "checkpoint-4".into();
        assert_eq!(step_title(&n), "Planner");
    }
}
