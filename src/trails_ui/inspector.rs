use super::*;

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
                    .font(if matches!(name, "Base" | "Head" | "Repository") {
                        crate::ui::mono()
                    } else {
                        font(14., 400.)
                    })
                    .color(color(theme::TEXT))
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true),
            ),
    )
}
fn review_host(s: &State) -> Option<&str> {
    s.review.worker.as_ref().map(|w| w.primary_server())
}

fn connection(s: &State, workspace: &str, host: &str, primary: Option<&str>) -> El {
    let message = match primary {
        Some(id) => format!(
            "{workspace} uses {}. To open this run there, make {} primary.",
            crate::servers::name(s, id).unwrap_or(id),
            crate::servers::name(s, host).unwrap_or(host)
        ),
        None => format!("{workspace} is unavailable. Check the primary server connection."),
    };
    col()
        .key(format!("trail-{workspace}-connection"))
        .w_full()
        .gap(6.)
        .child(label(message).wrap_anywhere())
        .child(
            row().child(crate::connection_ui::manage_servers_button(&format!(
                "trail-{workspace}-servers"
            ))),
        )
}

fn links(mut body: El, s: &State, host: &str, r: &Run, touch: bool) -> El {
    let h = if touch { 44. } else { 32. };
    if !r.parent.is_empty() {
        let parent = Address {
            host: host.into(),
            id: r.parent.clone(),
        };
        body = body.child(controls::settings_link(
            "trail-parent",
            "Open parent trail",
            "",
            h,
            move |s, tx| {
                let t = &mut s.trails;
                if t.history.last().and_then(|l| l.address.as_ref()) == Some(&parent) {
                    let location = t.history.pop().unwrap();
                    t.load(location);
                } else {
                    t.select(parent.clone(), false);
                }
                t.pane(Pane::Execution, tx);
            },
        ));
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
            body = body.child(controls::settings_link(
                "trail-origin",
                "Open conversation",
                "",
                h,
                move |s, tx| s.show_task(&target, tx),
            ));
        } else {
            body = body.child(label("Originating conversation unavailable").wrap());
        }
    }
    if !r.epic.is_empty() {
        let epic = r.epic.clone();
        let source = if r.kind == "epic" {
            r.id.clone()
        } else {
            r.epic_source.clone()
        };
        let story = s
            .trails
            .focus()
            .filter(|n| r.kind == "epic" && n.kind == "story" && !n.story.is_empty())
            .map(|n| n.story.clone())
            .or_else(|| (!r.story.is_empty()).then(|| r.story.clone()));
        let exact = r.junction;
        let primary = s.epic.worker.as_ref().map(|w| w.server());
        if primary == Some(host) {
            let host = host.to_owned();
            body = body.child(controls::settings_link(
                "trail-epic",
                "Open Epic",
                "",
                h,
                move |s, tx| {
                    if s.epic.worker.as_ref().is_some_and(|w| w.server() == host) {
                        if exact && source.starts_with("epic-") {
                            s.show_epic_source(&epic, &source, story.clone(), tx)
                        } else {
                            s.show_epic_at(&epic, tx)
                        }
                    }
                },
            ));
        } else {
            body = body.child(connection(s, "Epic", host, primary));
        }
    }
    let local = !r.review.is_empty();
    if local && (r.base.is_empty() || r.head.is_empty()) {
        return body.child(label("Pinned comparison unavailable").wrap());
    }
    if local || r.kind == "review" && r.title.contains('#') {
        if review_host(s) != Some(host) {
            return body.child(connection(s, "Review", host, review_host(s)));
        }
        let host = host.to_owned();
        if local {
            let range = collie::review::PinnedRange {
                base: r.base.clone(),
                head: r.head.clone(),
            };
            let slug = r.review.clone();
            body = body.child(controls::settings_link(
                "trail-local",
                "Open local review",
                "",
                h,
                move |s, tx| {
                    if review_host(s) == Some(&host) {
                        s.open_epic_local_review(slug.clone(), Some(range.clone()), tx);
                    }
                },
            ));
        } else {
            let key = r.title.clone();
            body = body.child(controls::settings_link(
                "trail-pr",
                "Open current PR",
                "",
                h,
                move |s, tx| {
                    if review_host(s) == Some(&host) {
                        s.open_review_pr(key.clone(), tx);
                    }
                },
            ));
        }
    }
    body
}
pub(super) fn view(s: &State, touch: bool) -> El {
    let t = &s.trails;
    let saved = t.location.details.offset();
    let mut body = scroll("trail-inspector")
        .on_mount(move |_: &mut State, tx| {
            if saved > 0. {
                tx.scroll_to_instant("trail-inspector", 0., saved);
            }
        })
        .on_scroll_offset(t.location.details.observe())
        .focusable(true)
        .label("Step details")
        .padding(13.)
        .gap(11.);
    let pane = col()
        .key("trail-details-pane")
        .on_focus_within_change(track_focus(Pane::Details))
        .h_full()
        .min_h(0.)
        .child(if t.layout.get() == Layout::Single && t.trace.is_some() {
            graph::run_header(t, bar(), touch, None)
        } else if t.layout.get() == Layout::Single
            && let Some(host) = feedback::missing_host(t)
        {
            bar()
                .h(if touch { 56. } else { 44. })
                .child(feedback::device(s, host))
        } else {
            pane_header(touch).px(13.).child(heading("Details"))
        })
        .child(divider().key("trail-details-rule"));
    let (Some(trace), Some(a)) = (&t.trace, &t.location.address) else {
        return pane.child(feedback::missing_trace(s, touch, true));
    };
    let r = &trace.run;
    let height = if touch { 44. } else { 32. };
    if r.kind == "research" && matches!(r.state.as_str(), "queued" | "running") {
        body = crate::workflows_ui::research::progress(body, &r.progress, crate::ui::unix_time());
    }
    if r.kind == "research" && r.state != "running" && r.state != "queued" {
        let address = a.clone();
        body = body.child(controls::settings_link(
            "research-open",
            "Research report and actions",
            "",
            height,
            move |s, tx| {
                crate::workflows_ui::run_actions(s, tx, &address.host, &address.id);
            },
        ));
    }
    if r.engineering_edition > 0 {
        let edition = r.engineering_edition;
        let primary = s.server_worker.as_ref().map(|w| w.primary_server());
        if primary == Some(a.host.as_str()) {
            body = body.child(controls::settings_link(
                "trail-engineering", "Open engineering brief", "", height, move |s, tx| {
                    s.show_today(tx);
                    crate::today_ui::open_engineering_edition(s, tx, edition);
                },
            ));
        } else {
            body = body.child(connection(s, "Today", &a.host, primary));
        }
    }
    if !r.original_review.is_empty() {
        let host = a.host.clone();
        let source = r.original_review.clone();
        body = body.child(controls::settings_link(
            "trail-original",
            "Open original review",
            "",
            height,
            move |s, tx| {
                open_reference(s, tx, &host, &source, Some("report".into()));
            },
        ));
    }
    let node = t.focus();
    if let Some(n) = node {
        let (state, status) =
            if n.state == "running" && labels::phase(&n.child_state) == labels::Phase::Finished {
                ("waiting", "Awaiting Epic reconciliation")
            } else {
                (n.state.as_str(), labels::name(&n.state))
            };
        body = body
            .child(
                text(labels::step_title(n))
                    .font(font(17., 600.))
                    .color(color(theme::TEXT))
                    .wrap_anywhere()
                    .selectable(true),
            )
            .child(
                labels::status_label(
                    state,
                    &labels::pair(labels::name(&n.kind), status),
                    labels::Emphasis::Normal,
                )
                .wrap(),
            );
        if trace.has_report && n.key == "report" {
            body = body.child(
                row()
                    .w_full()
                    .items_center()
                    .gap(4.)
                    .child(
                        controls::settings_link(
                            "trail-report-html",
                            "overview.html",
                            "HTML",
                            height,
                            open_report,
                        )
                        .w(0.)
                        .grow(1.),
                    )
                    .child(controls::icon_button(
                        "trail-copy-report",
                        "Copy report link",
                        ActionIcon::Copy,
                        touch,
                        |s, tx| report_action(s, tx, true),
                    )),
            );
        }
        if n.key == "report" && !r.report_history.is_empty() {
            body = body
                .child(divider())
                .child(heading("Report history").key("trail-report-history"));
            for attempt in &r.report_history {
                let host = a.host.clone();
                let id = attempt.id.clone();
                let stamp = time::OffsetDateTime::from_unix_timestamp(attempt.created)
                    .ok()
                    .map(|utc| {
                        let local = utc.to_offset(
                            time::UtcOffset::local_offset_at(utc).unwrap_or(time::UtcOffset::UTC),
                        );
                        format!(
                            "{} {:02} · {:02}:{:02}",
                            &local.month().to_string()[..3],
                            local.day(),
                            local.hour(),
                            local.minute()
                        )
                    })
                    .unwrap_or_default();
                let title = match attempt.state.as_str() {
                    "complete" => "Updated report",
                    "original" => "Original report",
                    "running" => "Regenerating",
                    other => labels::name(other),
                };
                let version = matches!(attempt.state.as_str(), "complete" | "original");
                body = body.child(controls::settings_link(
                    &format!("trail-history-{id}"),
                    title,
                    &stamp,
                    height,
                    move |s, tx| {
                        if version {
                            report_version(s, tx, &host, &id, false);
                        } else {
                            s.trails.select(
                                Address {
                                    host: host.clone(),
                                    id: id.clone(),
                                },
                                true,
                            );
                            s.trails.pane(Pane::Execution, tx);
                        }
                    },
                ));
                if !attempt.error.is_empty() {
                    body = body.child(label(&attempt.error).wrap_anywhere().selectable(true));
                }
            }
        }
        if !n.child_state.is_empty() && (n.state != n.child_state || !n.child_stage.is_empty()) {
            let child = labels::status(&n.child_state, &n.child_stage);
            body = field(body, "Child Trail", &labels::pair(&child, &n.outcome));
        }
        if let Some(inputs) = &n.dependencies {
            body = field(
                body,
                "Inputs",
                &inputs
                    .iter()
                    .map(|key| {
                        trace
                            .nodes
                            .iter()
                            .find(|n| &n.key == key)
                            .map(labels::step_title)
                            .unwrap_or_else(|| key.clone())
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        body = field(body, "Result", &n.summary);
        body = field(body, "Blocked by", &n.blocked_by.join(", "));
        if !n.child.is_empty() {
            let child = Address {
                host: a.host.clone(),
                id: n.child.clone(),
            };
            body = body.child(controls::settings_link(
                "trail-child",
                "Focus child Trail",
                "",
                height,
                move |s, tx| {
                    s.trails.select(child.clone(), true);
                    s.trails.pane(Pane::Execution, tx);
                },
            ));
        }
        if n.evidence {
            body = evidence::view(body, t, height);
        }
    } else if t.location.node.is_some() {
        body=body.child(label("Selected step is outside this page. Use earlier steps or return to live execution.").wrap());
    }
    body = body
        .child(divider().key("trail-run-rule"))
        .child(heading("Run").key("trail-run-heading"));
    if trace.has_report
        && t.layout.get() == Layout::Single
        && node.is_none_or(|n| n.key != "report")
    {
        body = body.child(controls::settings_link(
            "trail-open-report",
            "Open report",
            "",
            height,
            open_report,
        ));
    }
    for (i, id) in r.waiting_children.iter().take(8).enumerate() {
        let target = Address {
            host: a.host.clone(),
            id: id.clone(),
        };
        let caption = trace
            .nodes
            .iter()
            .find(|node| &node.child == id)
            .map(|node| node.title.as_str())
            .or_else(|| {
                t.feeds
                    .get(&a.host)?
                    .runs
                    .iter()
                    .find(|run| &run.id == id)
                    .map(|run| run.title.as_str())
            })
            .filter(|title| !title.is_empty())
            .unwrap_or(id);
        body = body.child(controls::settings_link(
            &format!("trail-waiting-child-{i}"),
            "Decision",
            caption,
            height,
            move |s, tx| {
                s.trails.select(target.clone(), true);
                s.trails.pane(Pane::Execution, tx);
            },
        ));
    }
    if r.waiting_children.len() > 8 {
        body = body.child(label("More decisions in Needs you").wrap());
    }
    if r.history_available && !t.location.checkpoints {
        let address = a.clone();
        body = body.child(controls::settings_link(
            "trail-checkpoints",
            "Execution history",
            "",
            height,
            move |s, tx| {
                s.trails.select(address.clone(), true);
                s.trails.location.checkpoints = true;
                s.trails.pane(Pane::Execution, tx);
            },
        ));
    }
    body = field(body, "Target", &r.title);
    if r.replay {
        body = body.child(label("Replay · Draft delivery disabled").wrap());
    }
    body = field(body, "Review", &r.findings);
    body = field(body, "Outcome", &r.outcomes.join("\n"));
    body = field(body, "Disabled stages", &r.disabled.join(", "));
    if r.planned.len() != 1 || r.planned[0] != r.title {
        body = field(body, "Planned slices", &r.planned.join("\n"));
    }
    body = field(
        body,
        "Host",
        crate::servers::name(s, &a.host).unwrap_or(&a.host),
    );
    if node.is_none_or(|n| n.summary != r.summary && n.title != r.summary) {
        body = field(body, "Status", &r.summary);
    }
    body = links(body, s, &a.host, r, touch);
    body = body
        .child(divider().key("trail-tech-rule"))
        .child(controls::settings_disclosure(
            "trail-technical",
            "Technical details",
            t.technical,
            height,
            |s, _| s.trails.technical = !s.trails.technical,
        ));
    if !t.technical {
        return pane.child(body);
    }
    if let Some(n) = node {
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
    }
    if let Some(rev) = r.revision {
        body = field(body, "Run revision", &rev.to_string());
    }

    for (name, value) in [
        ("Profile", &r.profile),
        ("Repository", &r.repo),
        ("Story", &r.story),
        ("Base", &r.base),
        ("Head", &r.head),
    ] {
        body = field(body, name, value);
    }
    body = body.child(
        col()
            .key("trail-field-Run ID")
            .w_full()
            .gap(2.)
            .child(
                row()
                    .w_full()
                    .items_center()
                    .child(label("Run ID").grow(1.))
                    .child(controls::copy_run_id("trail-copy-id", &r.id, touch)),
            )
            .child(
                text(&r.id)
                    .font(crate::ui::mono())
                    .color(color(theme::TEXT))
                    .wrap_anywhere()
                    .selectable(true),
            ),
    );
    if let Some(calls) = r.calls {
        body = field(body, "Model calls", &calls.to_string());
    }
    pane.child(body)
}
