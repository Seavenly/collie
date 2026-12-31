//! Pinned, bounded shortcuts. Every shortcut points to a real step or child.
//! It never creates a synthetic node in the ordered execution or its history.
use super::*;

pub(in crate::trails_ui) fn open_step(t: &mut Trails, key: &str, tx: &mut Tx) {
    if !t.location.checkpoints
        && t.trace
            .as_ref()
            .is_some_and(|r| r.nodes.iter().any(|n| n.key == key))
    {
        inspect(t, key, tx, true);
        t.reveal(tx);
    } else if let Some(address) = t.location.address.clone() {
        if t.trace.is_some() {
            t.select(address, true);
        }
        t.location.checkpoints = key.starts_with("history-");
        t.location.completed = true;
        t.location.locate_step = true;
        t.paused = true;
        t.reset_node(Some(key.into()));
        t.pane(Pane::Details, tx);
    }
}

fn row_height(n: &Node, touch: bool, width: f32) -> f32 {
    let compact = width < 340.
        && (n.story.is_empty() || n.attempt.unwrap_or(1) > 1 || labels::activity(n).1.len() > 28);
    controls::target_size(touch, if compact { 46. } else { 32. })
}

fn jump(n: &Node, changes: bool, touch: bool, width: f32) -> El {
    let key = n.key.clone();
    let child = n.child.clone();
    let group = if changes { "change" } else { "now" };
    let name = if !n.story.is_empty() {
        let attempt = if let Some(i) = n.attempt.filter(|i| *i > 1) {
            format!("{} · Attempt {i}", n.story)
        } else {
            n.story.clone()
        };
        if width >= 450. {
            labels::pair(
                &attempt,
                n.title.strip_prefix(&n.story).unwrap_or(&n.title).trim(),
            )
        } else {
            attempt
        }
    } else {
        step_title(n)
    };
    let (state, detail) = labels::activity(n);
    let label_text = labels::pair(&name, &detail);
    let compact = row_height(n, touch, width) >= 46.;
    let action = chrome_button(&format!("trail-{group}-{key}"), "", false, move |s, tx| {
        let t = &mut s.trails;
        if !child.is_empty()
            && let Some(a) = t.location.address.as_ref()
        {
            t.select(
                Address {
                    host: a.host.clone(),
                    id: child.clone(),
                },
                true,
            );
            t.pane(Pane::Execution, tx);
        } else {
            open_step(t, &key, tx);
        }
    })
    .label(&label_text)
    .help(&label_text)
    .h(row_height(n, touch, width))
    .w_full()
    .justify_start()
    .px(9.)
    .gap(8.)
    .child(
        el().size(7., 7.)
            .radius(4.)
            .fill(color(ink(state)))
            .a11y_hidden(),
    );
    let title = text(&name)
        .font(font(13., 600.))
        .color(color(theme::TEXT))
        .min_w(0.)
        .truncate();
    let detail = status_label(state, &detail, Emphasis::Normal)
        .min_w(0.)
        .truncate();
    let content = if compact {
        col().items_start().child(title).child(detail)
    } else {
        row()
            .items_center()
            .gap(8.)
            .child(title.grow(1.))
            .child(detail)
    };
    action.child(content.grow(1.).min_w(0.)).child(label("›"))
}

fn heading_for(nodes: &[Node], more: bool, changes: bool, width: f32) -> String {
    let title = if changes { "Since last visit" } else { "Now" };
    let count = nodes.len();
    if width < 250. || more {
        return format!("{title} · {count}{}", if more { "+" } else { "" });
    }
    let mut items = vec![];
    let mut counts = std::collections::BTreeMap::new();
    for node in nodes {
        if node.kind == "checkpoint" {
            let kind = if node.key.starts_with("history-retry-") {
                "retries"
            } else {
                "checkpoints"
            };
            *counts.entry(kind).or_insert(0usize) += 1;
            continue;
        }
        let (state, _) = labels::activity(node);
        let kind = match labels::phase(state) {
            labels::Phase::Proposed => "proposed",
            labels::Phase::Active => "active",
            labels::Phase::Waiting => "waiting",
            labels::Phase::Finished if matches!(state, "failed" | "incomplete" | "interrupted") => {
                "failed"
            }
            labels::Phase::Finished if !changes && node.state == "running" => "awaiting Epic",
            labels::Phase::Finished if !changes && !node.outcome.is_empty() => "to review",
            labels::Phase::Finished => "finished",
            labels::Phase::Unknown => "other",
        };
        *counts.entry(kind).or_insert(0usize) += 1;
    }
    for (status, count) in counts {
        let status = match (count, status) {
            (1, "retries") => "retry",
            (1, "checkpoints") => "checkpoint",
            _ => status,
        };
        items.push(format!("{count} {status}"));
    }
    let summary = labels::pair(title, &items.join(" · "));
    if summary.chars().count() as f32 * 7. > width - 36. {
        format!("{title} · {count}")
    } else {
        summary
    }
}

pub(super) fn view(
    t: &Trails,
    trace: &Trace,
    mut pane: El,
    width: f32,
    height: f32,
    touch: bool,
) -> El {
    if !trace.run.outcomes.is_empty() && !t.location.checkpoints {
        let title = trace.run.outcomes.join(" · ");
        let evidence = trace.nodes.iter().any(|n| n.key == "report" && n.evidence);
        if evidence || trace.older.is_some() || !t.location.pages.is_empty() {
            pane = pane.child(
                chrome_button("trail-outcome", "", false, |s, tx| {
                    open_step(&mut s.trails, "report", tx)
                })
                .label(format!("Inspect outcome · {title}"))
                .justify_start()
                .gap(6.)
                .px(10.)
                .h(controls::target_size(touch, 32.))
                .w_full()
                .child(
                    label(&title)
                        .color(color(theme::WORKING))
                        .min_w(0.)
                        .grow(1.)
                        .truncate()
                        .help_when_truncated(&title),
                )
                .child(label("›")),
            );
        }
    }
    if t.location.checkpoints || height < 315. {
        return pane;
    }
    let h = controls::target_size(touch, 32.);
    let changes = !trace.changes.is_empty() && t.location.changes_open;
    let available = height >= 475.;
    for (past, nodes, more) in [
        (true, &trace.changes, trace.changes_more),
        (false, &trace.live, trace.live_more),
    ] {
        if nodes.is_empty() {
            continue;
        }
        let key = if past { "trail-changes" } else { "trail-now" };
        let expanded = if past {
            changes
        } else {
            !changes && !t.location.now_folded.unwrap_or(!available)
        };
        let title = heading_for(nodes, more, past, width);
        pane = pane.child(
            controls::settings_disclosure(key, &title, expanded, h, move |s, _| {
                let location = &mut s.trails.location;
                if past {
                    location.changes_open = !expanded;
                } else {
                    location.changes_open = false;
                    location.now_folded = Some(expanded);
                }
            })
            .px(9.),
        );
        if expanded {
            let rows_height: f32 = nodes
                .iter()
                .take(if height >= 680. { 4 } else { 2 })
                .map(|n| row_height(n, touch, width))
                .sum();
            let mut rows = col()
                .key(format!("{key}-rows"))
                .w_full()
                .h(rows_height)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_edge_fade(6.);
            for n in nodes {
                rows = rows.child(jump(n, past, touch, width));
            }
            if more {
                rows = rows.child(label("More in execution history").wrap());
            }
            pane = pane.child(rows);
        }
        pane = pane.child(divider());
    }
    pane
}
