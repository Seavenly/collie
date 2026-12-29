//! Waiting runs keep their decision available while the plan or story briefs scroll.
use super::run::action;
use super::*;

enum Decision {
    Plan,
    Interview,
    Wave,
}

fn decision(p: &Panel) -> Option<Decision> {
    let v = &p.data;
    if v["state"] != "waiting" || p.approval() {
        return None;
    }
    let expired = v["ownerExpired"] == true;
    match (value(&v["flock"]), value(&v["stage"])) {
        ("epic", "wave") if !expired => Some(Decision::Wave),
        ("feature", stage) if !expired || p.delivery["reauthorize"] == true => match stage {
            "plan" => Some(Decision::Plan),
            "interview" => Some(Decision::Interview),
            _ => None,
        },
        _ => None,
    }
}

pub(in crate::workflows_ui) fn decision_title(p: &Panel, narrow: bool) -> Option<&'static str> {
    Some(match decision(p)? {
        Decision::Plan => "Build plan",
        Decision::Interview => "Interview",
        Decision::Wave if narrow => "Wave",
        Decision::Wave => "Wave approval",
    })
}

fn stories(p: &Panel) -> impl Iterator<Item = &str> {
    p.data["wave"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
}

fn goal_error(p: &Panel, key: &str) -> Option<&'static str> {
    let goal = &p.wave_goals.get(key)?.text;
    if goal == value(&p.data["stories"][key]["brief"]["goal"]) {
        None
    } else if goal.trim().is_empty() {
        Some("Enter a goal or deselect this story.")
    } else if goal.len() > 8192 {
        Some("Shorten the goal to 8,192 bytes or fewer.")
    } else {
        None
    }
}

fn story(p: &Panel, key: &str, h: f32) -> El {
    let active = p.delivery["skip"][key] != true;
    let item = &p.data["stories"][key];
    let id = key.to_owned();
    let mut body = col()
        .key(format!("wave-story-{key}"))
        .w_full()
        .gap(8.)
        .child(
            buttons().child(
                controls::setting_switch(&format!("flock-wave-{key}"), key, active, move |s, _| {
                    current(s).delivery["skip"][&id] = json!(active);
                })
                .h(h),
            ),
        )
        .child(label(value(&item["summary"])).wrap());
    if active && let Some(edit) = p.wave_goals.get(key) {
        let id = key.to_owned();
        body = body
            .child(heading("Goal for this build"))
            .child(
                auto_grow(
                    text_input(edit, crate::ui::mono())
                        .key(format!("flock-goal-{key}"))
                        .label(format!("Goal for {key}"))
                        .min_h(h)
                        .w_full()
                        .padding(8.)
                        .fill(color(theme::FIELD))
                        .color(color(theme::TEXT))
                        .on_edit(move |s: &mut State| current(s).wave_goals.get_mut(&id).unwrap()),
                    2,
                    8,
                )
                .key(format!("flock-edit-{key}")),
            )
            .children(goal_error(p, key).map(|hint| label(hint).wrap()));
        summary::brief_details(body, &item["brief"])
    } else {
        summary::brief(body, &item["brief"])
    }
}

fn response_too_long(p: &Panel) -> bool {
    !p.answer.text.trim().is_empty() && p.answer.text.len() > 16384
}

pub(super) fn body(mut body: El, p: &Panel, h: f32) -> El {
    match decision(p) {
        None => body,
        Some(Decision::Wave) => {
            body = body.child(heading("Choose stories to launch"));
            for (i, key) in stories(p).enumerate() {
                if i > 0 {
                    body = body.child(divider());
                }
                body = body.child(story(p, key, h));
            }
            body
        }
        Some(_) => summary::plan(body, &p.data)
            .child(label("Either choice adds your response to the brief.").wrap())
            .child(field!(p, h, "Response", answer, true))
            .children(
                response_too_long(p)
                    .then(|| label("Shorten the response to 16,384 bytes or fewer.").wrap()),
            ),
    }
}

fn wave_actions(p: &Panel, h: f32, compact: bool, pending: bool) -> El {
    let v = &p.data;
    let selected: Vec<_> = stories(p)
        .filter(|key| p.delivery["skip"][*key] != true)
        .collect();
    let count = selected.len();
    let total = stories(p).count();
    let edits = selected
        .iter()
        .filter_map(|&key| {
            let edit = p.wave_goals.get(key)?;
            (edit.text != value(&v["stories"][key]["brief"]["goal"])).then_some((key, &edit.text))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let invalid = selected.iter().any(|key| goal_error(p, key).is_some());
    let q = json!({"edits":edits,"action":"epic_decide","id":v["id"],"revision":v["revision"],"decision":"approve","keys":selected});
    let mut section = col().key("flock-wave-actions").w_full().gap(6.);
    let title = if compact {
        format!("Launch {count}/{total}")
    } else {
        format!("Launch {count} of {total}")
    };
    if count < total {
        section = section.child(
            label("Unselected stories move to Needs human.")
                .key("flock-wave-consequence")
                .wrap(),
        );
    }
    section.child(
        row()
            .key("flock-wave-buttons")
            .w_full()
            .gap(6.)
            .child(
                action("wave-start", &title, h, q)
                    .label(format!("Launch {count} of {total} stories"))
                    .w(0.)
                    .grow(1.)
                    .disable_action_if(pending || invalid || count == 0),
            )
            .child(
                controls::secondary_button(
                    "flock-wave-reject",
                    if compact { "Reject" } else { "Reject wave" },
                    h >= 44.,
                    |s, tx| {
                        current(s).confirmation = Some(Confirmation::Reject);
                        tx.focus_when_shown("flock-wave-keep", tx.by_keys());
                    },
                )
                .label("Reject wave")
                .w(0.)
                .grow(1.)
                .h(h)
                .disable_action_if(pending),
            ),
    )
}

pub(super) fn finish_blocker(v: &V) -> Option<&'static str> {
    if v["ownerExpired"] == true {
        return Some("Resume as owner before closing this epic.");
    }
    if !matches!(value(&v["state"]), "waiting" | "interrupted" | "failed")
        || v["stories"]
            .as_object()
            .is_some_and(|stories| stories.values().any(|s| s["state"] == "running"))
    {
        Some("Wait for active stories before closing this epic.")
    } else if v["delivery"].is_object() {
        Some("Resolve the pending delivery before closing this epic.")
    } else if v["outbox"].as_array().is_some_and(|rows| !rows.is_empty()) {
        Some("Resume to send queued Jira updates before closing this epic.")
    } else {
        None
    }
}

pub(super) enum Confirmation {
    Reject,
    Stop,
    Finish,
    Done(String),
}

pub(super) fn can_complete(v: &V, story: &V) -> bool {
    v["flock"] == "epic"
        && matches!(value(&v["state"]), "waiting" | "interrupted" | "failed")
        && v["ownerExpired"] != true
        && v["delivery"].is_null()
        && story["state"] != "done"
        && (story["label"] == "human-only"
            || story["label"] == "human-gate"
                && (story["landed"] == true || story["jiraDone"] == true))
}

pub(super) fn completion_body(p: &Panel) -> Option<El> {
    let v = &p.data;
    let mut body = col().w_full().gap(10.);
    match p.confirmation.as_ref()? {
        Confirmation::Finish => {
            body = body
                .child(heading(format!("Close {}",value(&v["epic"]))))
                .child(label("Unfinished stories will be listed as follow-ups. Branches and worktrees stay in place.").wrap())
                .child(label("The owner handles the final integration pull request.").wrap());
            for (key, story) in v["stories"].as_object().into_iter().flatten() {
                if story["state"] != "done" {
                    body = body
                        .child(divider())
                        .child(heading(key))
                        .child(label(value(&story["summary"])).wrap_anywhere());
                }
            }
        }
        Confirmation::Done(key) => {
            let story = &v["stories"][key];
            body = body
                .child(heading(key))
                .child(label(value(&story["summary"])).wrap_anywhere())
                .child(divider());
            if story["label"] == "human-gate" && story["landed"] != true {
                body = body.child(heading(
                    "Confirm the change has landed and the human work is complete.",
                ));
            } else {
                body = body.child(heading("Confirm the human work is complete."));
            }
            if v["jira_updates"] == true {
                body = body.child(label("Queues a move to Done in Jira.").wrap());
            }
            body = body.child(
                label(if v["unattended"] == true {
                    "Eligible stories can start automatically."
                } else {
                    "Collie will check which stories are ready next."
                })
                .wrap(),
            );
        }
        _ => return None,
    }
    Some(body)
}

pub(in crate::workflows_ui) fn cancel_confirmation(s: &mut State, tx: &mut Tx) -> bool {
    let Some(d) = s.workflows.as_mut() else {
        return false;
    };
    if d.pending.is_some() && !d.reading && d.native.confirmation.is_some() {
        return true;
    }
    let Some(mode) = d.native.confirmation.take() else {
        return false;
    };
    let origin = match mode {
        Confirmation::Reject => "flock-wave-reject".into(),
        Confirmation::Stop => "flock-stop".into(),
        Confirmation::Finish => "flock-finish".into(),
        Confirmation::Done(key) => format!("flock-done-{key}"),
    };
    d.approval_ready_at = None;
    tx.scroll_into_view_in("flow-scroll", origin.clone());
    tx.focus_when_shown(origin, tx.by_keys());
    true
}

fn confirmation(d: &Dialog, mode: &Confirmation, h: f32, pending: bool, compact: bool) -> El {
    let v = &d.native.data;
    let (hint, title, key, cancel, q) = match mode {
        Confirmation::Done(story) => (
            "",
            "Mark done",
            "flock-done-confirm",
            "flock-done-keep",
            json!({"action":"epic_done","id":v["id"],"revision":v["revision"],"story":story}),
        ),
        Confirmation::Finish => (
            "",
            "Finish epic",
            "flock-finish-confirm",
            "flock-finish-keep",
            json!({"action":"epic_finish","id":v["id"],"revision":v["revision"]}),
        ),
        Confirmation::Reject => (
            "Rejecting this wave moves every story to Needs human.",
            "Reject wave",
            "flock-wave-confirm",
            "flock-wave-keep",
            json!({"action":"epic_decide","id":v["id"],"revision":v["revision"],"decision":"reject"}),
        ),
        Confirmation::Stop => (
            if v["flock"] == "epic" {
                "Stopping the epic also stops its active builds."
            } else if !v["question"].is_null() {
                "Stopping this feature cancels the pending decision. A new approval will be needed."
            } else {
                "Stop the current feature run?"
            },
            "Stop run",
            "flock-stop-confirm",
            "flock-stop-keep",
            json!({"action": format!("{}_cancel",value(&v["flock"])),"id":v["id"],"revision":v["revision"]}),
        ),
    };
    let caption = if compact && matches!(mode, Confirmation::Reject) {
        "Reject"
    } else {
        title
    };
    // Keep Cancel in the same column as Reject so a second tap cannot confirm.
    col()
        .key(format!("{key}-panel"))
        .w_full()
        .gap(6.)
        .children((!hint.is_empty()).then(|| label(hint).wrap()))
        .child(
            row()
                .w_full()
                .gap(6.)
                .child(
                    crate::ui::danger_button(key, caption, move |s, tx| send(s, tx, q.clone()))
                        .label(title)
                        .h(h)
                        .w(0.)
                        .grow(1.)
                        .disable_action_if(pending || d.approval_ready_at.is_some()),
                )
                .child(
                    controls::secondary_button(cancel, "Cancel", h >= 44., move |s, tx| {
                        cancel_confirmation(s, tx);
                    })
                    .h(h)
                    .w(0.)
                    .grow(1.)
                    .disable_action_if(pending),
                ),
        )
}

pub(super) fn footer(d: &Dialog, h: f32, compact: bool, short: bool) -> Option<El> {
    let p = &d.native;
    let v = &p.data;
    let pending = d.pending.is_some();
    let actions = if let Some(mode) = &p.confirmation {
        confirmation(d, mode, h, pending, compact)
    } else {
        match decision(p)? {
            Decision::Wave => wave_actions(p, h, compact, pending),
            kind => {
                let (approve, revise) = match kind {
                    Decision::Plan => ("Approve and build", "Request changes"),
                    _ => ("Continue to setup", "Revise brief"),
                };
                let mut row = buttons().key("flock-feature-actions");
                for (choice, title, small) in [
                    (
                        "approve",
                        approve,
                        if matches!(kind, Decision::Plan) {
                            "Approve build"
                        } else {
                            "Continue"
                        },
                    ),
                    ("revise", revise, "Revise"),
                ] {
                    let q = json!({"action":"feature_decide","id":v["id"],"revision":v["revision"],"decision":choice,"text":p.answer.text});
                    let disabled = pending
                        || response_too_long(p)
                        || choice == "revise" && p.answer.text.trim().is_empty();
                    row = row.child(
                        action(choice, if compact { small } else { title }, h, q)
                            .label(title)
                            .disable_action_if(disabled),
                    );
                }
                row
            }
        }
    };
    Some(
        col().w_full().key("flock-decision").child(divider()).child(
            actions
                .px(if compact { 8. } else { 16. })
                .py(controls::action_inset(short)),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epic_confirmation_belongs_to_the_same_revision_and_owner() {
        let mut p = Panel::new();
        let run = json!({"operation":"epic_inspect","flock":"epic","state":"waiting","id":"epic-1","revision":3});
        p.receive(run.clone());
        p.confirmation = Some(Confirmation::Finish);
        p.receive(json!({"unchanged":true}));
        p.receive(run.clone());
        assert!(p.confirmation.is_some());
        let mut expired = run.clone();
        expired["ownerExpired"] = json!(true);
        p.receive(expired);
        assert!(p.confirmation.is_none());
        p.receive(run.clone());
        p.confirmation = Some(Confirmation::Done("ABC-2".into()));
        let mut newer = run;
        newer["revision"] = json!(4);
        p.receive(newer);
        assert!(p.confirmation.is_none());
    }

    #[test]
    fn human_gate_needs_landing_and_an_available_owner() {
        let mut run = json!({"flock":"epic","state":"waiting"});
        let mut story = json!({"state":"ready","label":"human-gate"});
        assert!(!can_complete(&run, &story));
        story["jiraDone"] = json!(true);
        assert!(can_complete(&run, &story));
        run["delivery"] = json!({"kind":"integrate"});
        assert!(!can_complete(&run, &story));
        run["delivery"] = V::Null;
        run["ownerExpired"] = json!(true);
        assert!(!can_complete(&run, &story));
        assert!(finish_blocker(&run).is_some());
    }
}
