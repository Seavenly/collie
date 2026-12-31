mod map;
pub(super) mod now;
pub(super) mod stages;
use super::*;
use labels::{Emphasis, status_label, step_title};

pub(super) const MAP_MIN: f32 = 480.;

// History records parents before children. Walking backwards also bounds
// traversal for partial pages and unexpected parent references.
fn ancestors<'a>(trace: &'a Trace, mut key: &'a str) -> impl Iterator<Item = &'a str> {
    trace.nodes.iter().rev().filter_map(move |node| {
        if node.key != key || node.parent.is_empty() {
            return None;
        }
        key = &node.parent;
        Some(key)
    })
}

fn select_step(t: &mut Trails, key: &str, tx: &mut Tx) {
    t.paused = true;
    if !t.location.folded.is_empty()
        && let Some(trace) = &t.trace
    {
        for ancestor in ancestors(trace, key) {
            t.location.folded.remove(ancestor);
        }
    }
    if t.location.node.as_deref() != Some(key) {
        t.reset_node(Some(key.to_owned()));
        tx.scroll_to_instant("trail-inspector", 0., 0.);
    }
}

fn inspect(t: &mut Trails, key: &str, tx: &mut Tx, keyboard: bool) {
    select_step(t, key, tx);
    if keyboard || t.layout.get() != Layout::Wide {
        t.pane(Pane::Details, tx);
    } else {
        t.location.pane = Pane::Details;
        t.hide_details = false;
    }
}

fn navigate(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx, linear: bool) -> bool {
    use rune::Key;
    if event.mods != Default::default() || tx.focused() != Some("trail-graph") {
        return false;
    }
    let t = &mut s.trails;
    let Some(focus) = t.focus() else { return false };
    if matches!(&event.key,Key::Text(k) if k=="y") {
        let Some(address) = &t.location.address else {
            return false;
        };
        let host = address.host.clone();
        let id = address.id.clone();
        let step = focus.key.clone();
        crate::command_ui::references::copy(
            s,
            tx,
            &host,
            collie_protocol::reference::Entity::Trail(&id, Some(step)),
        );
        return true;
    }
    if event.key == Key::Enter {
        if !tx.key_repeat() {
            let key = focus.key.clone();
            inspect(t, &key, tx, true);
        }
        return true;
    }
    if !linear {
        return map::navigate(s, event, tx);
    }
    let Some(trace) = &t.trace else { return false };
    let Some(index) = trace.nodes.iter().position(|n| n.key == focus.key) else {
        return false;
    };
    let last = trace.nodes.len() - 1;
    let next = match event.key {
        Key::Down => (index + 1).min(last),
        Key::Up => index.saturating_sub(1),
        Key::Home => 0,
        Key::End => last,
        _ => return false,
    };
    if next != index {
        let key = trace.nodes[next].key.clone();
        select_step(t, &key, tx);
        tx.scroll_into_view_in("trail-graph", format!("trail-node-{key}"));
    }
    true
}

fn expand_child(t: &Trails, n: &Node, touch: bool) -> El {
    let key = n.key.clone();
    let expanded = t.location.preview.as_ref() == Some(&key);
    controls::icon_button(
        &format!("trail-preview-{key}"),
        if expanded {
            "Collapse child"
        } else {
            "Expand child"
        },
        if expanded {
            ActionIcon::Compress
        } else {
            ActionIcon::Layers
        },
        touch,
        move |s, tx| {
            let t = &mut s.trails;
            select_step(t, &key, tx);
            t.location.preview = (!expanded).then(|| key.clone());
            if !expanded && !t.linear && t.map_size[0] >= MAP_MIN {
                tx.scroll_to_instant("trail-graph", 0., 0.);
            }
            t.detail = Default::default();
        },
    )
    .expanded(expanded)
}

fn preview(t: &Trails, n: &Node, touch: bool) -> El {
    let mut area = col()
        .key("trail-preview")
        .w_full()
        .px(10.)
        .py(6.)
        .fill(color(theme::CHROME))
        .gap(3.);
    let address = Address {
        host: t.location.address.as_ref().unwrap().host.clone(),
        id: n.child.clone(),
    };
    let target = address.clone();
    area = area.child(
        row()
            .items_center()
            .w_full()
            .child(heading(&step_title(n)).truncate().grow(1.))
            .child(controls::icon_button(
                "trail-focus-child",
                "Focus child Trail",
                ActionIcon::NextPage,
                touch,
                move |s, tx| {
                    s.trails.select(target.clone(), true);
                    s.trails.pane(Pane::Execution, tx);
                },
            )),
    );
    for (i, (key, title, state)) in n.preview.iter().enumerate() {
        let step = key.clone();
        let target = address.clone();
        area = area.child(controls::settings_link(
            &format!("trail-preview-step-{i}"),
            labels::name(title),
            labels::name(state),
            controls::target_size(touch, 30.),
            move |s, tx| {
                s.trails.select(target.clone(), true);
                s.trails.reset_node(Some(step.clone()));
                s.trails.location.locate_step = true;
                s.trails.paused = true;
                s.trails.pane(Pane::Execution, tx);
            },
        ));
    }
    area
}

fn tile(n: &Node, selected: bool, linear: bool) -> El {
    let key = n.key.clone();
    let title = step_title(n);
    let (state, mut detail) = labels::activity(n);
    if n.kind == "checkpoint"
        && let Some(when) = n
            .started
            .and_then(|s| time::OffsetDateTime::from_unix_timestamp(s).ok())
    {
        detail = labels::pair(
            &detail,
            &format!(
                "{} {} {:02}:{:02} UTC",
                when.month(),
                when.day(),
                when.hour(),
                when.minute()
            ),
        );
    }
    if n.kind == "call" && !n.provider.is_empty() {
        detail = labels::pair(&detail, crate::workflows_ui::provider_name(&n.provider));
    }
    if n.reused {
        detail = labels::pair(&detail, "Reused");
    }
    if state == n.state
        && let Some(secs) = n
            .elapsed(crate::ui::unix_time() as i64)
            .filter(|&secs| secs > 0)
    {
        detail = labels::pair(&detail, &elapsed(secs));
    }
    let child = linear && !n.parent.is_empty() && n.kind != "stage";
    let request = linear && n.kind == "decision";
    let story = linear && (!n.child.is_empty() || n.kind == "story");
    let mut name = if request || story || !linear {
        text(&title)
            .font(font(15., 600.))
            .color(color(theme::TEXT))
            .wrap_anywhere()
            .max_lines(if request { 3 } else { 2 })
            .help_when_truncated(&title)
    } else {
        heading(&title)
    };
    if child {
        name = name.font(font(14., 500.));
    } else if !linear && n.kind == "decision" {
        name = name.font(font(14., 600.));
    }
    let emphasis = if selected {
        Emphasis::Selected
    } else if n.kind == "stage" {
        Emphasis::Normal
    } else {
        Emphasis::Routine
    };
    let body = col()
        .gap(2.)
        .w_full()
        .child(name)
        .child(status_label(state, &detail, emphasis).truncate());
    let body = if !linear && n.kind == "stage" {
        row()
            .w_full()
            .items_center()
            .gap(8.)
            .child(el().size(8., 8.).radius(4.).fill(color(ink(&n.state))))
            .child(body.min_w(0.).grow(1.).w(0.))
    } else {
        body
    };
    let button = chrome_button(
        &format!("trail-node-{key}"),
        "",
        selected && linear,
        move |s, tx| {
            inspect(&mut s.trails, &key, tx, false);
        },
    )
    .hover(color(theme::option_hover(selected)))
    .label(format!("{title} {detail}"))
    .min_w(0.)
    .grow(1.)
    .child(body);
    let button = if selected {
        button.current(rune::Current::Step)
    } else {
        button
    };
    if request || story {
        button.h_fit().min_h(52.).py(7.)
    } else {
        button.h(if linear { 52. } else { map::CARD_HEIGHT - 4. })
    }
}
fn page(t: &mut Trails, older: bool, tx: &mut Tx) {
    tx.focus("trail-graph", tx.by_keys());
    tx.scroll_to_instant("trail-graph", 0., 0.);
    t.location.panned.set(false);
    if older {
        t.location
            .pages
            .extend(t.trace.as_ref().and_then(|t| t.older));
    } else {
        t.location.pages.pop();
    }
    t.reset_node(None);
    t.detail = Default::default();
    t.trace = None;
    t.paused = !t.location.pages.is_empty();
}
fn live(s: &mut State, tx: &mut Tx) {
    let t = &mut s.trails;
    t.reset_node(None);
    t.location.panned.set(false);
    t.paused = false;
    t.location.folded.clear();
    t.location.expanded.clear();
    if !t.location.pages.is_empty() {
        t.location.pages.clear();
        page(t, false, tx);
        return;
    }
    tx.focus("trail-graph", tx.by_keys());
    if let Some(n) = t.focus() {
        tx.scroll_center_in("trail-graph", t.reveal_key(&n.key));
    }
}
fn run_title(r: &Run, tight: bool) -> El {
    let mut title = heading(&run_name(r)).help_when_truncated(&r.title);
    if r.kind == "review" {
        title = title.truncate_middle();
    }
    let state = labels::name(&r.state);
    let detail = if tight {
        title = title.font(font(13., 600.));
        state.to_owned()
    } else {
        labels::pair(state, labels::name(&r.kind))
    };
    col()
        .key("trail-run-title")
        .grow(1.)
        .min_w(0.)
        .child(title)
        .child(status_label(&r.state, &detail, Emphasis::Normal).truncate())
}

fn latest(r: Option<&Run>, touch: bool) -> El {
    controls::icon_button(
        "trail-live",
        if r.is_none_or(|run| run.group() == 2) {
            "Jump to latest step"
        } else {
            "Return to live execution"
        },
        ActionIcon::Latest,
        touch,
        live,
    )
}

fn with_action(t: &Trails, mut head: El, touch: bool) -> El {
    if let (Some(a), Some(trace)) = (t.location.address.clone(), &t.trace) {
        if trace.has_report
            && !(t.layout.get() == Layout::Single && t.location.pane == Pane::Details)
        {
            head = head.child(if t.layout.get() == Layout::Wide {
                primary_button("trail-open-report", "Open report", open_report).h(if touch {
                    44.
                } else {
                    32.
                })
            } else {
                controls::icon_button(
                    "trail-open-report",
                    "Open report",
                    ActionIcon::Document,
                    touch,
                    open_report,
                )
            });
        }
        // Assessment authorizations belong to the owning Feature.
        if trace.run.owner_controlled {
            return head;
        }
        let waiting = trace.run.group() == 0;
        let show = move |s: &mut State, tx: &mut Tx| {
            if s.trails.showing(&a.host, &a.id) && s.trails.trace.is_some() {
                crate::workflows_ui::run_actions(s, tx, &a.host, &a.id)
            }
        };
        head = head.child(
            if waiting {
                primary_button("trail-actions", "Decision", show)
            } else if t.layout.get() != Layout::Wide {
                controls::more_button("trail-actions", false, show)
                    .label("Run actions")
                    .help("Run actions")
                    .w(controls::target_size(touch, 32.))
            } else {
                chrome_button("trail-actions", "Run actions", false, show)
            }
            .h(if touch { 44. } else { 32. }),
        );
    }
    head
}

fn view_toggle(t: &Trails, touch: bool) -> El {
    controls::icon_button(
        "trail-linear",
        if t.linear {
            "Show branches"
        } else {
            "Show linear list"
        },
        if t.linear {
            ActionIcon::Layers
        } else {
            ActionIcon::List
        },
        touch,
        |s, tx| {
            s.trails.linear = !s.trails.linear;
            s.trails.reveal(tx)
        },
    )
}

pub(super) fn run_header(t: &Trails, mut head: El, touch: bool, width: Option<f32>) -> El {
    if let Some(trace) = &t.trace {
        let r = &trace.run;
        let tight = width.is_some_and(|w| w < 246.) && t.paused;
        if tight {
            head = head.px(4.).gap(1.);
        }
        head = head.child(run_title(r, tight));
        if !t.location.checkpoints && width.is_some_and(|w| w >= MAP_MIN) {
            head = head.child(view_toggle(t, touch));
        }
        if width.is_some() && t.paused {
            head = head.child(latest(Some(r), touch));
        }
    }
    with_action(t, head, touch)
}

fn pane_toggle(t: &Trails, left: bool, touch: bool) -> El {
    let (key, pane, shown, name) = if left {
        (
            "trail-toggle-runs",
            "trail-list-pane",
            !t.hide_runs,
            if t.hide_runs {
                "Show runs"
            } else {
                "Hide runs"
            },
        )
    } else {
        (
            "trail-toggle-details",
            "trail-details-pane",
            !t.hide_details,
            if t.hide_details {
                "Show details"
            } else {
                "Hide details"
            },
        )
    };
    let size = controls::target_size(touch, 28.);
    let button = controls::toolbar_button(key, "", false, move |s, _| {
        if left {
            s.trails.hide_runs = !s.trails.hide_runs;
        } else {
            s.trails.hide_details = !s.trails.hide_details;
        }
    })
    .label(name)
    .help(name)
    .controls(pane)
    .expanded(shown);
    crate::command_ui::panel_icon(button, left, shown).size(size, size)
}

pub(super) fn view(s: &State, width: f32, height: f32, touch: bool) -> El {
    let t = &s.trails;
    let mut head = if t.layout.get() == Layout::Single {
        bar()
    } else {
        pane_header(touch)
    };
    if t.layout.get() == Layout::Wide {
        head = head.child(pane_toggle(t, true, touch));
    }
    if !t.history.is_empty() {
        head = head.child(controls::icon_button(
            "trail-up",
            if t.location.checkpoints {
                "Back to execution"
            } else {
                "Back to parent"
            },
            ActionIcon::Back,
            touch,
            |s, tx| parent(&mut s.trails, tx),
        ));
    }
    let title_in_toolbar =
        t.layout.get() != Layout::Wide && (width >= 320. || t.history.is_empty());
    let combined = (t.layout.get() != Layout::Wide || width >= if touch { 496. } else { 390. })
        && (width >= 320. || t.history.is_empty())
        && t.location.pages.is_empty()
        && t.trace.as_ref().is_some_and(|trace| trace.older.is_none());
    if t.layout.get() != Layout::Wide
        && let Some(host) = feedback::missing_host(t)
    {
        head = head
            .h(if touch { 56. } else { 44. })
            .child(feedback::device(s, host));
    } else if combined {
        head = run_header(t, head, touch, Some(width));
    } else if title_in_toolbar && let Some(trace) = &t.trace {
        head = with_action(t, head.child(run_title(&trace.run, false)), touch);
    } else {
        head = with_action(t, head.child(heading("Execution").grow(1.)), touch);
    }
    if t.layout.get() == Layout::Wide {
        head = head.child(pane_toggle(t, false, touch));
    }
    let linear = t.location.checkpoints || t.linear || width < MAP_MIN;
    let mut pane = col()
        .key("trail-execution-pane")
        .h_full()
        .min_h(0.)
        .child(head.key("trail-execution-toolbar"))
        .child(divider().key("trail-toolbar-rule"));
    if feedback::missing_host(t).is_some() {
        return pane.child(feedback::missing_trace(s, touch, false));
    }
    // A single-pane inspector unmounts the map. On return its dimensions
    // may be unchanged, so the resize callback alone cannot restore a pan.
    let y = t.location.execution.offset();
    let mut body = scroll("trail-graph")
        .on_mount(move |s: &mut State, tx| {
            let t = &s.trails;
            if t.paused {
                tx.scroll_to_instant("trail-graph", 0., y);
            } else if let Some(n) = t.focus() {
                tx.scroll_center_unless_visible_in_instant("trail-graph", t.reveal_key(&n.key));
            }
        })
        .on_layout_tx(move |s: &mut State, rect, tx| {
            let t = &mut s.trails;
            let size = [rect[2].floor(), rect[3].floor()];
            if size == t.map_size {
                tx.live_only();
                return;
            }
            t.map_size = size;
            if let Some(n) = t.focus() {
                tx.scroll_center_unless_visible_in_instant("trail-graph", t.reveal_key(&n.key));
            }
        })
        .scroll(ScrollSpec {
            stick_bottom: linear && !t.paused,
        })
        .on_scroll_offset({
            let observe = t.location.execution.observe();
            let panned = t.location.panned.clone();
            move |pos| {
                if !linear && pos.source == rune::ScrollSource::Direct {
                    panned.set(true);
                }
                observe(pos);
            }
        })
        .focusable(true)
        .on_focus_within_change(track_focus(Pane::Execution))
        .on_key(move |s, event, tx| navigate(s, event, tx, linear))
        .label(if linear {
            "Execution steps"
        } else {
            "Execution map"
        });
    if let Some(node) = t.focus() {
        body = body.active_descendant(format!("trail-node-{}", node.key));
    }
    if linear {
        body = body
            .px(9.)
            .py(8.)
            .scroll_edge_fade(10.)
            .on_scroll_tail_gap_if(95., |s: &mut State, far| {
                let t = &mut s.trails;
                if far && !t.paused && t.trace.is_some() && t.location.execution.offset() > 0. {
                    t.paused = true;
                    true
                } else {
                    false
                }
            });
    } else {
        body = body
            .scroll_edge_fade(10.)
            .scroll_margin(map::margin(t.map_size[0]))
            .fill(color(theme::CANVAS));
    }
    if let Some(trace) = &t.trace {
        if t.location.checkpoints {
            pane = pane.child(bar().child(heading("Execution history")));
        }
        if !combined {
            let r = &trace.run;
            let mut controls = bar().key("trail-run-header");
            if width < 246. {
                controls = controls.px(4.).gap(1.);
            }
            if !title_in_toolbar {
                controls = controls.child(run_title(r, false));
            }
            if title_in_toolbar || !t.location.pages.is_empty() {
                let page = label(format!("Page {}", t.location.pages.len() + 1));
                controls = controls.child(if title_in_toolbar {
                    page.grow(1.)
                } else {
                    page
                });
            }
            if trace.older.is_some() {
                controls = controls.child(controls::icon_button(
                    "trail-older",
                    "Earlier steps",
                    ActionIcon::PreviousPage,
                    touch,
                    |s, tx| page(&mut s.trails, true, tx),
                ));
            }
            if !t.location.pages.is_empty() {
                controls = controls.child(controls::icon_button(
                    "trail-newer",
                    "Later steps",
                    ActionIcon::NextPage,
                    touch,
                    |s, tx| page(&mut s.trails, false, tx),
                ));
            }
            if !t.location.checkpoints && width >= MAP_MIN {
                controls = controls.child(view_toggle(t, touch));
            }
            if t.paused {
                controls = controls.child(latest(Some(r), touch));
            }
            pane = pane.child(controls).child(divider().key("trail-run-rule"));
        }
        if !t.location.checkpoints
            && height >= 470.
            && let Some(stages) = stages::view(t, trace, width, touch)
        {
            pane = pane.child(stages).child(divider().key("trail-stages-rule"));
        }
        pane = now::view(t, trace, pane, width, height, touch);
        if trace.run.completed_children > 0 {
            let expanded = t.location.completed;
            pane = pane.child(controls::settings_disclosure(
                "trail-completed-children",
                &format!("{} completed child Trails", trace.run.completed_children),
                expanded,
                controls::target_size(touch, 32.),
                move |s, tx| {
                    let t = &mut s.trails;
                    t.location.completed = !expanded;
                    t.location.preview = None;
                    t.location.pages.clear();
                    // Keep the selected attempt even if its siblings fold.
                    let selected = t.location.node.clone();
                    page(t, false, tx);
                    if let Some(key) = selected {
                        t.reset_node(Some(key));
                        t.paused = true;
                    }
                },
            ));
        }
        if trace.legacy {
            body = body.child(
                label("Snapshot · Earlier attempts may be unavailable")
                    .key("trail-legacy")
                    .wrap(),
            );
        }
        if trace.nodes.is_empty() {
            body = body.child(label("No steps recorded yet.").wrap());
        } else if linear {
            let focus = t.focus();
            for n in &trace.nodes {
                let mut line = row()
                    .key(format!("trail-row-{}", n.key))
                    .items_center()
                    .w_full();
                if n.kind == "stage" {
                    if trace.nodes.first().is_some_and(|first| first.key != n.key) {
                        body = body.child(el().key(format!("trail-stage-gap-{}", n.key)).h(4.));
                    }
                    line = line.fill(color(theme::CHROME)).radius(5.);
                } else if !n.parent.is_empty() {
                    line = line.child(el().w(2.).h(52.).mx(8.).fill(color(theme::BORDER)));
                }
                line = line.child(tile(n, focus.is_some_and(|f| f.key == n.key), true));
                if trace.run.junction && !n.child.is_empty() && !t.location.checkpoints {
                    line = line.child(expand_child(t, n, touch));
                }
                body = body.child(line);
                if t.location.preview.as_ref() == Some(&n.key) {
                    body = body.child(preview(t, n, touch));
                }
            }
        } else {
            let canvas = map::draw(t, trace, touch);
            if let Some(n) = trace
                .nodes
                .iter()
                .find(|n| t.location.preview.as_ref() == Some(&n.key))
            {
                body = body.child(preview(t, n, touch));
            }
            body = body.child(canvas);
        }
    } else if !t.location.pages.is_empty() {
        pane = pane.child(
            bar()
                .key("trail-page-recovery")
                .child(label(format!("Page {}", t.location.pages.len() + 1)).grow(1.))
                .child(controls::icon_button(
                    "trail-newer",
                    "Later steps",
                    ActionIcon::NextPage,
                    touch,
                    |s, tx| page(&mut s.trails, false, tx),
                ))
                .child(latest(None, touch)),
        );
    }
    if t.trace.is_none() {
        return pane.child(body.child(feedback::missing_trace(s, touch, false)));
    }
    pane.child(body)
}
