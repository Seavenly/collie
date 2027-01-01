//! Native round trips through Trails, starting from connected workflow runs.
mod feature;
mod review;
use super::*;
use crate::proof::{android_back, screenshot, step, tap, visible_controls, wait};
use anyhow::{Context, ensure};
use feature::compact_feature;
use review::{review_destination, review_keyboard, review_map};
use std::path::Path;

const TABS: [&str; 5] = [
    "workspace-command",
    "show-trails",
    "show-today",
    "show-review",
    "show-epic",
];
// Enter through a real cross-workspace link and return to the exact same
// run through its action surface. Cover both narrow pane navigation and
// desktop tab reachability without seeding a second, synthetic timeline.
pub(super) fn verify(
    rt: &mut rune::Runtime<State>,
    dir: &Path,
    kind: &str,
    id: &str,
) -> anyhow::Result<()> {
    wait(rt, |s| {
        s.trails.open
            && s.trails
                .trace
                .as_ref()
                .is_some_and(|trace| trace.run.id == id && !trace.nodes.is_empty())
    })
    .with_context(|| format!("Missing {kind} execution for {id}"))?;
    let trace = rt.state.trails.trace.as_ref().unwrap();
    ensure!(
        !trace.legacy && trace.run.kind == kind,
        "Unexpected execution for {id}"
    );
    if kind != "review" {
        ensure!(trace.run.state == "waiting", "Expected a gated {kind}");
    }

    let active = format!("trail-node-{}", trace.focus().unwrap().key);
    let name = if kind == "feature" {
        "trails".to_owned()
    } else {
        format!("trails-{kind}")
    };
    for width in [390, 256, 1100] {
        rt.set_viewport((width as f32, 780.), 1.);
        for _ in 0..16 {
            step(rt);
        }
        if width < 720 {
            visible_controls(rt, &["trail-runs", "trail-execution", "trail-details"])?;
            tap(rt, "trail-execution")?;
        } else {
            visible_controls(rt, &TABS)?;
            let y = |key: &str| -> anyhow::Result<f32> {
                Ok(rt
                    .presented(key)
                    .with_context(|| format!("Missing {key}"))?
                    .0[1])
            };
            ensure!(
                y("trail-runs-rule")? == y("trail-toolbar-rule")?
                    && y("trail-details-rule")? == y("trail-toolbar-rule")?,
                "Pane headers misaligned"
            );
            ensure!(
                y("trail-stages-rule")? == y("trail-search-rule")?,
                "Search and stages misaligned"
            );
        }
        visible_controls(rt, &["trail-actions", &active])?;
        screenshot(rt, &dir.join(format!("{name}-{width}.png")))?;
        if kind == "review" {
            visible_controls(
                rt,
                &[
                    "trail-jump-report",
                    "trail-stages-prev",
                    "trail-open-report",
                ],
            )?;
            #[cfg(collie_webview)]
            if width < 720 {
                tap(rt, "trail-open-report")?;
                wait(rt, crate::local_html::trail_document_loaded)?;
                ensure!(rt.state.trails.open && rt.find("trail-list").is_none());
                visible_controls(rt, &["browser-toolbar", "show-terminal"])?;
                screenshot(rt, &dir.join(format!("trails-report-{width}.png")))?;
                android_back(rt);
                wait(rt, |s| s.trails.open && !s.html.open())?;
                visible_controls(rt, &["trail-open-report", &active])?;
            }
            if width == 1100 {
                visible_controls(rt, &["trail-report-html", "trail-copy-report"])?;
                let clipboard = rune::clipboard::memory();
                rt.use_clipboard(&clipboard);
                tap(rt, "trail-copy-report")?;
                step(rt);
                let expected = format!("/trail/{id}/report");
                let address = clipboard.text().context("Missing report link")?.to_string();
                ensure!(address.ends_with(&expected));
                #[cfg(collie_webview)]
                {
                    let location = crate::trails_ui::resume(&rt.state)["location"].clone();
                    for key in ["trail-open-report", "trail-report-html"] {
                        tap(rt, key)?;
                        wait(rt, crate::local_html::trail_document_loaded)?;
                        ensure!(rt.state.trails.open, "Opening {key} left Trails");
                        visible_controls(rt, &["trail-list", "browser-toolbar", "show-terminal"])?;
                        ensure!(rt.find("trail-graph").is_none());
                        if key == "trail-open-report" {
                            screenshot(rt, &dir.join("trails-report-view.png"))?;
                        }
                        ensure!(
                            crate::local_html::close_report_label(&rt.state) == "Back to trail"
                        );
                        let copied = rune::clipboard::memory();
                        rt.use_clipboard(&copied);
                        rt.key(rune::Key::Text("y".into()).into());
                        step(rt);
                        ensure!(
                            copied.text().is_some_and(|v| v.as_str() == address),
                            "Viewer lost the run-owned link"
                        );
                        if key == "trail-open-report" {
                            rt.key(rune::Key::Escape.into());
                            step(rt);
                        } else {
                            tap(rt, "show-terminal")?;
                        }
                        wait(rt, |s| s.trails.open && !s.html.open())?;
                        visible_controls(rt, &["trail-graph", "trail-report-html"])?;
                        ensure!(crate::trails_ui::resume(&rt.state)["location"] == location);
                    }
                }
            }
            ensure!(rt.find("trail-stages-next").is_none());
            browse_stages(rt, dir, width)?;
        } else if kind == "feature" {
            ensure!(
                rt.find("trail-stages-next").is_none() && rt.find("trail-stages-prev").is_none()
            );
        }
        if kind == "feature" && width == 1100 {
            let stage = &rt
                .state
                .trails
                .trace
                .as_ref()
                .unwrap()
                .focus()
                .unwrap()
                .parent;
            visible_controls(rt, &[&format!("trail-fold-{stage}")])?;
            feature::long_map(rt, dir)?;
        }
        if kind == "feature" && width == 256 {
            compact_feature(rt, dir, id)?;
        }
    }
    if kind == "feature" {
        trail_scale_proof(rt, dir, &active)?;
        let selected = rt.state.snapshot.selected.clone();
        rt.key(crate::proof::app_chord('b'));
        step(rt);
        ensure!(
            !rt.state.trails.open,
            "The Flock shortcut must leave Trails"
        );
        rt.key(crate::proof::app_chord('j'));
        step(rt);
        ensure!(
            rt.state.trails.open
                && rt.state.snapshot.selected == selected
                && rt
                    .state
                    .trails
                    .trace
                    .as_ref()
                    .is_some_and(|t| t.run.id == id),
            "Returning to Trails should retain the selected run and terminal"
        );
    }
    let step_key = rt
        .state
        .trails
        .trace
        .as_ref()
        .and_then(|trace| {
            trace.nodes.iter().find(|n| match kind {
                "epic" => !n.child.is_empty(),
                "feature" => n.kind == "decision" && n.evidence,
                _ => n.role == "reviewer" && n.evidence,
            })
        })
        .with_context(|| format!("Missing inspectable {kind} step"))?
        .key
        .clone();
    let key = format!("trail-node-{step_key}");
    rt.update(|_, tx| tx.scroll_center_in_instant("trail-graph", key.clone()));
    for _ in 0..8 {
        step(rt);
    }
    tap(rt, &key)?;
    if kind == "review" {
        review_destination(rt, dir)?;
        review_map(rt, dir, &step_key)?;
    }
    if kind == "epic" {
        child_story(rt, dir, id)?;
    } else {
        rt.update(|_, tx| tx.scroll_into_view_in("trail-inspector", "trail-evidence"));
        for _ in 0..16 {
            step(rt);
        }
        tap(rt, "trail-evidence")?;
        wait(rt, |s| s.trails.has_evidence())?;
        tap(rt, "trail-linear")?;
        for _ in 0..8 {
            step(rt);
        }
        screenshot(rt, &dir.join(format!("trails-{kind}-evidence.png")))?;
        if kind == "review" {
            review_keyboard(rt, dir, id, &step_key)?;
        }
        tap(rt, "trail-linear")?;
        tap(rt, "trail-live")?;
        ensure!(
            crate::proof::focused(rt, "trail-graph"),
            "Latest lost keyboard focus"
        );
    }
    tap(rt, "trail-actions")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| {
            d.error.is_some()
                || d.pending.is_none()
                    && d.open_id.is_none()
                    && (d.detail["id"] == id || d.native.data["id"] == id)
        })
    })?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.error.is_none(),
        "Opening actions for {id} failed: {:?}",
        d.error
    );
    Ok(())
}

fn reveal_tap(rt: &mut rune::Runtime<State>, pane: &str, key: &str) -> anyhow::Result<()> {
    rt.update(|_, tx| tx.scroll_center_in_instant(pane, key.to_owned()));
    for _ in 0..12 {
        step(rt);
    }
    tap(rt, key)
}

fn child_story(rt: &mut rune::Runtime<State>, dir: &Path, id: &str) -> anyhow::Result<()> {
    rt.update(|_, tx| tx.scroll_into_view_in("trail-inspector", "trail-child"));
    for _ in 0..16 {
        step(rt);
    }
    let slot = crate::trails_ui::resume(&rt.state)["location"]["node"]
        .as_str()
        .context("Missing invocation")?
        .to_owned();
    if rt
        .state
        .trails
        .trace
        .as_ref()
        .is_some_and(|trace| trace.run.junction)
    {
        let expand = format!("trail-preview-{slot}");
        tap(rt, &expand)?;
        wait(rt, |s| {
            s.trails
                .trace
                .as_ref()
                .is_some_and(|t| t.nodes.iter().any(|n| !n.preview.is_empty()))
        })?;
        rt.update(|_, tx| tx.scroll_to_instant("trail-graph", 0., 0.));
        for _ in 0..8 {
            step(rt);
        }
        screenshot(rt, &dir.join("junction-expanded.png"))?;
        let preview_key = rt
            .state
            .trails
            .trace
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|n| n.key == slot)
            .unwrap()
            .preview[0]
            .0
            .clone();
        tap(rt, "trail-preview-step-0")?;
        wait(rt, |s| {
            s.trails
                .trace
                .as_ref()
                .is_some_and(|t| t.run.parent == id && t.nodes.iter().any(|n| n.key == preview_key))
        })?;
        ensure!(crate::trails_ui::resume(&rt.state)["location"]["node"] == preview_key);
        tap(rt, "trail-up")?;
        wait(rt, |s| {
            s.trails
                .trace
                .as_ref()
                .is_some_and(|t| t.run.id == id && t.nodes.iter().any(|n| !n.preview.is_empty()))
        })?;
        rt.update(|_, tx| tx.scroll_center_in_instant("trail-graph", expand.clone()));
        for _ in 0..8 {
            step(rt);
        }
        tap(rt, &expand)?;
    }
    tap(rt, "trail-filters")?;
    tap(rt, "trail-child")?;
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.run.parent == id)
    })?;
    rt.pointer_move(0., 0.);
    for _ in 0..16 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-child.png"))?;
    let feature = rt.state.trails.trace.as_ref().unwrap().run.id.clone();
    ensure!(rt.state.trails.trace.as_ref().unwrap().run.epic_source == id);
    reveal_tap(rt, "trail-inspector", "trail-checkpoints")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.nodes.iter().any(|n| n.kind == "checkpoint"))
    })?;
    screenshot(rt, &dir.join("junction-history.png"))?;
    let child = rt
        .state
        .trails
        .trace
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| !n.child.is_empty())
        .context("No assessment checkpoint")?
        .clone();
    reveal_tap(rt, "trail-graph", &format!("trail-node-{}", child.key))?;
    reveal_tap(rt, "trail-inspector", "trail-child")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.run.id == child.child)
    })?;
    let run = &rt.state.trails.trace.as_ref().unwrap().run;
    ensure!(run.owner_controlled && run.parent == feature && run.epic_source == id);
    screenshot(rt, &dir.join("junction-assessment.png"))?;
    reveal_tap(rt, "trail-inspector", "trail-epic")?;
    crate::proof::expect_element(rt, "epic-open-trail-0")?;
    screenshot(rt, &dir.join("junction-epic.png"))?;
    reveal_tap(rt, "epic-story-scroll", "epic-open-trail-0")?;
    wait(rt, |s| {
        s.trails.open && s.trails.trace.as_ref().is_some_and(|t| t.run.id == feature)
    })?;
    // Change the mutable Epic selection while the original return frame is parked.
    rt.update(|s, tx| s.show_epic_source("DEMO-10", id, Some("DEMO-13".into()), tx));
    wait(rt, |s| s.epic.open && s.epic.matches_visit(id, "DEMO-13"))?;
    rt.update(|s, tx| s.hide_epic(tx));
    wait(rt, |s| s.trails.open)?;
    rt.set_viewport((390., 780.), 1.);
    for _ in 0..12 {
        step(rt);
    }
    let worker = rt.state.server_worker.clone().context("Missing host")?;
    // The other reader can return identical keys and controller IDs. Even
    // after its index refresh, the original frame must stay unavailable.
    let other =
        collie::server_api::Worker::combine(vec![("mac".into(), worker.clone())], "mac")?.epic(|| {})?;
    rt.update(move |s, _| s.epic.replace_reader(Some(other)));
    android_back(rt);
    wait(rt, |s| s.epic.open && !s.epic.entries().is_empty())?;
    ensure!(rt.find("epic-open-trail-0").is_none() && !rt.state.epic.matches_visit(id, "DEMO-11"));
    screenshot(rt, &dir.join("junction-offline.png"))?;
    let primary = worker.epic(|| {})?;
    rt.update(move |s, _| s.epic.replace_reader(Some(primary)));
    wait(rt, |s| s.epic.open && s.epic.matches_visit(id, "DEMO-11"))?;
    for _ in 0..18 {
        step(rt);
    }
    visible_controls(rt, &["epic-story/DEMO-11"])?;
    screenshot(rt, &dir.join("junction-back-phone.png"))?;
    rt.set_viewport((1100., 780.), 1.);
    for _ in 0..12 {
        step(rt);
    }
    rt.update(|s, tx| s.hide_epic(tx));
    wait(rt, |s| {
        s.trails.open
            && s.trails
                .trace
                .as_ref()
                .is_some_and(|t| t.run.id == child.child)
    })?;
    tap(rt, "trail-up")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.nodes.iter().any(|n| n.key == child.key))
    })?;
    tap(rt, "trail-up")?;
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.run.id == feature)
    })?;
    tap(rt, "trail-up")?;
    ensure!(
        crate::trails_ui::resume(&rt.state)["location"]["address"]["id"] == id,
        "Back to parent dismissed filters instead of opening the parent"
    );
    tap(rt, "trail-filters")?;
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.run.id == id)
    })?;
    ensure!(
        rt.find("trail-child").is_some(),
        "Back lost the parent story"
    );
    Ok(())
}

fn trail_scale_proof(
    rt: &mut rune::Runtime<State>,
    dir: &Path,
    active: &str,
) -> anyhow::Result<()> {
    use crate::command_ui::CommandView;
    use crate::proof::laptop_scale;
    use crate::theme::Theme;
    let saved = rt.state.command.interface_theme();
    for theme in [Theme::Paper, Theme::Graphite] {
        rt.update(|s, tx| CommandView::set_interface_theme(s, theme, tx));
        for _ in 0..12 {
            step(rt);
        }
        visible_controls(rt, &["trail-actions", active])?;
        screenshot(rt, &dir.join(format!("trails-{}.png", theme.key())))?;
    }
    rt.update(|s, tx| CommandView::set_interface_theme(s, saved, tx));
    laptop_scale(rt, true);
    for (width, height) in [(1040., 640.), (390., 600.), (256., 430.)] {
        rt.set_viewport((width, height), 1.);
        for _ in 0..16 {
            step(rt);
        }
        tap(rt, "trail-execution")?;
        for _ in 0..16 {
            step(rt);
        }
        screenshot(rt, &dir.join(format!("trails-execution-{width}-125.png")))?;
        visible_controls(
            rt,
            &[
                "trail-runs",
                "trail-execution",
                "trail-details",
                "trail-actions",
                active,
            ],
        )?;
        tap(rt, "trail-runs")?;
        if width == 1040. {
            for _ in 0..20 {
                step(rt);
            }
            visible_controls(rt, &["trail-list-pane", "trail-execution-pane", active])?;
            ensure!(rt.find("trail-details-pane").is_none());
        }
        screenshot(rt, &dir.join(format!("trails-runs-{width}-125.png")))?;
        visible_controls(rt, &["trails-query", "trail-filters", "trail-new"])?;
        tap(rt, "trail-details")?;
        if width == 1040. {
            for _ in 0..20 {
                step(rt);
            }
            visible_controls(rt, &["trail-details-pane", "trail-execution-pane", active])?;
            ensure!(rt.find("trail-list-pane").is_none());
        }
        screenshot(rt, &dir.join(format!("trails-details-{width}-125.png")))?;
        visible_controls(rt, &["trail-actions"])?;
    }
    tap(rt, "trail-runs")?;
    rt.set_viewport((256., 360.), 1.);
    tap(rt, "trails-query")?;
    rt.set_keyboard_inset(180.);
    for _ in 0..16 {
        step(rt);
    }
    rt.paste("Return");
    rt.key(rune::Key::Enter.into());
    let snapshot = crate::trails_ui::resume(&rt.state);
    let address = &snapshot["location"]["address"];
    let run = format!(
        "trail-run-{}",
        collie::server_id::qualify(
            address["host"].as_str().unwrap(),
            address["id"].as_str().unwrap()
        )
    );
    crate::proof::expect_element(rt, &run)?;
    screenshot(rt, &dir.join("trails-short-keyboard.png"))?;
    visible_controls(rt, &["trails-query", "trail-filters"])?;
    for key in [
        "trails-query",
        "trail-filters",
        "trails-clear",
        run.as_str(),
    ] {
        let (frame, _) = rt.presented(key).unwrap();
        anyhow::ensure!(
            (frame[1] + frame[3]) * rt.zoom() <= 180.5 && frame[3] >= 44.,
            "{key} below keyboard or too small {frame:?}"
        );
    }
    anyhow::ensure!(
        crate::proof::focused(rt, "trails-query"),
        "Search lost keyboard focus"
    );
    tap(rt, &run)?;
    rt.set_keyboard_inset(0.);
    for _ in 0..16 {
        step(rt);
    }
    visible_controls(rt, &["trail-actions", "trail-runs"])?;
    tap(rt, "trail-runs")?;
    tap(rt, "trails-clear")?;
    tap(rt, "trail-execution")?;
    laptop_scale(rt, false);
    rt.set_viewport((1100., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    Ok(())
}

fn browse_stages(rt: &mut rune::Runtime<State>, dir: &Path, width: u32) -> anyhow::Result<()> {
    let paused = rt.find("trail-live").is_some();
    let stages = rt
        .state
        .trails
        .trace
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter(|n| n.kind == "stage" || n.parent.is_empty())
        .map(|n| format!("trail-jump-{}", n.key))
        .collect::<Vec<_>>();
    for (arrow, goal) in [
        ("trail-stages-prev", &stages[0]),
        ("trail-stages-next", stages.last().unwrap()),
    ] {
        for _ in 0..stages.len() {
            if rt.find(arrow).is_none() {
                break;
            }
            tap(rt, arrow)?;
            for _ in 0..16 {
                step(rt);
            }
        }
        screenshot(rt, &dir.join(format!("{arrow}-{width}.png")))?;
        ensure!(rt.find(arrow).is_none(), "{arrow} stuck at {width}");
        visible_controls(rt, &[goal])?;
        ensure!(
            rt.find("trail-live").is_some() == paused
                && rt.state.trails.trace.as_ref().unwrap().run.kind == "review",
            "Stage browsing changed following"
        );
    }
    Ok(())
}

pub(super) fn large(rt: &mut rune::Runtime<State>, dir: &Path) -> anyhow::Result<()> {
    let id = "epic-large";
    rt.set_viewport((1480., 920.), 1.);
    rt.update(|s, tx| crate::trails_ui::open(s, tx, "", Some(id)));
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.run.id == id)
    })?;
    let trace = rt.state.trails.trace.as_ref().unwrap();
    ensure!(
        trace.run.completed_children == 24 && trace.run.waiting_children == ["feature-scale-27"]
    );
    ensure!(trace.nodes.iter().filter(|n| !n.child.is_empty()).count() == 5);
    ensure!(trace.live.len() == 4 && trace.live.iter().any(|n| n.child_state == "waiting"));
    for width in [1480, 1100, 949, 740, 390, 256] {
        rt.set_viewport((width as f32, 820.), 1.);
        for _ in 0..16 {
            step(rt);
        }
        if width < 740 {
            tap(rt, "trail-execution")?;
        }
        visible_controls(rt, &["trail-completed-children", "trail-now"])?;
        screenshot(rt, &dir.join(format!("junction-large-{width}.png")))?;
    }
    rt.set_viewport((1480., 920.), 1.);
    for _ in 0..12 {
        step(rt);
    }
    tap(rt, "trail-now-APP-28")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.run.id == "feature-scale-27")
    })?;
    tap(rt, "trail-up")?;
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.run.id == id)
    })?;
    tap(rt, "trail-completed-children")?;
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.nodes.len() >= 29)
    })?;
    tap(rt, "trail-completed-children")?;
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.nodes.len() < 10)
    })?;
    reveal_tap(rt, "trail-inspector", "trail-waiting-child-0")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.run.id == "feature-scale-27")
    })?;
    visible_controls(rt, &["trail-actions"])?;
    tap(rt, "trail-up")?;
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.run.id == id)
    })?;
    reveal_tap(rt, "trail-inspector", "trail-checkpoints")?;
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.nodes.len() == 64)
    })?;
    tap(rt, "trail-older")?;
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.nodes.len() == 16)
    })?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.update(|_, tx| tx.focus("trail-graph", true));
    step(rt);
    rt.key(rune::Key::Text("y".into()).into());
    step(rt);
    let url = clipboard
        .text()
        .context("Missing checkpoint link")?
        .to_string();
    ensure!(
        url.ends_with("/step/history-checkpoint-15-state"),
        "Wrong link {url}"
    );
    tap(rt, "show-finder")?;
    rt.paste(&url);
    for _ in 0..8 {
        step(rt);
    }
    rt.key(rune::Key::Enter.into());
    wait(rt, |s| {
        crate::trails_ui::resume(s)["location"]["node"] == "history-checkpoint-15-state"
            && s.trails.trace.as_ref().is_some_and(|t| {
                t.nodes
                    .last()
                    .is_some_and(|n| n.key == "history-checkpoint-15-state")
            })
    })?;
    // Seed a genuine earlier reading position on this device, then enter
    // via the normal run selection path and follow the exact child outcome.
    let stream = rt
        .state
        .trails
        .history_stream("")
        .context("Missing history identity")?
        .to_owned();
    rt.update(|s, tx| {
        crate::command_ui::CommandView::remember_trail(
            s,
            String::new(),
            stream.clone(),
            "epic-return".into(),
            [1, 0],
        );
        crate::trails_ui::open(s, tx, "", Some("epic-return"));
    });
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.run.id == "epic-return" && t.changes.len() == 1)
    })?;
    ensure!(
        rt.state
            .command
            .trail_position("", "other", "epic-return")
            .is_none()
    );
    ensure!(
        rt.state
            .command
            .trail_position("other", &stream, "epic-return")
            .is_none()
    );
    tap(rt, "trail-changes")?;
    screenshot(rt, &dir.join("junction-return.png"))?;
    tap(rt, "trail-change-slot")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.run.id == "feature-return")
    })?;
    tap(rt, "trail-outcome")?;
    ensure!(crate::trails_ui::resume(&rt.state)["location"]["node"] == "report");
    rt.update(|s, tx| crate::trails_ui::open(s, tx, "", Some("epic-return")));
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.run.id == "epic-return" && t.changes.is_empty())
    })?;
    Ok(())
}
