use super::*;
pub(super) fn render(mut body: El, d: &Dialog, h: f32) -> El {
    let v = &d.detail;
    let steps = v["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
    if let Some(e) = v["error"].as_str()
        && !(e == "Program failed or exceeded VM limits"
            && steps.iter().any(|step| step["state"] == "failed"))
    {
        body = body.child(label(e).wrap())
    }
    if v["stale"] == true {
        body = body.child(heading("PR changed or freshness unknown"))
    }
    for gap in v["snapshot"]["gaps"].as_array().into_iter().flatten() {
        body = body.child(label(value(gap)).wrap())
    }
    if v["regenerate"].is_string() {
        if let Some(summary) = v["summary"].as_str() {
            body = body.child(label(summary).wrap());
        }
        return body;
    }
    if v["research"].is_object() {
        body = research::settings(body, d, h, false);
        if busy(v) {
            return research::progress(body, &v["progress"], d.run_time());
        }
        body = research::actions(body, d, h);
        return research::output(body, &v["report"], true, h);
    } else if !definitions::review(v) {
        if let Some(out) = v.get("report") {
            body = body
                .child(heading("Program output"))
                .child(code(&serde_json::to_string_pretty(out).unwrap()));
        }
    } else if !v["report"].is_null() {
        let report = &v["report"];
        let a = report.get("audited").unwrap_or(report);
        body = body
            .child(divider())
            .child(heading(value(&a["posture"])))
            .child(label(value(&a["summary"])).wrap());
        if a["escalate"] == true {
            body = body.child(heading("Detailed review recommended"))
        }
        for (group, title) in [
            ("findings", "Finding"),
            ("contested", "Contested"),
            ("missed", "Auditor only"),
        ] {
            for (index, f) in a[group].as_array().into_iter().flatten().enumerate() {
                let before = value(&f["original_tier"]);
                let after = value(&f["tier"]);
                let tier = if !before.is_empty() && before != after {
                    format!("{before} → {after}")
                } else {
                    after.to_owned()
                };
                body = body
                    .child(heading(format!(
                        "{title} · {} · {}:{}",
                        tier,
                        value(&f["path"]),
                        f["line"]
                    )))
                    .child(label(value(&f["body"])).wrap())
                    .child(label(value(&f["evidence"])).wrap())
                    .children(
                        f["audit"]["evidence"]
                            .as_str()
                            .map(|reason| label(format!("Audit · {reason}")).wrap()),
                    )
                    .children(alignment(f).map(|text| label(text).wrap()))
                    .children(placement(f).map(|text| label(text).wrap()));
                if let Some(context) = f["context"].as_str() {
                    let key = format!("flow-location-{group}-{index}");
                    let active = d.anchor.as_ref() == Some(&key);
                    let id = key.clone();
                    body = body.child(
                        chrome_button(&key, "Pinned lines", active, move |s, _| {
                            s.workflows.as_mut().unwrap().anchor = (!active).then(|| id.clone())
                        })
                        .h(h),
                    );
                    if active {
                        body = body.child(code(context))
                    }
                }
            }
        }
        if let Some(summary) = report["overview"]["summary"].as_str() {
            body = body.child(heading("Overview")).child(label(summary).wrap())
        }
        if a["summary"].is_null() {
            body = body.child(label(serde_json::to_string_pretty(report).unwrap()).wrap())
        }
        if let Some(patch) = v["patch"].as_str() {
            body = body.child(label(patch).wrap())
        }
    }
    for (name, artifact) in v["artifacts"].as_object().into_iter().flatten() {
        body = body
            .child(heading(name))
            .child(label(artifact.to_string()).wrap())
    }
    body
}

/// Where a finding posts. Only one on an added line posts inline.
fn placement(f: &V) -> Option<String> {
    let placed = &f["placement"];
    if f["context"].is_string() {
        (placed["state"] == "moved").then(|| {
            format!(
                "Moved to this changed line from {}:{}",
                value(&placed["from"]["path"]),
                placed["from"]["line"]
            )
        })
    } else if placed["state"] == "outside" {
        Some("Outside the diff · posts in the review body".to_owned())
    } else {
        Some("Not on a changed line · posts in the review body".to_owned())
    }
}

/// How the reviewer and auditor settled a disputed finding.
fn alignment(f: &V) -> Option<String> {
    let outcome = f["alignment"]["outcome"].as_str()?;
    let settled = match outcome {
        "restore" => "Restored · reviewer and auditor agree",
        "strike" => "Struck · reviewer and auditor agree",
        "accepted" => "Raised by the auditor · reviewer agrees",
        "rejected" => "Withdrawn · reviewer and auditor agree",
        _ if f["alignment"]["reviewer"]["stance"].is_null() => {
            "Unresolved · the reviewer gave no valid position"
        }
        _ if f["alignment"]["auditor"].is_null() => "Unresolved · the auditor did not rule",
        _ => "Unresolved · reviewer and auditor disagree",
    };
    Some(if f["resolved_by"] == "user" {
        format!("Your decision · {}", value(&f["resolution"]))
    } else {
        settled.to_owned()
    })
}

pub(super) fn usage(mut body: El, v: &V, end: u64) -> El {
    let mut totals = std::collections::BTreeMap::new();
    let mut active = 0;
    let mut queued = 0;
    let mut reused = 0;
    for step in v["steps"].as_array().into_iter().flatten() {
        if step["reused"] == true {
            reused += 1;
            continue;
        }
        if step["state"] == "queued" {
            queued += 1;
            continue;
        }
        if step["started"].is_null() {
            continue;
        }
        if step["state"] == "running" {
            active += 1;
        }
        let route = step
            .get("route")
            .unwrap_or(&v["routes"][value(&step["role"])]);
        let group = totals
            .entry((value(&route["provider"]), value(&route["model"])))
            .or_insert((0, 0u64, 0u64, 0));
        group.0 += 1;
        if let (Some(input), Some(output)) = (
            step["usage"]["input"].as_u64(),
            step["usage"]["output"].as_u64(),
        ) {
            group.1 = group.1.saturating_add(input);
            group.2 = group.2.saturating_add(output);
        } else {
            group.3 += 1;
        }
    }
    if let Some(start) = v["started"].as_u64() {
        let elapsed = end.saturating_sub(start);
        let elapsed_time = if elapsed < 60 {
            format!("{elapsed}s")
        } else {
            format!("{}m {:02}s", elapsed / 60, elapsed % 60)
        };
        let state = if busy(v) {
            format!(" · {active} active · {queued} queued")
        } else if reused > 0 {
            format!(" · {reused} reused")
        } else {
            String::new()
        };
        body =
            body.child(heading(format!("Execution · {elapsed_time}{state}")).key("flow-execution"));
        if busy(v) && v["fixture"] != true {
            let started: usize = totals.values().map(|g| g.0).sum();
            body = body.child(
                label(format!(
                    "{started} of {} calls started · {reused} reused",
                    v["calls"]
                ))
                .key("flow-started-count")
                .wrap(),
            );
        }
    }
    if v["fixture"] != true {
        for ((provider, model), (calls, input, output, unknown)) in totals {
            let usage = if calls == unknown {
                "Usage unknown".into()
            } else {
                format!(
                    "{input} in · {output} out{}",
                    if unknown > 0 { " · partial" } else { "" }
                )
            };
            let unit = if calls == 1 { "call" } else { "calls" };
            body = body.child(
                label(format!(
                    "{} / {model} · {calls} {unit} · {usage}",
                    provider_name(provider)
                ))
                .key(format!("flow-usage-{provider}-{model}"))
                .wrap(),
            )
        }
    }
    body
}
