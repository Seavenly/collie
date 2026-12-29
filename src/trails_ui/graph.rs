mod map;
use super::*;

fn tile(n: &Node, selected: bool, linear: bool) -> El {
    let key = n.key.clone();
    let title = if n.kind == "decision" && n.stage == n.title {
        match n.stage.as_str() {
            "wave" => "Review proposed wave".to_string(),
            "review" => "Review delivery and next steps".to_string(),
            _ => format!("Decision · {}", n.stage),
        }
    } else if let Some(number) = n.attempt {
        format!("{} · {number}", n.title)
    } else {
        n.title.clone()
    };
    let mut detail = n.state.clone();
    if n.kind == "call" && !n.provider.is_empty() {
        detail.push_str(&format!(" · {}", n.provider));
    }
    if n.reused {
        detail.push_str(" · reused");
    }
    if let Some(secs) = n.elapsed(crate::ui::unix_time() as i64) {
        detail.push_str(&format!(" · {}", elapsed(secs)));
    }
    let mut body = if linear {
        row().items_center().gap(6.)
    } else {
        col().gap(3.)
    };
    let heading = heading(&title);
    body = body
        .w_full()
        .child(if linear { heading.grow(1.) } else { heading })
        .child(label(&detail).truncate().color(color(ink(&n.state))));
    chrome_button(&format!("trail-node-{key}"), "", selected, move |s, tx| {
        let t = &mut s.trails;
        t.paused = true;
        t.reset_node(Some(key.clone()));
        if t.compact.get() {
            t.pane(Pane::Details, tx);
        } else {
            t.location.pane = Pane::Details;
            t.hide_details = false;
        }
        tx.scroll_to_instant("trail-inspector", 0., 0.);
    })
    .label(format!("{title} {detail}"))
    .min_w(0.)
    .grow(1.)
    .h(if linear { 44. } else { 58. })
    .child(body)
}
fn page(t: &mut Trails, older: bool) {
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
    if !t.location.pages.is_empty() {
        t.location.pages.clear();
        page(t, false);
    }
    if let Some(n) = t.focus() {
        tx.scroll_center_in("trail-graph", format!("trail-node-{}", n.key));
    }
}
pub(super) fn view(s: &State, width: f32, touch: bool) -> El {
    let t = &s.trails;
    let mut head = bar();
    if !t.compact.get() {
        head = head.child(controls::icon_button(
            "trail-toggle-runs",
            if t.hide_runs {
                "Show runs"
            } else {
                "Hide runs"
            },
            if t.hide_runs {
                ActionIcon::NextPage
            } else {
                ActionIcon::PreviousPage
            },
            touch,
            |s, _| s.trails.hide_runs = !s.trails.hide_runs,
        ));
    }
    if !t.history.is_empty() {
        head = head.child(controls::icon_button(
            "trail-up",
            "Back to parent",
            ActionIcon::Back,
            touch,
            |s, tx| {
                back(s, tx);
            },
        ));
    }
    head = head.child(heading("Execution").grow(1.));
    if let Some(a) = t.location.address.clone() {
        let waiting = t.trace.as_ref().is_some_and(|t| t.run.group() == 0);
        let show =
            move |s: &mut State, tx: &mut Tx| crate::workflows_ui::open_epic(s, tx, &a.host, &a.id);
        head = head.child(
            if waiting {
                primary_button("trail-actions", "Decision", show)
            } else {
                chrome_button("trail-actions", "Run actions", false, show)
            }
            .h(if touch { 44. } else { 32. }),
        );
    }
    if !t.compact.get() {
        head = head.child(controls::icon_button(
            "trail-toggle-details",
            if t.hide_details {
                "Show details"
            } else {
                "Hide details"
            },
            if t.hide_details {
                ActionIcon::PreviousPage
            } else {
                ActionIcon::NextPage
            },
            touch,
            |s, _| s.trails.hide_details = !s.trails.hide_details,
        ));
    }
    let linear = t.linear || width < 480.;
    let mut pane = col()
        .key("trail-execution-pane")
        .h_full()
        .min_h(0.)
        .child(head)
        .child(divider());
    let mut body = scroll("trail-graph")
        .on_layout_tx(move |s: &mut State, rect, tx| {
            let t = &mut s.trails;
            let size = [rect[2].floor(), rect[3].floor()];
            if size == t.map_size {
                tx.live_only();
                return;
            }
            t.map_size = size;
            t.reveal(tx);
        })
        .scroll(ScrollSpec {
            stick_bottom: linear && !t.paused,
        })
        .on_scroll_offset({
            let observe = t.location.execution.observe();
            let panned = t.location.panned.clone();
            let x = t.location.pan_x.clone();
            move |pos| {
                x.set(pos.offset[0]);
                if !linear && pos.source == rune::ScrollSource::Direct {
                    panned.set(true);
                }
                observe(pos);
            }
        })
        .focusable(true)
        .label(if linear {
            "Execution steps"
        } else {
            "Execution map"
        });
    if linear {
        body = body
            .px(9.)
            .py(6.)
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
        let fits = t
            .trace
            .as_ref()
            .is_some_and(|trace| map::fits_height(t, trace));
        body = if fits {
            body.scroll_x().scroll_x_wheel(true)
        } else {
            body.scroll_xy()
        };
        body = body
            .on_key(map::navigate)
            .scroll_edge_fade(10.)
            .scroll_margin(76.)
            .fill(color(theme::CANVAS));
    }
    if let Some(trace) = &t.trace {
        let r = &trace.run;
        let mut controls = bar().key("trail-run-header").child(
            col().grow(1.).min_w(0.).child(heading(&r.title)).child(
                label(format!("{} · {}", r.kind, r.state))
                    .color(color(ink(&r.state)))
                    .truncate(),
            ),
        );
        if trace.older.is_some() {
            controls = controls.child(controls::icon_button(
                "trail-older",
                "Earlier steps",
                ActionIcon::PreviousPage,
                touch,
                |s, _| page(&mut s.trails, true),
            ));
        }
        if !t.location.pages.is_empty() {
            controls = controls.child(controls::icon_button(
                "trail-newer",
                "Later steps",
                ActionIcon::NextPage,
                touch,
                |s, _| page(&mut s.trails, false),
            ));
        }
        if width >= 480. {
            controls = controls.child(controls::icon_button(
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
                    if !s.trails.linear {
                        s.trails.location.folded.clear();
                    }
                    s.trails.reveal(tx)
                },
            ));
        }
        if t.paused {
            controls = controls.child(controls::icon_button(
                "trail-live",
                "Return to live execution",
                ActionIcon::Latest,
                touch,
                live,
            ));
        }
        pane = pane.child(controls).child(divider());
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
            for n in &trace.nodes {
                body = body.child(
                    row()
                        .key(format!("trail-row-{}", n.key))
                        .w_full()
                        .child(tile(n, t.focus().is_some_and(|f| f.key == n.key), true)),
                );
            }
        } else {
            body = body.child(map::draw(t, trace, touch));
        }
    } else if let Some(e) = &t.detail.error {
        body = body.child(error(e));
    } else {
        body = body.child(
            label(if t.location.address.is_some() {
                "Loading execution…"
            } else {
                "Choose a run to see its steps."
            })
            .wrap(),
        );
    }
    pane.child(body)
}
