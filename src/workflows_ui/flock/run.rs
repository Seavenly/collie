use super::*;
pub(super) fn show(v: &V) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| serde_json::to_string_pretty(v).unwrap_or_default())
}
fn section(mut body: El, v: &V, key: &str, title: &str) -> El {
    let data = &v[key];
    if !data.is_null() && data != "" && data != &json!([]) && data != &json!({}) {
        body = body.child(heading(title)).child(code(&show(data)));
    }
    body
}
pub(super) fn action(key: &str, title: &str, h: f32, q: V) -> El {
    chrome_button(&format!("flock-{key}"), title, false, move |s, tx| {
        let mut request = q.clone();
        let p = current(s);
        if p.data["ownerExpired"] == true
            && p.delivery["reauthorize"] == true
            && matches!(
                value(&request["action"]),
                "feature_resume" | "feature_review" | "feature_decide" | "epic_resume"
            )
        {
            request["reauthorize"] = json!(true);
        }
        send(s, tx, request)
    })
    .h(h)
}
fn route_details(mut body: El, plan: &V) -> El {
    let p = &plan["execution"];
    if !p.is_object() {
        return body;
    }
    body = body
        .child(heading(format!(
            "{} · up to {} calls",
            value(&p["name"]),
            p["calls"]
        )))
        .child(
            label(format!(
                "{} simultaneous workers · {}s per worker",
                p["parallel"], p["seconds"]
            ))
            .wrap(),
        );
    for (role, route) in p["roles"].as_object().into_iter().flatten() {
        let text = format!(
            "{role} · {} / {} / {}",
            provider_name(value(&route["provider"])),
            model_label(route, &p["models"], &V::Null),
            value(&route["effort"])
        );
        body = body.child(label(text).wrap());
    }
    body = section(body, p, "switched", "Fallback routes");
    section(body, p, "provider_calls", "Provider limits")
}
fn decision(mut body: El, d: &Dialog, h: f32) -> El {
    let p = &d.native;
    let v = &p.data;
    let feature = v["flock"] == "feature";
    if feature {
        body = summary::plan(body, v);
        body = body.child(field!(p, "Answer or request a change", answer, true));
        let mut row = buttons();
        for (decision, caption) in [("approve", "Approve and continue"), ("revise", "Revise")] {
            let q = json!({"action":"feature_decide","id":v["id"],"revision":v["revision"],"decision":decision,"text":p.answer.text});
            row = row.child(
                action(decision, caption, h, q)
                    .disabled(decision == "revise" && p.answer.text.trim().is_empty()),
            );
        }
        body = body.child(row);
    } else if v["stage"] == "wave" {
        body = body.child(heading("Choose stories to launch"));
        let mut selected = vec![];
        for key in v["wave"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(V::as_str)
        {
            let key = key.to_owned();
            let active = p.delivery["skip"][&key] != true;
            if active {
                selected.push(key.clone())
            }
            let story = &v["stories"][&key];
            let edit_key = key.clone();
            body = body
                .child(
                    buttons().child(
                        controls::setting_switch(
                            &format!("flock-wave-{key}"),
                            &key.clone(),
                            active,
                            move |s, _| {
                                current(s).delivery["skip"][&key] = json!(active);
                            },
                        )
                        .h(h),
                    ),
                )
                .child(label(value(&story["summary"])).wrap());
            body = summary::brief(body, &story["brief"]);
            if active && let Some(edit) = p.wave_goals.get(&edit_key) {
                let container = format!("flock-edit-{edit_key}");
                body = body.child(label("Goal for this build")).child(
                    auto_grow(
                        text_input(edit, crate::ui::mono())
                            .key(&format!("flock-goal-{edit_key}"))
                            .label(format!("Goal for {edit_key}"))
                            .w_full()
                            .padding(8.)
                            .fill(color(theme::FIELD))
                            .color(color(theme::TEXT))
                            .on_edit(move |s: &mut State| {
                                current(s).wave_goals.get_mut(&edit_key).unwrap()
                            }),
                        2,
                        8,
                    )
                    .key(container),
                );
            }
        }
        let edits = p
            .wave_goals
            .iter()
            .filter(|(key, e)| {
                selected.contains(key)
                    && e.text != value(&v["stories"][key.as_str()]["brief"]["goal"])
            })
            .map(|(k, e)| (k, &e.text))
            .collect::<std::collections::BTreeMap<_, _>>();
        let q = json!({"edits":edits,"action":"epic_decide","id":v["id"],"revision":v["revision"],"decision":"approve","keys":selected});
        body=body.child(buttons().child(action("wave-start","Launch selected",h,q).disabled(selected.is_empty()))
            .child(action("wave-reject","Defer wave",h,json!({"action":"epic_decide","id":v["id"],"revision":v["revision"],"decision":"reject"}))));
    }
    body
}
fn projected_wave(mut body: El, run: &V) -> El {
    let ready = run["ready"].as_array().map_or(&[][..], Vec::as_slice);
    let running = run["stories"]
        .as_object()
        .into_iter()
        .flat_map(|rows| rows.values())
        .filter(|s| s["state"] == "running")
        .count();
    let slots = (run["concurrency"].as_u64().unwrap_or(1) as usize).saturating_sub(running);
    body = body.child(heading("Proposed wave"));
    if ready.is_empty() {
        return body
            .child(label("No eligible stories. Check the blockers and filters below.").wrap());
    }
    body = body.child(
        label(format!(
            "{slots} open {} · research and file overlap can change this order.",
            if slots == 1 { "slot" } else { "slots" }
        ))
        .wrap(),
    );
    for (index, key) in ready.iter().filter_map(V::as_str).enumerate() {
        if index == slots {
            body = body.child(heading("Waiting for a slot"));
        }
        let story = &run["stories"][key];
        let count = story["unblocks"].as_u64().unwrap_or_default();
        let impact = if count > 0 {
            format!(" · unblocks {count}")
        } else {
            String::new()
        };
        body = body.child(
            label(format!(
                "{}. {key} · {}{impact}",
                index + 1,
                value(&story["summary"])
            ))
            .key(format!("flock-ranked-{index}-{key}"))
            .wrap(),
        );
    }
    body
}
pub(in crate::workflows_ui) fn detail(d: &Dialog, h: f32, touch: bool) -> El {
    let p = &d.native;
    let v = &p.data;
    if v["flock"] == "review" {
        return findings::view(d, h);
    }
    let feature = v["flock"] == "feature";
    let kind = if feature { "Feature" } else { "Epic" };
    let title = if feature {
        value(&v["goal"])
    } else {
        value(&v["epic"])
    };
    let mut body = col()
        .key(&format!(
            "flock-{}-{}",
            value(&v["state"]),
            value(&v["stage"])
        ))
        .w_full()
        .gap(10.)
        .child(heading(format!("{kind} · {title}")));
    let id = &v["id"];
    let revision = &v["revision"];
    let action_name = value(&v["operation"]);
    if p.approval() && !action_name.ends_with("_preview") {
        body =
            body.child(label("Review this action and the exact changes before confirming.").wrap());
        body = body.child(heading(match value(&v["kind"]) {
            "integrate" => "Integrate selected stories",
            "create" => "Create remote integration branch",
            "cleanup" => "Remove landed worktrees",
            "refresh" => "Prepare a refresh review",
            "draft-pr" => "Push branch and open draft pull request",
            "land-refresh" => "Land the reviewed refresh",
            _ => "Review delivery",
        }));
        if !v["supersededRefresh"].is_null() {
            body = body
                .child(heading("Replace stale refresh review"))
                .child(label("The old worktree will be kept.").wrap());
        }
        for k in ["repo", "branch", "target", "tip", "targetTip"] {
            if let Some(t) = v[k].as_str() {
                body = body.child(label(format!("{k} · {t}")).wrap());
            }
        }
        for (i, item) in v["items"].as_array().into_iter().flatten().enumerate() {
            let story = value(&item["story"]).to_owned();
            let selected = p.delivery["skip"][&story] != true;
            body = body.child(divider());
            if v["kind"] == "integrate" {
                let key = story.clone();
                body = body.child(
                    buttons().child(
                        chrome_button(
                            &format!("flock-include-{i}"),
                            &story,
                            selected,
                            move |s, _| {
                                current(s).delivery["skip"][&key] = json!(selected);
                            },
                        )
                        .h(h),
                    ),
                );
                if !selected {
                    continue;
                }
            }
            body = body.child(code(&show(item)));
            for obligation in item["obligations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(V::as_str)
            {
                let mut row = buttons().child(label(obligation.to_owned()));
                for (state, title) in [
                    ("blocks", "Block"),
                    ("follow-up", "Follow up"),
                    ("waived", "Waive"),
                ] {
                    let key = story.clone();
                    let issue = obligation.to_owned();
                    let chosen = p.delivery["dispositions"][&key][&issue]
                        .as_str()
                        .unwrap_or("blocks")
                        == state;
                    row = row.child(
                        controls::setting_switch(
                            &format!("flock-{i}-{issue}-{state}"),
                            title,
                            chosen,
                            move |s, _| {
                                current(s).delivery["dispositions"][&key][&issue] = json!(state);
                            },
                        )
                        .h(h),
                    );
                }
                body = body.child(row);
            }
        }
        return summary::gate(body, &v["gate"]);
    }
    if p.approval() {
        let execution = &v["execution"];
        if let Some(name) = execution["name"].as_str() {
            body =
                body.child(heading(format!("{name} · up to {} calls", execution["calls"])).wrap());
        }
        body=body.child(label(if feature{
            "Build in a separate worktree and register a local review. Check all host commands before approving."
        }else{"Run eligible stories through Feature. Review the wave, checks and external updates before approving."}).wrap());
        if v["dirty"] == true {
            body = body.child(
                label("The checkout has local edits. This build starts from the pinned commit.")
                    .wrap(),
            )
        }
        body = body
            .child(label(value(&v["repo"])).wrap())
            .child(label(format!("Branch · {}", value(&v["branch"]))).wrap());
        if v["baseSha"].is_string() {
            body = body.child(label(format!("Base · {:.12}", value(&v["baseSha"]))))
        }
        if !d.host.is_empty() {
            body = body.child(label(format!("Host · {}", d.host)).wrap());
        }
        if !feature {
            body = body.child(heading("Wave limits")).child(
                label(format!(
                    "Up to {} concurrent stories · {}",
                    v["concurrency"],
                    if v["stack"] == true {
                        "Stacking enabled"
                    } else {
                        "No stacking"
                    }
                ))
                .wrap(),
            );
            for (key, title) in [("only", "Only"), ("skip", "Skip")] {
                let keys = lines(&v[key]).replace('\n', ", ");
                if !keys.is_empty() {
                    body = body.child(label(format!("{title} · {keys}")).wrap());
                }
            }
            if let Some(n) = v["estimatedCalls"].as_u64() {
                body = body.child(
                    label(format!(
                        "{n} calls estimated for one slice per story before any repairs or retries."
                    ))
                    .wrap(),
                );
            }
            if let Some(warning) = v["budgetWarning"].as_str() {
                body = body.child(heading(warning.to_owned()));
            }
        }
        body = summary::gate(body, &v["gate"]);
        body = summary::brief(body, &v["brief"]);
        if !feature {
            body = projected_wave(body, v);
        }
        let questions = lines(&v["questions"]);
        if !questions.is_empty() {
            body = body
                .child(heading("Open questions"))
                .child(label(questions).wrap());
        }
        if v["jira"] == true || v["jira_updates"] == true {
            body = body.child(heading("Includes Jira updates"))
        }
        if v["unattended"] == true {
            body = body.child(heading("Unattended · eligible stories start automatically"))
        }
        if v["gated"] == true {
            body = body.child(heading("Wait for plan approval before building"))
        }
        body = route_details(body, v);
    } else {
        let state = value(&v["state"]);
        let mut status = buttons()
            .children(
                p.busy()
                    .then(|| controls::activity_ring(14., color(theme::ACCENT), None)),
            )
            .child(heading(format!("{} · {}", state, value(&v["stage"]))));
        if state != "dry-run" && v["dry_run"] != true {
            status = status.child(controls::icon_button(
                "flock-refresh",
                "Refresh",
                ActionIcon::Refresh,
                touch,
                |s, tx| {
                    let q = current(s).inspect();
                    send(s, tx, q)
                },
            ));
        }
        if p.busy() || state == "waiting" {
            let q = json!({"action":format!("{}_cancel",value(&v["flock"])),"id":id});
            status = status.child(controls::icon_button(
                "flock-stop",
                "Stop run",
                ActionIcon::Stop,
                touch,
                move |s, tx| send(s, tx, q.clone()),
            ));
        }
        body = body.child(status);
        if !feature {
            body = body.child(label(value(&v["repo"]).to_owned()).wrap());
            if state == "dry-run" {
                body = projected_wave(body, v);
            }
        }
        if let Some(key) = p.delivery["done"].as_str() {
            let story = &v["stories"][key];
            if story["state"] != "done"
                && (story["label"] == "human-only"
                    || story["label"] == "human-gate"
                        && (story["landed"] == true || story["jiraDone"] == true))
            {
                body = body
                    .child(heading(format!("Confirm human completion · {key}")))
                    .child(label(value(&story["summary"]).to_owned()).wrap())
                    .child(buttons().child(action(
                        "done-request",
                        "Confirm landing and human action",
                        h,
                        json!({"action":"epic_done","id":id,"revision":revision,"story":key}),
                    )));
            } else {
                body = body.child(
                    label(format!(
                        "{key} has no eligible human gate. Check the story and landing status."
                    ))
                    .wrap(),
                );
            }
        }
        for key in [
            "summary",
            "error",
            "jiraWarning",
            "jiraReadWarning",
            "githubWarning",
            "deliveryError",
        ] {
            if let Some(text) = v[key].as_str().filter(|t| !t.is_empty()) {
                body = body.child(label(text).wrap());
            }
        }
        if let Some(n) = v["usage"]["calls"].as_u64().filter(|_| state != "dry-run") {
            body = body.child(
                label(format!(
                    "{} · {n} {} recorded",
                    value(&v["profile"]),
                    if n == 1 { "call" } else { "calls" }
                ))
                .wrap(),
            );
        }
        if v["ownerExpired"] == true && !p.busy() {
            let authorized = p.delivery["reauthorize"] == true;
            body=body.child(heading("Original conversation ended"))
                .child(label("Continuing will detach this run and its inactive children from the original task. Check the approved scope and execution profile first.").wrap());
            body = route_details(body, v);
            body = body.child(
                buttons().child(
                    chrome_button(
                        "flock-reauthorize",
                        "Allow detached continuation",
                        authorized,
                        move |s, _| {
                            current(s).delivery["reauthorize"] = json!(!authorized);
                        },
                    )
                    .h(h),
                ),
            );
            if !authorized {
                return body;
            }
        }
        if state == "waiting" && (feature || v["ownerExpired"] != true) {
            body = decision(body, d, h);
        }
        let mut actions = buttons();
        if !feature && v["delivery"].is_object() && matches!(state, "failed" | "interrupted") {
            body=body.child(heading("Delivery could not be confirmed"))
                .child(label("Check the remote before continuing. Stopping retries keeps existing remote and local changes and records the outstanding delivery. Resume to reconcile.").wrap());
            actions = actions.child(action(
                "abandon",
                "Stop retrying delivery",
                h,
                json!({"action":"epic_resume","id":id,"revision":revision,"abandon_delivery":true}),
            ));
        }
        if matches!(state, "failed" | "interrupted" | "cancelled")
            && (!feature || v["question"].is_null())
            || !feature && state == "waiting" && (v["stage"] != "wave" || v["ownerExpired"] == true)
            || feature
                && state == "complete"
                && v["continued"] != true
                && v["unfinished"].as_array().is_some_and(|a| !a.is_empty())
        {
            actions=actions.child(action("resume","Resume",h,json!({"action":format!("{}_resume",value(&v["flock"])),"id":id,"revision":revision})));
        }
        if feature
            && v["baseline"] == true
            && v["stageStatus"]["build"].is_object()
            && v["pendingCommit"].is_null()
            && v["question"].is_null()
            && !matches!(value(&v["stage"]), "plan" | "build" | "interview")
            && matches!(state, "complete" | "failed" | "interrupted" | "cancelled")
        {
            body = body.child(field!(p, "Reviewer instructions · optional", answer, true));
            actions = actions.child(action(
                "review-only",
                "Review again",
                h,
                json!({"action":"feature_review","id":id,"revision":revision,"text":p.answer.text}),
            ));
        }
        if !feature && matches!(state, "waiting" | "interrupted" | "failed") {
            if v["unattended"] == true {
                actions = actions.child(action(
                    "attended",
                    "Resume with approvals",
                    h,
                    json!({"action":"epic_resume","id":id,"revision":revision,"unattended":false}),
                ));
            }
            let children = v["stories"]
                .as_object()
                .is_some_and(|stories| stories.values().any(|s| s["state"] == "running"));
            let delivery = v["delivery"].is_object();
            if !children && !delivery && v["branch"] != v["target"] {
                for (op, title) in [
                    ("integrate", "Preview integration"),
                    ("refresh", "Preview refresh"),
                ] {
                    actions = actions.child(action(
                        &format!("epic-{op}"),
                        title,
                        h,
                        json!({"action":format!("epic_{op}"),"id":id,"revision":revision}),
                    ));
                }
            }
            if !children
                && !delivery
                && v["stories"].as_object().is_some_and(|map| {
                    map.values().any(|item| {
                        item["landed"] == true
                            && item["cleaned"] != true
                            && item["worktree"].is_string()
                    })
                })
            {
                actions = actions.child(action(
                    "cleanup",
                    "Preview cleanup",
                    h,
                    json!({"action":"epic_cleanup","id":id,"revision":revision}),
                ));
            }
            let queued = v["outbox"].as_array().is_some_and(|rows| !rows.is_empty());
            if children || delivery || queued {
                if p.delivery["finish"] == true {
                    body = body.child(
                        label(if children {
                            "Wait for active stories before closing this epic."
                        } else if delivery {
                            "Resolve the pending delivery before closing this epic."
                        } else {
                            "Resume to send queued Jira updates before closing this epic."
                        })
                        .wrap(),
                    );
                }
            } else if p.delivery["finish"] == true {
                actions = actions.child(action(
                    "finish-confirm",
                    "Confirm close-out",
                    h,
                    json!({"action":"epic_finish","id":id,"revision":revision}),
                ));
            } else {
                actions = actions.child(
                    chrome_button("flock-finish", "Finish epic", false, |s, _| {
                        current(s).delivery["finish"] = json!(true)
                    })
                    .h(h),
                );
            }
        }
        body = body.child(actions);
        body = summary::outcome(body, v);
        if state == "complete" && feature {
            if let (Some(slug), Some(base), Some(head)) = (
                v["localReviewId"].as_str(),
                v["baseSha"].as_str(),
                v["reviewedHead"].as_str(),
            ) {
                let range = collie::review::PinnedRange {
                    base: base.to_owned(),
                    head: head.to_owned(),
                };
                let slug = slug.to_owned();
                let host = d.host.clone();
                body = body.child(
                    buttons().child(
                        primary_button("flock-open-local", "Open local review", move |s, tx| {
                            if s.review
                                .worker
                                .as_ref()
                                .is_some_and(|w| w.primary_server() == host)
                            {
                                close(s, tx);
                                s.open_epic_local_review(slug.clone(), Some(range.clone()), tx);
                            } else {
                                s.workflows.as_mut().unwrap().error = Some(
                                    "Connect Review to the host that owns this worktree.".into(),
                                );
                            }
                        })
                        .h(h),
                    ),
                );
            }
            for (k, t) in [("reviewSlug", "Local review"), ("worktree", "Worktree")] {
                if let Some(text) = v[k].as_str() {
                    body = body.child(heading(t)).child(label(text.to_owned()).wrap());
                }
            }
        }
    }
    for (key, story) in v["stories"].as_object().into_iter().flatten() {
        let status = if story["state"] == "ready" {
            story["status"].as_str().unwrap_or_else(|| {
                if v["ready"]
                    .as_array()
                    .is_some_and(|a| a.contains(&json!(key)))
                {
                    "ready"
                } else {
                    "deferred"
                }
            })
        } else {
            value(&story["state"])
        };
        body = body
            .child(divider())
            .child(heading(format!("{} · {}", key, status)))
            .child(label(value(&story["summary"])).wrap());
        for key in ["label", "why", "needsHuman"] {
            if let Some(reason) = story[key].as_str().filter(|s| !s.is_empty()) {
                body = body.child(label(reason).wrap());
            }
        }
        let mut controls = buttons();
        if story["child"].is_string() {
            controls = controls.child(action(
                &format!("child-{key}"),
                "Open feature",
                h,
                json!({"action":"feature_inspect","id":story["child"]}),
            ));
        }
        if !p.approval() && matches!(value(&v["state"]), "waiting" | "interrupted" | "failed") {
            if (story["label"] == "human-only"
                || story["label"] == "human-gate"
                    && (story["landed"] == true || story["jiraDone"] == true))
                && story["state"] != "done"
            {
                controls = controls.child(action(
                    &format!("done-{key}"),
                    if story["label"] == "human-gate" && story["landed"] != true {
                        "Confirm landing and human action"
                    } else {
                        "Confirm human work done"
                    },
                    h,
                    json!({"action":"epic_done","id":id,"revision":revision,"story":key}),
                ));
            }
            if story["state"] == "needs-human" && story["label"] != "human-only" {
                controls = controls.child(action(
                    &format!("rebuild-{key}"),
                    "Retry story",
                    h,
                    json!({"action":"epic_resume","id":id,"story":key,"revision":revision}),
                ));
            }
            if story["state"] == "built" && v["branch"] == v["target"] {
                controls = controls.child(action(
                    &format!("pr-{key}"),
                    "Preview PR",
                    h,
                    json!({"action":"epic_pr","id":id,"story":key,"revision":revision}),
                ));
            }
        }
        body = body.child(controls)
    }
    body = body.child(
        buttons().child(
            chrome_button("flock-details", "Execution details", p.details, |s, _| {
                let p = current(s);
                p.details = !p.details;
            })
            .h(h),
        ),
    );
    if p.details {
        if let Some(run_id) = id.as_str().filter(|_| !p.approval()) {
            let copy = run_id.to_owned();
            body = body
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(6.)
                        .child(heading("Run ID").grow(1.))
                        .child(controls::icon_button(
                            "flock-copy-id",
                            "Copy run ID",
                            ActionIcon::Copy,
                            touch,
                            move |_, tx| {
                                crate::command_ui::navigation::copy_and_announce(
                                    tx,
                                    copy.clone(),
                                    "Run ID copied",
                                )
                            },
                        )),
                )
                .child(code(run_id));
        }
        for (key, title) in [
            ("worktree", "Worktree"),
            ("brief", "Approved brief"),
            ("plan", "Plan"),
            ("report", "Recorded report"),
            ("outcome", "Outcome"),
            ("usage", "Usage"),
            ("stageStatus", "Stages"),
            ("ledger", "Gate ledger"),
            ("notes", "Notes"),
            ("decisions", "Decisions"),
            ("outbox", "Queued updates"),
            ("deliveries", "Delivery receipts"),
            ("runDir", "Host directory"),
        ] {
            body = section(body, v, key, title);
        }
        if !p.approval() {
            body = route_details(body, v)
        }
    }
    body
}
pub(in crate::workflows_ui) fn footer(d: &Dialog, h: f32) -> Option<El> {
    let v = &d.native.data;
    if !d.native.approval() {
        return None;
    }
    if d.expired {
        return Some(
            buttons()
                .padding(12.)
                .child(label("Approval expired. Preview the current scope again.").wrap())
                .child(chrome_button("flock-expired-back", "Back", false, back).h(h)),
        );
    }
    let (op, title) = match value(&v["operation"]) {
        "feature_preview" => ("feature_start", "Approve feature"),
        "epic_preview" => ("epic_start", "Approve epic"),
        "epic_integrate" => (
            "epic_integrate",
            if v["kind"] == "create" {
                "Create integration branch"
            } else {
                "Integrate approved work"
            },
        ),
        "epic_refresh" => ("epic_refresh", "Create refresh review"),
        "epic_cleanup" => ("epic_cleanup", "Clean up selected work"),
        "epic_pr" => ("epic_pr", "Create pull request"),
        "review_preview_draft" => ("review_post", "Create pending review"),
        _ => return None,
    };
    let mut q = json!({"action":op,"receipt":v["receipt"],"id":v["id"],"revision":v["revision"],"confirm":true});
    let mut blocked = false;
    if let Some(items) = v["items"].as_array() {
        let mut keys = vec![];
        q["dispositions"] = d.native.delivery["dispositions"].clone();
        for item in items {
            let key = value(&item["story"]);
            if d.native.delivery["skip"][key] == true {
                continue;
            }
            keys.push(key);
            for issue in item["obligations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(V::as_str)
            {
                blocked |= !matches!(
                    value(&q["dispositions"][key][issue]),
                    "follow-up" | "waived"
                );
            }
        }
        blocked |= !items.is_empty() && keys.is_empty();
        q["keys"] = json!(keys);
    }
    let mut row = buttons();
    if v["invitation"].is_string() {
        let invitation = v["invitation"].clone();
        row = row.child(
            chrome_button("flock-dismiss", "Dismiss", false, move |s, tx| {
                current(s).back();
                send(s, tx, json!({"action":"flock_dismiss","id":invitation}));
            })
            .h(h),
        );
    }
    Some(
        row.child(
            primary_button("flock-approve", title, move |s, tx| send(s, tx, q.clone()))
                .h(h)
                .grow(1.)
                .disabled(blocked || d.pending.is_some()),
        )
        .padding(12.)
        .key("flock-footer"),
    )
}
