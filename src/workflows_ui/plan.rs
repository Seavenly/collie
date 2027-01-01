//! A plan is a receipt for the program, input, evidence and provider routes
//! the user is looking at. Keep the approval action outside the scroller.
use super::*;

pub(super) fn active(d: &Dialog) -> bool {
    d.editor.is_none()
        && d.comparison.is_null()
        && d.detail["receipt"].is_string()
        && d.detail["id"].is_null()
}

pub(super) fn copy_definition(q: &mut V, v: &V) {
    q["roles"] = definitions::roles(v).clone();
    for field in ["source", "decisions", "manifest"] {
        if let Some(data) = v.get(field) {
            q[field] = data.clone();
        }
    }
}

fn request(v: &V, profile: &str) -> V {
    // Send only request fields. Large resolved route tables, quota windows
    // and provider metadata may exceed the request budget when echoed back.
    let mut q = json!({"profile":profile});
    for field in [
        "target",
        "program",
        "owner",
        "focus",
        "delta",
        "input",
        "retry_of",
        "reuse",
        "evaluate",
        "proposal",
        "plan",
        "regenerate",
    ] {
        if let Some(value) = v.get(field) {
            q[field] = value.clone();
        }
    }
    if v["program"] == "adhoc" {
        copy_definition(&mut q, v);
    }
    q
}

pub(super) fn can_refresh(d: &Dialog) -> bool {
    active(d) && d.pending.is_none() && !(d.expired && d.detail["proposal"].is_string())
}

fn can_start(d: &Dialog) -> bool {
    active(d)
        && !d.refresh_required
        && !d.expired
        && d.pending.is_none()
        && d.approval_ready_at.is_none()
}

pub(super) fn refresh(s: &mut State, tx: &mut Tx, profile: &str) {
    let d = s.workflows.as_mut().unwrap();
    if !can_refresh(d) {
        return;
    }
    // Only a new host receipt can authorize starting after a route change.
    d.refresh_required = true;
    let v = &d.detail;
    let q = if v["proposal"].is_string() {
        json!({"action":"reroute","id":v["proposal"],"receipt":v["receipt"],"profile":profile})
    } else {
        let mut q = request(v, profile);
        q["action"] = json!("preview");
        q
    };
    send(s, tx, q);
}

fn start(s: &mut State, tx: &mut Tx) {
    let Some(d) = s.workflows.as_ref().filter(|d| can_start(d)) else {
        return;
    };
    let mut q = request(&d.detail, value(&d.detail["profile"]));
    q["action"] = json!("start");
    q["receipt"] = d.detail["receipt"].clone();
    q["key"] = json!(d.key);
    send(s, tx, q)
}

pub(super) fn program(v: &V) -> &str {
    if v["regenerate"].is_string() {
        return "Regenerate report";
    }
    match value(&v["program"]) {
        "quick" => "Quick review",
        "full" => "Full review",
        "adhoc" => "One-off program",
        "research" if v["research"].is_object() => "Research",
        name => name,
    }
}
pub(super) fn scope(v: &V) -> Option<El> {
    let head = v["pin"]["head"].as_str()?;
    Some(
        label(format!(
            "{} · {:.10} → {:.10}",
            if v["delta"] == true {
                "Since last review"
            } else {
                "Full diff"
            },
            value(&v["pin"]["comparison"]),
            head
        ))
        .wrap(),
    )
}

pub(super) fn target(v: &V) -> &str {
    match value(&v["target"]) {
        "input" if v["research"]["local"]["experiments"] == true => "Isolated experiments",
        "input" if v["research"].is_object() => "Read only",
        "input" => "Supplied text",
        "fixture" => "With a bug",
        "clean" => "Clean",
        "repaired" => "Repaired",
        target => target,
    }
}
pub(super) fn limits(v: &V) -> String {
    let calls = v["calls"].as_u64().unwrap_or_default();
    let seconds = v["seconds"].as_u64().unwrap_or_default();
    let duration = match seconds {
        n if n < 60 => format!("{n}s"),
        n if n % 60 == 0 => format!("{} min", n / 60),
        n => format!("{}m {}s", n / 60, n % 60),
    };
    format!(
        "Up to {calls} {} · {} concurrent · {duration}",
        if calls == 1 { "call" } else { "calls" },
        v["parallel"]
    )
}

pub(super) fn view(d: &Dialog, h: f32) -> El {
    let v = &d.detail;
    let demo = v["fixture"] == true;
    let builtin = definitions::review(v);
    let mut body = col()
        .w_full()
        .gap(9.)
        .child(heading(format!("{} · {}", program(v), target(v))))
        .children(scope(v));
    if let Some(summary) = v["plan"].as_str().filter(|p| !p.trim().is_empty()) {
        body = body.child(label(summary).wrap());
    }
    if !v["manifest"].is_object()
        && let Some(version) = v["program_version"].as_u64()
    {
        body = body.child(label(format!("Program revision {version}")));
    }
    if v["evaluate"].is_string() {
        body = body.child(heading(format!(
            "Frozen comparison · {:.12}",
            value(&v["pin"]["digest"])
        )));
    }
    if let Some(focus) = v["focus"].as_str().filter(|s| !s.is_empty()) {
        body = body.child(label(format!("Focus · {focus}")).wrap());
    }
    let plan = &v["input"]["review_plan"];
    if v["regenerate"].is_string() {
        body = body.child(label("Update the original trail’s overview and diagrams using saved evidence. Keep its findings, verdict and audit unchanged. Includes one retry if the walkthrough fails validation. Follow progress in Report history.").wrap());
        if plan["check"] != true {
            body = body.child(heading("Page check disabled"));
        }
    } else if builtin && plan.is_object() {
        let options = &v["input"]["review"];
        let urgency = options["urgency"].as_str().unwrap_or("standard");
        let cap = options["max_comments"].as_u64().unwrap_or(20);
        body = body.child(heading("Review scope"));
        if plan["full"] == true {
            let lenses = plan["lenses"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(V::as_str)
                .collect::<Vec<_>>();
            body = body.child(label(lenses.join(" · ")).wrap());
        }
        let mut included = vec![];
        for (key, title) in [
            ("audit", "Independent audit"),
            ("overview", "Overview"),
            ("ledger", "Behavior ledger"),
            ("check", "Page check"),
        ] {
            if plan[key] == true {
                included.push(title);
            }
        }
        if !included.is_empty() {
            body = body.child(label(included.join(" · ")).wrap());
        }
        if plan["audit"] != true {
            body = body.child(heading("Independent audit disabled"));
        }
        body = body.child(
            label(format!(
                "{urgency} · up to {cap} comments · separate confirmation for GitHub"
            ))
            .wrap(),
        );
    } else if v["research"].is_object() {
        body = research::settings(body, d, h, true);
    } else if !v["input"].is_null() {
        body = body.child(code(
            &serde_json::to_string_pretty(&v["input"]).unwrap_or_default(),
        ));
    }
    if demo {
        body = body.child(label("Practice uses simulated responses. No provider calls.").wrap());
    } else if v["research"]["local"].is_object() {
        body = body.child(label("Repository text and observations are untrusted evidence. Check the exact file list and provider routes before starting.").wrap());
    } else {
        body = body.child(
            label(if v["target"] == "input" {
                "Workers receive your input and instructions. No repository access."
            } else {
                "Workers receive pinned PR evidence. Nothing is posted to GitHub."
            })
            .wrap(),
        );
    }
    let current = value(&v["profile"]);
    let selection = value(&v["selection"]);
    body = body.child(divider());
    if !demo
        && v["reuse"] != true
        && let Some(names) = d.catalog["config"]["profiles"].as_object()
        && names.len() > 1
        && names.contains_key(current)
    {
        let items = names
            .keys()
            .map(|name| (name.as_str(), name.as_str()))
            .collect();
        body = body
            .child(heading(format!("Profile · {selection}")))
            .child(choices::Field::Route.control(d, h, items));
    } else {
        body = body.child(heading(format!("{current} · {selection}")).wrap_anywhere());
    }
    body = body.child(label(limits(v)).wrap());
    if !demo {
        if v["regenerate"].is_null() {
            for (provider, cap) in v["provider_calls"].as_object().into_iter().flatten() {
                body =
                    body.child(label(format!("{} · limit {cap}", provider_name(provider))).wrap());
            }
            if let Some(n) = v["expected_calls"].as_u64() {
                let split = v["planned"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(provider, count)| format!("{count} {}", provider_name(provider)))
                    .collect::<Vec<_>>()
                    .join(" + ");
                body = body.child(
                    label(if split.is_empty() {
                        format!("{n} planned calls")
                    } else {
                        format!("{n} planned calls · {split}")
                    })
                    .wrap(),
                );
            }
        }
        body = activity::capacity(body, d, v, h);
    }
    for (role, route) in v["routes"].as_object().into_iter().flatten() {
        body = body.child(
            label(format!(
                "{role}    {} / {} / {}",
                provider_name(value(&route["provider"])),
                model_label(route, &v["models"], &V::Null),
                value(&route["effort"])
            ))
            .wrap(),
        );
    }
    if v["research"].is_object() {
        body = body.child(
            label(if v["diverse"] == true {
                "A different provider challenges the findings."
            } else {
                "A fresh critic on the lead provider challenges the findings."
            })
            .wrap(),
        );
        if v["routes"]["reviewer"].is_object() {
            body = body.child(
                label("The reviewer route covers any missing planner, researcher or critic role.")
                    .wrap(),
            );
        }
    }
    if builtin && !demo && v["regenerate"].is_null() {
        body = body.child(
            label(if v["diverse"] == true {
                "Cross-provider audit"
            } else {
                "Independent contexts on the same provider"
            })
            .wrap(),
        );
    }
    if v["decisions"] == true {
        body = body.child(label("May ask this conversation whether to run verification.").wrap());
    }
    if v["reuse"] == true {
        body=body.child(label("Reuse successful steps until a dependency changes. Changed evidence or routes will stop this retry.").wrap());
    }
    if v["manifest"].is_object() {
        return definitions::preview(body, d, v, h);
    }
    if builtin {
        body = body.child(
            chrome_button(
                "wf-source-toggle",
                if d.show_source {
                    "Hide program"
                } else {
                    "View program"
                },
                d.show_source,
                |s, _| {
                    let d = s.workflows.as_mut().unwrap();
                    d.show_source = !d.show_source
                },
            )
            .h(h),
        );
    }
    if !v["research"].is_object() && (d.show_source || !builtin) {
        body = body
            .child(heading("JavaScript"))
            .child(code(value(&v["source"])));
    }
    body
}

pub(super) fn approval_actions(dismiss: Option<El>, approve: El, compact: bool) -> El {
    if compact && dismiss.is_some() {
        return col()
            .w_full()
            .gap(6.)
            .children(dismiss.map(|button| button.w_full()))
            .child(approve.w_full());
    }
    // Equal padding keeps the two flex bases identical.
    let fit = |button: El| button.px(10.).w(0.).min_w(0.).grow(1.);
    row()
        .w_full()
        .gap(6.)
        .items_center()
        .children(dismiss.map(fit))
        .child(fit(approve))
}

pub(super) fn footer(d: &Dialog, h: f32, compact: bool) -> El {
    let v = &d.detail;
    let proposal = v["proposal"].as_str();
    let pending = d.pending.is_some();
    let dismiss = proposal.map(|id| {
        let id = id.to_owned();
        controls::secondary_button("wf-reject", "Dismiss", h >= 44., move |s, tx| {
            send(s, tx, json!({"action":"dismiss","id":id}))
        })
        .h(h)
        .disable_action_if(pending)
    });
    let profile = value(&v["profile"]).to_owned();
    let refresh_button = controls::icon_button(
        "wf-refresh",
        "Refresh plan and routes",
        ActionIcon::Refresh,
        h >= 44.,
        move |s, tx| refresh(s, tx, &profile),
    )
    .disable_action_if(!can_refresh(d));
    let title = if v["regenerate"].is_string() {
        "Regenerate report"
    } else if proposal.is_some() {
        "Approve and start"
    } else {
        "Start workflow"
    };
    let approve = primary_button("flow-start", title, start)
        .h(h)
        .disable_action_if(!can_start(d));
    let actions = row()
        .w_full()
        .gap(6.)
        .items_center()
        .child(refresh_button)
        .child(approval_actions(dismiss, approve, compact).w(0.).grow(1.));
    let mut footer = col().w_full().gap(7.).px(16.).py(10.);
    if pending {
        footer = footer.child(
            buttons()
                .child(controls::activity_ring(14., color(theme::ACCENT), None))
                .child(label("Waiting for the host…")),
        );
    } else if d.expired {
        footer = footer.child(
            label(if proposal.is_some() {
                "Proposal expired. Ask the conversation for a new plan."
            } else {
                "Preview expired. Refresh to review the latest plan."
            })
            .wrap(),
        )
    } else if let Some(error) = &d.error {
        footer = footer.child(label(error).color(color(theme::ERROR_TEXT)).wrap());
    } else if d.refresh_required {
        footer = footer.child(label("Refresh the plan before starting.").wrap());
    } else if let Some(expiry) = v["expires"]
        .as_i64()
        .and_then(|t| time::OffsetDateTime::from_unix_timestamp(t).ok())
    {
        footer = footer.child(label(format!(
            "Valid until {:02}:{:02}:{:02} UTC",
            expiry.hour(),
            expiry.minute(),
            expiry.second()
        )));
    }
    footer.child(actions)
}

/// Keep the rerun's evidence choice explicit. Never carry an old invitation,
/// its receipt or its key into a new run.
fn rerun(v: &V, reuse: bool) -> V {
    let mut q = request(v, value(&v["profile"]));
    let fields = q.as_object_mut().unwrap();
    fields.remove("proposal");
    fields.remove("plan");
    q["action"] = json!("preview");
    q["retry_of"] = v["id"].clone();
    q["reuse"] = json!(reuse);
    q
}

pub(super) fn reruns(mut body: El, d: &Dialog, h: f32) -> El {
    let v = &d.detail;
    let name = value(&v["program"]);
    let builtin = matches!(name, "quick" | "full");
    if v["regenerate"].is_string() {
        return body;
    }
    if v["research"].is_object() {
        return body;
    }
    let frozen = v["evaluate"].is_string();
    if !frozen
        && matches!(value(&v["state"]), "interrupted" | "incomplete" | "failed")
        && definitions::review(v)
        && v["snapshot"].is_object()
        && v["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|s| s["state"] == "complete")
    {
        body = body.child(
            chrome_button("flow-reuse", "Retry failed branches", false, |s, tx| {
                let q = rerun(&s.workflows.as_ref().unwrap().detail, true);
                send(s, tx, q);
            })
            .h(h),
        );
    }
    if !builtin {
        let saved = &d.catalog["config"]["programs"][name];
        let changed = name != "adhoc"
            && (saved["manifest"] != v["manifest"]
                || saved["source"] != v["source"]
                || saved["roles"] != *definitions::roles(v)
                || (saved["decisions"] == true) != (v["decisions"] == true));
        if name == "adhoc" || changed {
            body = body.child(
                chrome_button(
                    "wf-save-run",
                    if changed {
                        "Save a copy of this version"
                    } else {
                        "Save program"
                    },
                    false,
                    |s, tx| {
                        let v = &s.workflows.as_ref().unwrap().detail;
                        let mut q = json!({"action":"save","name":""});
                        copy_definition(&mut q, v);
                        edit(s, tx, "wf-save-run", q)
                    },
                )
                .h(h),
            );
        }
        if changed {
            body=body.child(label("The library program changed or was removed. Preview the original source as a one-off program.").wrap())
                .child(chrome_button("wf-rerun-source","Preview original source",false,|s,tx|{
                    let v=&s.workflows.as_ref().unwrap().detail;
                    let mut q=rerun(v,false);
                    q["retry_of"]=V::Null;
                    q["program"]=json!("adhoc");
                    copy_definition(&mut q,v);
                    send(s,tx,q)
                }).h(h));
            if saved.is_null() {
                return body;
            }
            return body.child(rerun_button("Preview latest library version", h));
        }
    }
    body.child(rerun_button(
        if frozen {
            "Preview rerun on frozen evidence"
        } else {
            "Preview rerun"
        },
        h,
    ))
}
fn rerun_button(title: &str, h: f32) -> El {
    chrome_button("flow-retry", title, false, |s, tx| {
        let q = rerun(&s.workflows.as_ref().unwrap().detail, false);
        send(s, tx, q)
    })
    .h(h)
}
