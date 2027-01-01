use super::*;
use crate::proof::{focused, screenshot, step, tap, visible_controls, wait};
use anyhow::{Context, Result, ensure};
use std::path::Path;

pub(super) fn verify(rt: &mut rune::Runtime<State>, dir: &Path, replacement: &str) -> Result<()> {
    rt.set_viewport((390., 780.), 1.);
    rt.update(|s, tx| crate::trails_ui::open(s, tx, "", None));
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.run.id == "history-139")
    })?;
    let worker = rt.state.server_worker.as_ref().context("Missing host")?;
    let host = worker.reference_host("").context("Missing host ID")?;
    let duplicate = collie::server_api::Worker::combine(
        vec![
            ("one".into(), worker.clone()),
            ("two".into(), worker.clone()),
        ],
        "one",
    )?;
    ensure!(
        duplicate.reference_server(&host).is_err(),
        "Ambiguous reference resolved to one host"
    );
    tap(rt, "trail-runs")?;
    let older = "trail-page--true";
    let newer = "trail-page--false";
    visible_controls(rt, &[older])?;
    screenshot(rt, &dir.join("trails-long-list.png"))?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    tap(rt, "trails-query")?;
    for _ in 0..2 {
        rt.key(rune::Key::Down.into());
        step(rt);
    }
    rt.key(rune::Key::Text("y".into()).into());
    step(rt);
    let reference = clipboard.text().context("Missing trail reference")?;
    ensure!(
        reference.as_str() == format!("collie://{host}/trail/history-138")
            && focused(rt, "trail-run-history-138")
            && rt
                .state
                .trails
                .trace
                .as_ref()
                .is_some_and(|t| t.run.id == "history-139"),
        "Copying the focused run changed selection or copied the wrong reference"
    );
    screenshot(rt, &dir.join("trails-copy-reference.png"))?;
    crate::trails_ui::verify_history_anchor(rt)?;
    rt.set_viewport((1100., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    tap(rt, "show-shortcuts")?;
    crate::proof::tap_shortcut_setting(rt, "terminal-prefix-toggle")?;
    tap(rt, "close-shortcuts")?;
    tap(rt, "trail-run-history-139")?;
    step(rt);
    ensure!(
        focused(rt, "trail-graph"),
        "Run selection should focus the graph"
    );
    rt.key(crate::proof::terminal_prefix_chord());
    rt.key(rune::Key::Left.into());
    step(rt);
    ensure!(
        focused(rt, "trail-run-history-139"),
        "Prefix Left should focus the selected run"
    );
    screenshot(rt, &dir.join("trails-prefix-left.png"))?;
    rt.key(rune::Key::Text("y".into()).into());
    step(rt);
    ensure!(
        clipboard.text().context("Missing reference")?.as_str()
            == format!("collie://{host}/trail/history-139"),
        "Y should copy the selected run"
    );
    for (key, pane) in [
        (rune::Key::Right, "trail-graph"),
        (rune::Key::Text("l".into()), "trail-inspector"),
        (rune::Key::Text("h".into()), "trail-graph"),
        (rune::Key::Left, "trail-run-history-139"),
    ] {
        rt.key(crate::proof::terminal_prefix_chord());
        rt.key(key.into());
        step(rt);
        ensure!(focused(rt, pane), "Directional focus missed {pane}");
    }
    let anchor = "trail-run-history-106";
    rt.update(|_, tx| tx.scroll_center_in_instant("trail-list", anchor));
    step(rt);
    visible_controls(rt, &[anchor])?;
    let y = rt.presented(anchor).unwrap().0[1];
    tap(rt, "trail-toggle-runs")?;
    tap(rt, "trail-toggle-runs")?;
    for _ in 0..12 {
        step(rt);
    }
    ensure!(
        (rt.presented(anchor).unwrap().0[1] - y).abs() < 1.,
        "Reopening Runs changed position"
    );
    rt.update(|_, tx| tx.scroll_to_instant("trail-list", 0., 0.));
    rt.set_viewport((390., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    for i in 132..=139 {
        visible_controls(rt, &[&format!("trail-run-history-{i}")])?;
    }
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((256., 360.), 1.);
    for _ in 0..20 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-long-list-short.png"))?;
    visible_controls(
        rt,
        &[
            "trail-run-history-139",
            newer,
            older,
            "trail-new",
            "trail-refresh",
            "trails-query",
        ],
    )?;
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport((390., 780.), 1.);
    for _ in 0..20 {
        step(rt);
    }
    tap(rt, older)?;
    crate::proof::expect_element(rt, "trail-run-history-75")?;
    visible_controls(rt, &["trail-run-history-75", newer, older])?;
    tap(rt, older)?;
    crate::proof::expect_element(rt, "trail-run-history-11")?;
    tap(rt, newer)?;
    crate::proof::expect_element(rt, "trail-run-history-75")?;
    tap(rt, newer)?;
    crate::proof::expect_element(rt, "trail-run-history-139")?;
    tap(rt, older)?;
    crate::proof::expect_element(rt, "trail-run-history-75")?;
    tap(rt, "trails-query")?;
    rt.paste("workspace 139");
    step(rt);
    rt.key(rune::Key::Down.into());
    step(rt);
    ensure!(
        focused(rt, "trails-query")
            && rt.find("trail-run-history-75").is_none()
            && rt.find(older).is_none(),
        "Search edit kept the previous page actionable"
    );
    crate::proof::expect_element(rt, "trail-run-history-139")?;
    tap(rt, "trails-clear")?;
    crate::proof::expect_element(rt, "trail-run-history-139")?;
    tap(rt, "trail-run-history-139")?;
    visible_controls(rt, &["trail-older"])?;
    screenshot(rt, &dir.join("trails-long-steps.png"))?;
    tap(rt, "trail-older")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.nodes.last().is_some_and(|n| n.key == "step-75"))
    })?;
    for _ in 0..20 {
        step(rt);
    }
    ensure!(focused(rt, "trail-graph"));
    rt.key(rune::Key::Text("y".into()).into());
    step(rt);
    let url = clipboard.text().context("Missing step URL")?.to_string();
    ensure!(
        url.ends_with("/trail/history-139/step/step-75"),
        "Wrong step reference {url}"
    );
    rt.update(|s, tx| crate::trails_ui::open(s, tx, "", Some("history-138")));
    for _ in 0..6 {
        step(rt);
    }
    tap(rt, "show-finder")?;
    rt.paste(&url);
    for _ in 0..6 {
        step(rt);
    }
    visible_controls(rt, &["finder-reference"])?;
    screenshot(rt, &dir.join("trails-finder-reference.png"))?;
    rt.key(rune::Key::Enter.into());
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| {
            t.run.id == "history-139" && t.nodes.last().is_some_and(|n| n.key == "step-75")
        })
    })?;
    ensure!(crate::trails_ui::resume(&rt.state)["location"]["node"] == "step-75");
    for _ in 0..12 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-older-steps.png"))?;
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((256., 360.), 1.);
    for _ in 0..20 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-older-steps-short.png"))?;
    visible_controls(
        rt,
        &[
            "trail-run-title",
            "trail-actions",
            "trail-node-step-75",
            "trail-live",
            "trail-older",
            "trail-newer",
        ],
    )?;
    ensure!(rt.presented("trail-run-title").unwrap().0[2] >= 80.);
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport((390., 780.), 1.);
    for _ in 0..20 {
        step(rt);
    }
    visible_controls(
        rt,
        &[
            "trail-older",
            "trail-newer",
            "trail-live",
            "trail-node-step-75",
        ],
    )?;
    tap(rt, "trail-node-step-75")?;
    let before = crate::trails_ui::resume(&rt.state);
    rt.update(|s, _| {
        s.server_worker = None;
        s.snapshot.connection_epoch += 1;
    });
    for _ in 0..12 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-offline.png"))?;
    for key in [
        "trails-query",
        "trail-status-execution",
        "trail-status-details",
    ] {
        rt.update(crate::trails_ui::cycle_focus);
        step(rt);
        ensure!(focused(rt, key), "Offline pane focus missed {key}");
    }
    ensure!(rt.state.trails.trace.is_none() && rt.find("trail-actions").is_none());
    let worker = collie::server_api::Worker::from_environment(|| {})?.unwrap();
    rt.update(move |s, _| s.server_worker = Some(worker));
    wait(rt, |s| s.trails.trace.is_some())?;
    let after = crate::trails_ui::resume(&rt.state);
    ensure!(
        before == after,
        "Reconnect lost the inspected step: {before} to {after}"
    );
    screenshot(rt, &dir.join("trails-resumed.png"))?;
    crate::proof::android_back(rt);
    visible_controls(rt, &["trail-node-step-75"])?;
    tap(rt, "trail-older")?;
    wait(rt, |s| {
        s.trails.trace.as_ref().is_some_and(|t| t.nodes.len() == 12)
    })?;
    tap(rt, "trail-newer")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.nodes.last().is_some_and(|n| n.key == "step-75"))
    })?;
    tap(rt, "trail-live")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.nodes.last().is_some_and(|n| n.key == "step-139"))
    })?;
    ensure!(focused(rt, "trail-graph"));
    changed_history(rt, dir, replacement)
}

fn changed_history(rt: &mut rune::Runtime<State>, dir: &Path, replacement: &str) -> Result<()> {
    tap(rt, "trail-runs")?;
    tap(rt, "trails-query")?;
    rt.ime(rune::Ime::Commit("workspace 139".into()));
    step(rt);
    rt.key(rune::Key::Enter.into());
    crate::proof::expect_element(rt, "trail-run-history-139")?;
    tap(rt, "trail-run-history-139")?;
    let worker = collie::server_api::Worker::start(replacement, Path::new("hq/token"), || {})?;
    wait(rt, |_| worker.supports_trails(""))?;
    rt.update(move |s, _| s.server_worker = Some(worker));
    wait(rt, |s| s.trails.trace.is_none())?;
    for _ in 0..60 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-changed-history.png"))?;
    ensure!(
        rt.state.trails.trace.is_none(),
        "A different history reopened the previous run ID"
    );
    visible_controls(rt, &["trail-resume-search-", "trails-query"])?;
    tap(rt, "trail-refresh")?;
    for _ in 0..20 {
        step(rt);
    }
    ensure!(rt.find("trail-run-history-139").is_none() && rt.find("trail-actions").is_none());
    tap(rt, "trail-resume-search-")?;
    crate::proof::expect_element(rt, "trail-run-history-139")?;
    ensure!(rt.state.trails.trace.is_none());
    tap(rt, "trail-run-history-139")?;
    wait(rt, |s| {
        s.trails
            .trace
            .as_ref()
            .is_some_and(|t| t.run.title.contains("Replacement"))
    })?;
    Ok(())
}
