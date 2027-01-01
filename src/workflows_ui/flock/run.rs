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
    let dispatch = move |s: &mut State, tx: &mut Tx| {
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
    };
    let control = format!("flock-{key}");
    if matches!(key, "approve" | "wave-start" | "retry-baseline") {
        primary_button(&control, title, dispatch).h(h)
    } else if key == "revise" {
        controls::secondary_button(&control, title, h >= 44., dispatch).h(h)
    } else {
        chrome_button(&control, title, false, dispatch).h(h)
    }
}
fn route_details(mut body: El, plan: &V) -> El {
    let p = &plan["execution"];
    if !p.is_object() {
        return body;
    }
    body = body
        .child(heading(
            if plan["receipt"].is_string()
                && matches!(
                    value(&plan["operation"]),
                    "feature_preview" | "epic_preview"
                )
            {
                "Worker routes".to_owned()
            } else {
                format!(
                    "{} · up to {} calls",
                    value(&p["name"]),
                    plan["allowance"]["total"]
                        .as_u64()
                        .or_else(|| p["calls"].as_u64())
                        .unwrap_or_default()
                )
            },
        ))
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
    if plan["allowance"].is_object() {
        body = section(body, p, "provider_calls", "Profile provider limits");
        section(body, plan, "allowance", "Approved Epic overrides")
    } else {
        section(body, p, "provider_calls", "Provider limits")
    }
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
    if let Some(body) = decision::completion_body(p) {
        return body;
    }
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
        .key(format!(
            "flock-{}-{}",
            value(&v["state"]),
            value(&v["stage"])
        ))
        .w_full()
        .gap(10.);
    let deciding = decision::decision_title(p, false).is_some();
    let run_title = format!("{kind} · {title}");
    if !deciding {
        body = body.child(
            if feature && p.approval() {
                text(title.to_owned())
                    .font(crate::ui::type_scale::heading().lh(21.))
                    .color(color(theme::TEXT))
                    .wrap()
            } else {
                heading(run_title.clone())
            }
            .key("flock-run-title"),
        );
    }
    let id = &v["id"];
    let revision = &v["revision"];
    let action_name = value(&v["operation"]);
    if p.approval() && !action_name.ends_with("_preview") {
        body =
            body.child(label("Review this action and the exact changes before confirming.").wrap());
        body = body.child(heading(match value(&v["kind"]) {
            "scope" => "Add stories to this Epic",
            "integrate" => "Integrate selected stories",
            "create" => "Create remote integration branch",
            "cleanup" => "Remove landed worktrees",
            "refresh" => "Prepare a refresh review",
            "draft-pr" => "Push branch and open draft pull request",
            "land-refresh" => "Land the reviewed refresh",
            _ => "Review delivery",
        }));
        if v["kind"] == "scope" {
            body=body.child(label("Adding stories launches no work. Resume with approvals to research eligible stories. Existing calls still count.").wrap())
                .child(heading("Minimum per researched story")).child(code(&show(&v["minimum"])))
                .child(heading("Remaining calls")).child(code(&show(&v["available"])));
        }
        if let Some(warning) = v["budgetWarning"].as_str() {
            body = body.child(label(format!("All eligible additions · {warning}")).wrap());
        }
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
            if v["kind"] == "integrate" || v["kind"] == "scope" {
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
            if v["kind"] == "scope" {
                body = body.child(label(value(&item["summary"])).wrap()).child(
                    label(format!(
                        "{} · {}",
                        value(&item["label"]),
                        value(&item["state"])
                    ))
                    .wrap(),
                );
                body = section(body, item, "blockedBy", "Blocked by");
            } else {
                body = body.child(code(&show(item)));
            }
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
        body = definitions::preview(body, d, v, h);
        let mut settings = col()
            .w_full()
            .gap(6.)
            .padding(10.)
            .radius(6.)
            .fill(color(theme::FIELD));
        let execution = &v["execution"];
        if let Some(name) = execution["name"].as_str() {
            settings = settings
                .child(heading(format!("{name} · up to {} calls", execution["calls"])).wrap());
        }
        let steps = v["strategy"]["steps"].as_array();
        let includes =
            |op: &str| steps.is_none_or(|items| items.iter().any(|step| step["op"] == op));
        let scope = if feature {
            if !includes("build") {
                "Produce a plan only. No build or review proposal."
            } else if !includes("propose") {
                "Build in a separate worktree and produce a report. No review proposal."
            } else if steps.is_some_and(|items| {
                items
                    .iter()
                    .any(|step| step["op"] == "propose" && step["when"] == "clean")
            }) {
                "Build in a separate worktree. Propose a local review only for a clean result."
            } else {
                "Build in a separate worktree and register a local review. Check all host commands before approving."
            }
        } else if !includes("delegate") {
            "Prioritize and research stories. No Feature children will start."
        } else if !includes("delivery") {
            "Delegate stories to Feature children. Stop before delivery."
        } else {
            "Run eligible stories through Feature. Review the wave, checks and external updates before approving."
        };
        settings = settings.child(label(scope).wrap());
        if v["jira"] == true || v["jira_updates"] == true {
            settings = settings.child(heading("Includes Jira updates"))
        }
        if v["unattended"] == true {
            settings = settings.child(heading("Unattended · eligible stories start automatically"))
        }
        if v["gated"] == true && includes("build") {
            settings = settings.child(heading("Wait for plan approval before building"))
        }
        if v["dirty"] == true {
            settings = settings.child(
                label("The checkout has local edits. This build starts from the pinned commit.")
                    .wrap(),
            )
        }
        settings = settings
            .child(label(value(&v["repo"])).wrap())
            .child(label(format!("Branch · {}", value(&v["branch"]))).wrap());
        if v["baseSha"].is_string() {
            settings = settings.child(label(format!("Base · {:.12}", value(&v["baseSha"]))))
        }
        body = body.child(settings);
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
            if v["waveBudget"]["version"] == 1 {
                body = decision::allowance(body, p, h);
            } else if let Some(warning) = v["budgetWarning"].as_str() {
                body = body.child(heading(warning.to_owned()));
            }
        }
        if !feature {
            body = projected_wave(body, v);
        }
        body = summary::gate(body, &v["gate"]);
        body = if feature {
            summary::preview(body, p, h)
        } else {
            summary::brief(body, &v["brief"])
        };
        let questions = lines(&v["questions"]);
        if !questions.is_empty() {
            body = body
                .child(heading("Open questions"))
                .child(label(questions).wrap());
        }
        body = route_details(body, v);
    } else {
        let state = value(&v["state"]);
        let mut status = if deciding {
            row()
                .w_full()
                .items_center()
                .gap(4.)
                .child(heading(run_title).w(0.).grow(1.))
        } else {
            buttons()
                .children(
                    p.busy()
                        .then(|| controls::activity_ring(14., color(theme::ACCENT), None)),
                )
                .child(heading(crate::trails_ui::status(state, value(&v["stage"]))))
        };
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
        if matches!(state, "queued" | "running" | "waiting") {
            status = status.child(controls::icon_button(
                "flock-stop",
                "Stop run",
                ActionIcon::Stop,
                touch,
                |s, tx| {
                    current(s).confirmation = Some(decision::Confirmation::Stop);
                    tx.focus_when_shown("flock-stop-keep", tx.by_keys());
                },
            ));
        }
        body = body.child(status);
        if feature && matches!(state, "interrupted" | "cancelled" | "failed" | "complete") {
            let completed = v["completed"].as_object().map_or(0, serde_json::Map::len);
            if v["reviewUncertain"] == true {
                body=body.child(heading("Assessment interrupted"))
                    .child(label("A worker may have run without returning a result. Inspect the saved evidence before choosing Review again. A fresh review consumes provider calls.").wrap());
            }
            if completed > 0 && state != "complete" {
                body=body.child(label(format!("{completed} saved slices. Resume checks the worktree, keeps matching commits and can run more checks and provider calls.")).wrap());
            }
            if v["pendingCommit"].is_object() {
                body=body.child(label("Commit pending. Resume checks the saved changes against the worktree before continuing.").wrap());
            }
        }
        if !feature && v["researchLimited"] == true {
            body=body.child(label("Research stopped after an extra batch to preserve calls. Remaining candidates can be reconsidered on the next pass.").wrap());
        }
        let baseline = feature && state == "failed" && v["baselineFailure"].is_string();
        if baseline {
            let sha: String = value(&v["baseSha"]).chars().take(9).collect();
            body = body.child(heading(value(&v["baselineFailure"]).to_owned()))
                .child(label(format!("No builder ran. Retry the approved checks on {sha} and continue if they pass.")).wrap());
            let mut controls = buttons();
            if v["ownerExpired"] != true || p.delivery["reauthorize"] == true {
                controls = controls.child(action(
                    "retry-baseline",
                    "Retry baseline",
                    h,
                    json!({"action":"feature_resume","id":id,"revision":revision}),
                ));
            }
            let expanded = p.delivery["showFailure"] == true;
            body = body.child(
                controls.child(
                    controls::secondary_button(
                        "flock-failure-log",
                        if expanded { "Hide log" } else { "Show log" },
                        touch,
                        move |s, _| current(s).delivery["showFailure"] = json!(!expanded),
                    )
                    .h(h),
                ),
            );
            if expanded {
                body = body.child(code(value(&v["error"])).key("flock-baseline-output"));
            }
        }
        if !feature {
            let repo = value(&v["repo"]);
            let location = if deciding {
                repo.trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or(repo)
            } else {
                repo
            };
            body = body.child(label(location.to_owned()).wrap());
            if state == "dry-run" {
                body = projected_wave(body, v);
            }
        }
        if let Some(key) = p.delivery["done"].as_str() {
            body = body.child(label(format!(
                "{key} cannot be marked done. Check the story, landing status and pending deliveries."
            )).wrap());
        }
        for key in [
            "summary",
            "error",
            "jiraWarning",
            "jiraReadWarning",
            "githubWarning",
            "deliveryError",
        ] {
            if deciding && key == "summary" || baseline && key == "error" {
                continue;
            }
            if let Some(text) = v[key].as_str().filter(|t| !t.is_empty()) {
                body = body.child(label(text).wrap());
            }
        }
        if !deciding && let Some(n) = v["usage"]["calls"].as_u64().filter(|_| state != "dry-run") {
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
        if !feature
            && !deciding
            && (state == "dry-run"
                || v["stage"] == "allowance"
                || v["waveBudget"]["grant"]["id"].is_string()
                || v["waveBudget"]["policyWarning"].is_string())
        {
            body = decision::allowance(body, p, h);
        }
        body = decision::body(body, p, h);
        let mut actions = buttons();
        if !feature
            && v["delivery"].is_object()
            && matches!(state, "failed" | "interrupted" | "cancelled")
        {
            body=body.child(heading("Delivery could not be confirmed"))
                .child(label("Check the remote before continuing. Stopping retries keeps existing remote and local changes and records the outstanding delivery. Retry delivery to reconcile and complete the approved operation.").wrap());
            actions = actions.child(action(
                "abandon",
                "Stop retrying delivery",
                h,
                json!({"action":"epic_resume","id":id,"revision":revision,"abandon_delivery":true}),
            ));
        }
        if !feature && v["delivery"].is_object() && state != "running" {
            actions = actions.child(action(
                "retry-delivery",
                "Retry delivery",
                h,
                json!({"action":"epic_resume","id":id,"revision":revision,"retry_delivery":true}),
            ));
        } else if matches!(state, "failed" | "interrupted" | "cancelled")
            && !baseline
            && (!feature || v["question"].is_null())
            || !feature && state == "waiting" && (v["stage"] != "wave" || v["ownerExpired"] == true)
            || feature
                && state == "complete"
                && v["continued"] != true
                && v["unfinished"].as_array().is_some_and(|a| !a.is_empty())
        {
            actions=actions.child(action("resume","Resume",h,json!({"action":format!("{}_resume",value(&v["flock"])),"id":id,"revision":revision})));
        }
        if !feature && matches!(state, "waiting" | "interrupted" | "failed") {
            if v["unattended"] == true && v["delivery"].is_null() {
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
            if !children
                && !delivery
                && v["jiraOrigin"].is_string()
                && state == "waiting"
                && v["stage"] != "wave"
            {
                actions = actions.child(action(
                    "scope",
                    "Review new stories",
                    h,
                    json!({"action":"epic_amend","id":id,"revision":revision}),
                ));
            }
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
            if let Some(reason) = decision::finish_blocker(v) {
                if p.delivery["finish"] == true {
                    body = body.child(label(reason).wrap());
                }
            } else {
                actions = actions.child(
                    chrome_button("flock-finish", "Finish epic", false, |s, tx| {
                        let d = s.workflows.as_mut().unwrap();
                        d.native.request_finish(tx);
                        d.guard_approval(tx);
                    })
                    .h(h),
                );
            }
        }
        body = body.child(actions);
        body = summary::outcome(body, v);
        if state == "complete"
            && feature
            && let (Some(slug), Some(base), Some(head)) = (
                v["localReviewId"].as_str(),
                v["baseSha"].as_str(),
                v["reviewedHead"].as_str(),
            )
        {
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
                            s.workflows.as_mut().unwrap().error =
                                Some("Connect Review to the host that owns this worktree.".into());
                        }
                    })
                    .h(h),
                ),
            );
        }
        if feature
            && v["baseline"] == true
            && v["stageStatus"]["build"].is_object()
            && v["pendingCommit"].is_null()
            && v["question"].is_null()
            && !matches!(value(&v["stage"]), "plan" | "build" | "interview")
            && matches!(state, "complete" | "failed" | "interrupted" | "cancelled")
        {
            body = body.child(label("Reviewer instructions · optional").wrap())
                .child(field!(p, h, "Instructions", answer, true))
                .child(buttons().child(action(
                "review-only",
                "Review again",
                h,
                json!({"action":"feature_review","id":id,"revision":revision,"text":p.answer.text}),
            )));
        }
    }
    for (key, story) in v["stories"].as_object().into_iter().flatten() {
        // The approval already contains these briefs. Keep routine progress in
        // Junction and the backlog in Epic. Keep recovery and delivery reachable.
        if !p.approval()
            && !p.details
            && (deciding || !matches!(value(&story["state"]), "built" | "needs-human"))
        {
            continue;
        }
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
            .child(heading(format!("{} · {}", key, status)));
        if p.approval() || p.details {
            body = body.child(label(value(&story["summary"])).wrap());
        }
        for key in ["label", "why", "needsHuman"] {
            if key != "needsHuman" && !p.approval() && !p.details {
                continue;
            }
            if let Some(reason) = story[key].as_str().filter(|s| !s.is_empty()) {
                body = body.child(label(reason).wrap());
            }
        }
        let mut controls = buttons();
        if !p.approval() && value(id).starts_with("epic-") {
            let host = d.host.clone();
            let controller = value(id).to_owned();
            let epic = value(&v["epic"]).to_owned();
            let story_key = key.clone();
            controls = controls.child(
                chrome_button(
                    &format!("flock-epic-{key}"),
                    "Open Epic",
                    false,
                    move |s, tx| {
                        if s.epic.worker.as_ref().is_some_and(|w| w.server() == host) {
                            close(s, tx);
                            s.show_epic_source(&epic, &controller, Some(story_key.clone()), tx);
                        } else if let Some(d) = s.workflows.as_mut() {
                            d.error = Some("Connect Epic to the host that owns this run.".into());
                        }
                    },
                )
                .h(h),
            );
        }
        if story["child"].is_string() {
            controls = controls.child(action(
                &format!("child-{key}"),
                "Open feature",
                h,
                json!({"action":"feature_inspect","id":story["child"]}),
            ));
        }
        if !p.approval() && matches!(value(&v["state"]), "waiting" | "interrupted" | "failed") {
            if decision::can_complete(v, story) {
                let story_key = key.clone();
                controls = controls.child(
                    chrome_button(
                        &format!("flock-done-{key}"),
                        "Mark done…",
                        false,
                        move |s, tx| {
                            let d = s.workflows.as_mut().unwrap();
                            d.native.request_done(&story_key, tx);
                            d.guard_approval(tx);
                        },
                    )
                    .label(format!("Mark {key} done"))
                    .h(h),
                );
            }
            if story["state"] == "needs-human"
                && matches!(story["label"].as_str(), Some("agent-auto" | "human-gate"))
                && story["jiraDone"] != true
                && story["landed"] != true
                && story["humanDone"] != true
                && story["failureKind"] != "uncertain-assessment"
                && v["delivery"].is_null()
                && v["stage"] != "wave"
                && v["outbox"].as_array().is_none_or(Vec::is_empty)
                && v["admitted"].as_array().is_none_or(Vec::is_empty)
                && !v["stories"]
                    .as_object()
                    .is_some_and(|rows| rows.values().any(|s| s["state"] == "running"))
            {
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
            body = body
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(6.)
                        .child(heading("Run ID").grow(1.))
                        .child(controls::copy_run_id("flock-copy-id", run_id, touch)),
                )
                .child(code(run_id));
        }
        if deciding {
            body = section(body, v, "summary", "Run summary");
            body = section(body, v, "profile", "Profile");
            body = section(body, v, "repo", "Repository");
        }
        for (key, title) in [
            ("reviewSlug", "Local review"),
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
            body = definitions::preview(body, d, v, h);
            body = route_details(body, v)
        }
    }
    body
}
pub(in crate::workflows_ui) fn footer(
    d: &Dialog,
    h: f32,
    compact: bool,
    short: bool,
) -> Option<El> {
    let v = &d.native.data;
    if let Some(editor) = &d.native.finding {
        return Some(editor.footer(d, h, compact));
    }
    if !d.native.approval() {
        return decision::footer(d, h, compact, short);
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
        "epic_amend" => ("epic_amend", "Add selected stories"),
        "epic_refresh" => ("epic_refresh", "Create refresh review"),
        "epic_cleanup" => ("epic_cleanup", "Clean up selected work"),
        "epic_pr" => ("epic_pr", "Create pull request"),
        "review_preview_draft" => ("review_post", "Create pending review"),
        _ => return None,
    };
    let mut q = json!({"action":op,"receipt":v["receipt"],"id":v["id"],"revision":v["revision"],"confirm":true});
    let mut blocked = None;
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
                if !matches!(
                    value(&q["dispositions"][key][issue]),
                    "follow-up" | "waived"
                ) {
                    blocked = Some("Choose follow-up or waive for each outstanding issue.");
                }
            }
        }
        if !items.is_empty() && keys.is_empty() {
            blocked = Some("Select at least one story to continue.");
        }
        q["keys"] = json!(keys);
    }
    let dismiss = v["invitation"].as_str().map(|id| {
        let invitation = id.to_owned();
        controls::secondary_button("flock-dismiss", "Dismiss", h >= 44., move |s, tx| {
            current(s).back();
            send(s, tx, json!({"action":"flock_dismiss","id":invitation}));
        })
        .disable_action_if(d.pending.is_some())
        .h(h)
    });
    let approve = primary_button("flock-approve", title, move |s, tx| send(s, tx, q.clone()))
        .h(h)
        .disable_action_if(
            blocked.is_some() || d.pending.is_some() || d.approval_ready_at.is_some(),
        );
    let stacked = compact && dismiss.is_some();
    let actions = plan::approval_actions(dismiss, approve, compact).px(16.);
    Some(
        col()
            .w_full()
            .child(divider())
            .children(blocked.map(|hint| label(hint).wrap().px(16.)))
            .child(if stacked {
                actions.py(controls::action_inset(short))
            } else {
                actions.h(controls::action_row_height(h >= 44., h, short))
            })
            .key("flock-footer"),
    )
}
