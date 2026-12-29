use super::*;

// Summarize known result shapes once on receipt. Unknown/custom outputs stay
// available verbatim, including fields not covered by the summary.
pub(super) fn highlights(text: &str) -> Vec<(String, String)> {
    let Ok(value) = serde_json::from_str::<V>(text) else {
        return vec![];
    };
    let mut rows = Vec::new();
    let audit = value.get("audited").unwrap_or(&value);
    for (title, key) in [
        ("Slice", "slices"),
        ("Disputed", "contested"),
        ("Finding", "findings"),
        ("Missed", "missed"),
    ] {
        let items = if key == "slices" {
            &value[key]
        } else {
            &audit[key]
        };
        for item in items.as_array().into_iter().flatten().take(12) {
            let detail = [
                "title",
                "behavior",
                "body",
                "reason",
                "verificationMode",
                "resolution",
            ]
            .iter()
            .filter_map(|k| item[*k].as_str())
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
            if detail.is_empty() {
                continue;
            }
            let suffix = ["tier", "path", "file", "line"]
                .iter()
                .filter_map(|k| match &item[*k] {
                    V::String(s) => Some(s.clone()),
                    V::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" · ");
            let label = if suffix.is_empty() {
                title.to_string()
            } else {
                format!("{title} · {suffix}")
            };
            rows.push((label, detail));
        }
    }
    for (name, key) in [
        ("Command", "command"),
        ("Outcome", "status"),
        ("Output", "output"),
        ("Failure", "error"),
        ("Next action", "humanAction"),
    ] {
        if let Some(v) = value[key].as_str().filter(|v| !v.is_empty()) {
            rows.push((name.into(), v.into()));
        }
    }
    rows
}
fn field(body: El, name: &str, value: &str) -> El {
    if value.is_empty() {
        return body;
    }
    body.child(
        col()
            .key(format!("trail-field-{name}"))
            .w_full()
            .gap(2.)
            .child(label(name))
            .child(
                text(value)
                    .font(font(14., 400.))
                    .color(color(theme::TEXT))
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true),
            ),
    )
}
fn links(mut body: El, s: &State, host: &str, r: &Run, n: Option<&Node>, touch: bool) -> El {
    let h = if touch { 44. } else { 32. };
    if let Some(node) = n.filter(|n| !n.child.is_empty()) {
        let child = Address {
            host: host.into(),
            id: node.child.clone(),
        };
        body = body.child(
            chrome_button("trail-child", "Open child feature", false, move |s, tx| {
                s.trails.select(child.clone(), true);
                s.trails.pane(Pane::Execution, tx);
            })
            .h(h),
        );
    }
    if !r.parent.is_empty() {
        let parent = Address {
            host: host.into(),
            id: r.parent.clone(),
        };
        body = body.child(
            chrome_button("trail-parent", "Open parent trail", false, move |s, tx| {
                let t = &mut s.trails;
                if t.history.last().and_then(|l| l.address.as_ref()) == Some(&parent) {
                    let location = t.history.pop().unwrap();
                    t.load(location);
                } else {
                    t.select(parent.clone(), false);
                }
                t.pane(Pane::Execution, tx);
            })
            .h(h),
        );
    }
    if !r.owner.is_empty() {
        let id = collie::server_id::qualify(host, &r.owner);
        if let Some(agent) = s
            .attention
            .agents
            .iter()
            .find(|a| a.id == id && a.archived_at.is_none())
        {
            let target = agent.target.clone();
            body = body.child(
                chrome_button("trail-origin", "Open conversation", false, move |s, tx| {
                    s.show_task(&target, tx)
                })
                .h(h),
            );
        } else {
            body = body.child(label("Originating conversation unavailable").wrap());
        }
    }
    if !r.epic.is_empty() {
        let epic = r.epic.clone();
        if s.epic.worker.as_ref().is_some_and(|w| w.server() == host) {
            body = body.child(
                chrome_button("trail-epic", "Open Epic", false, move |s, tx| {
                    s.show_epic_at(&epic, tx)
                })
                .h(h),
            );
        } else {
            body = body.child(label("Connect Epic to this host to open the story graph.").wrap());
        }
    }
    let local = !r.review.is_empty();
    if local || r.kind == "review" && r.title.contains('#') {
        if !s
            .review
            .worker
            .as_ref()
            .is_some_and(|w| w.primary_server() == host)
        {
            body = body.child(label("Connect Review to the host that owns this run.").wrap());
        } else if local {
            if !r.base.is_empty() && !r.head.is_empty() {
                let range = collie::review::PinnedRange {
                    base: r.base.clone(),
                    head: r.head.clone(),
                };
                let slug = r.review.clone();
                body = body.child(
                    chrome_button("trail-local", "Open local review", false, move |s, tx| {
                        s.open_epic_local_review(slug.clone(), Some(range.clone()), tx)
                    })
                    .h(h),
                );
            } else {
                body = body.child(label("Pinned comparison unavailable").wrap());
            }
        } else {
            let key = r.title.clone();
            body = body.child(
                chrome_button("trail-pr", "Open current PR", false, move |s, tx| {
                    s.open_review_pr(key.clone(), tx)
                })
                .h(h),
            );
        }
    }
    body
}
pub(super) fn view(s: &State, touch: bool) -> El {
    let t = &s.trails;
    let mut body = scroll("trail-inspector")
        .on_scroll_offset(t.location.details.observe())
        .focusable(true)
        .label("Step details")
        .padding(13.)
        .gap(11.);
    let pane = col()
        .key("trail-details-pane")
        .h_full()
        .min_h(0.)
        .child(
            bar()
                .h(if touch { 56. } else { 44. })
                .child(heading("Details")),
        )
        .child(divider());
    let (Some(trace), Some(a)) = (&t.trace, &t.location.address) else {
        return pane.child(body.child(label("Select an execution step.").wrap()));
    };
    let r = &trace.run;
    let node = t.focus();
    if let Some(n) = node {
        body = body
            .child(
                text(&n.title)
                    .font(font(17., 600.))
                    .color(color(theme::TEXT))
                    .wrap(),
            )
            .child(
                label(format!("{} · {}", n.kind, n.state))
                    .color(color(ink(&n.state)))
                    .wrap(),
            );
        if let Some(secs) = n.elapsed(crate::ui::unix_time() as i64) {
            body = field(body, "Elapsed", &elapsed(secs));
        }
        if let Some(number) = n.attempt {
            body = field(body, "Attempt", &number.to_string());
        }
        for (name, value) in [
            ("Stage", &n.stage),
            ("Slice", &n.slice),
            ("Role", &n.role),
            (
                "Route",
                &[n.provider.as_str(), n.model.as_str(), n.effort.as_str()]
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
            ("Fallback", &n.fallback),
            ("Result", &n.summary),
        ] {
            body = field(body, name, value);
        }
        let tokens = [("in", n.input), ("out", n.output)]
            .into_iter()
            .filter_map(|(name, count)| count.map(|v| format!("{v} {name}")))
            .collect::<Vec<_>>()
            .join(" · ");
        body = field(body, "Tokens", &tokens);
        if n.kind == "decision"
            && let Some(rev) = n.revision
        {
            body = field(body, "Decision revision", &rev.to_string());
        }
        body = field(body, "Blocked by", &n.blocked_by.join(", "));
        if n.evidence {
            if let Some(e) = &t.evidence.error {
                body = body.child(error(e));
            }
            if let Some(value) = &t.body {
                body = body.child(
                    chrome_button("trail-collapse", "Hide evidence", false, |s, _| {
                        s.trails.reset_node(s.trails.location.node.clone())
                    })
                    .h(if touch { 44. } else { 32. }),
                );
                if !t.highlights.is_empty() {
                    for (i, (title, detail)) in t.highlights.iter().enumerate() {
                        body = body.child(
                            col()
                                .key(format!("trail-result-{i}"))
                                .gap(3.)
                                .w_full()
                                .child(label(title).wrap_anywhere())
                                .child(
                                    text(detail)
                                        .font(font(14., 400.))
                                        .color(color(theme::TEXT))
                                        .wrap_anywhere()
                                        .selectable(true),
                                ),
                        );
                    }
                    body = body.child(controls::settings_disclosure(
                        "trail-raw",
                        "Raw evidence",
                        t.raw,
                        if touch { 44. } else { 32. },
                        |s, _| s.trails.raw = !s.trails.raw,
                    ));
                }
                if t.highlights.is_empty() || t.raw {
                    body = field(body, "Evidence", value);
                }
            } else if t.evidence.loading() {
                body = body.child(label("Loading evidence…"));
            } else {
                body = body.child(
                    chrome_button("trail-evidence", "Open evidence", false, feed::evidence)
                        .h(if touch { 44. } else { 32. }),
                );
            }
        }
    } else if t.location.node.is_some() {
        body=body.child(label("Selected step is outside this page. Use earlier steps or return to live execution.").wrap());
    }
    body = body.child(divider()).child(heading("Run"));
    body = field(body, "Target", &r.title);
    if r.replay {
        body = body.child(label("Replay · Draft delivery disabled").wrap());
    }
    body = field(body, "Review", &r.findings);
    body = field(body, "Disabled stages", &r.disabled.join(", "));
    body = field(body, "Planned slices", &r.planned.join("\n"));
    body = field(
        body,
        "Host",
        crate::servers::name(s, &a.host).unwrap_or(&a.host),
    );
    if let Some(rev) = r.revision {
        body = field(body, "Run revision", &rev.to_string());
    }
    if node.is_none_or(|n| n.summary != r.summary && n.title != r.summary) {
        body = field(body, "Status", &r.summary);
    }
    body = links(body, s, &a.host, r, node, touch);
    for (name, value) in [
        ("Profile", &r.profile),
        ("Repository", &r.repo),
        ("Story", &r.story),
        ("Base", &r.base),
        ("Head", &r.head),
        ("Run ID", &r.id),
    ] {
        body = field(body, name, value);
    }
    if let Some(calls) = r.calls {
        body = field(body, "Model calls", &calls.to_string());
    }
    pane.child(body)
}
