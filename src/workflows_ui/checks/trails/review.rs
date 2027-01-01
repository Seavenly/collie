//! Review navigation, map resizing, evidence and keyboard journeys.
use super::*;

pub(super) fn review_destination(rt: &mut rune::Runtime<State>, dir: &Path) -> anyhow::Result<()> {
    let before = crate::trails_ui::resume(&rt.state);
    let worker = rt.state.server_worker.clone().context("Missing Collie Server")?;
    ensure!(rt.find("trail-pr").is_none());
    tap(rt, "trail-Review-servers")?;
    tap(rt, "connection-close")?;
    ensure!(crate::trails_ui::resume(&rt.state)["location"] == before["location"]);
    let other =
        collie::server_api::Worker::combine(vec![("mac".into(), worker.clone())], "mac")?.review(|| {})?;
    rt.update(move |s, _| s.review.replace_reader(Some(other)));
    step(rt);
    visible_controls(rt, &["trail-Review-servers"])?;
    ensure!(rt.find("trail-pr").is_none());
    screenshot(rt, &dir.join("trails-review-mismatch.png"))?;
    let reader = worker.review(|| {})?;
    rt.update(move |s, _| s.review.replace_reader(Some(reader)));
    step(rt);
    tap(rt, "trail-pr")?;
    crate::proof::expect_element(rt, "review-back-to-trails")?;
    tap(rt, "review-back-to-trails")?;
    ensure!(
        rt.state.trails.open
            && crate::trails_ui::resume(&rt.state)["location"] == before["location"],
        "Review lost Trails position"
    );
    rt.update(|s, _| s.review.replace_reader(None));
    step(rt);
    Ok(())
}

fn resize_with_evidence(
    rt: &mut rune::Runtime<State>,
    dir: &Path,
    step_key: &str,
) -> anyhow::Result<()> {
    let settle = |rt: &mut rune::Runtime<State>, width| {
        rt.set_viewport((width, 680.), 1.);
        for _ in 0..20 {
            step(rt);
        }
    };
    tap(rt, "trail-raw")?;
    rt.update(|_, tx| tx.scroll_to_instant("trail-inspector", 0., 320.));
    step(rt);
    let source_y = |rt: &rune::Runtime<State>| -> anyhow::Result<f32> {
        Ok(
            rt.presented("trail-source").context("Missing raw text")?.0[1]
                - rt.presented("trail-inspector")
                    .context("Missing inspector")?
                    .0[1],
        )
    };
    ensure!(source_y(rt)? < 0., "Raw text did not scroll");
    let scrolled = source_y(rt)?;
    tap(rt, "trail-toggle-details")?;
    tap(rt, "trail-toggle-details")?;
    for _ in 0..12 {
        step(rt);
    }
    ensure!(
        (source_y(rt)? - scrolled).abs() < 1.,
        "Hiding Details reset raw evidence"
    );
    rt.update(|_, tx| tx.focus("trail-inspector", true));
    step(rt);
    for (i, width) in [950., 949., 740., 739., 740., 949., 950.]
        .into_iter()
        .enumerate()
    {
        settle(rt, width);
        ensure!(
            crate::trails_ui::resume(&rt.state)["location"]["node"] == step_key
                && rt.state.trails.has_evidence(),
            "Resize lost evidence at {width}"
        );
        ensure!(
            source_y(rt)? < 0.,
            "Resize reset evidence at {width}, y={}",
            source_y(rt)?
        );
        if width == 740. {
            visible_controls(
                rt,
                &[
                    "trail-details-pane",
                    "trail-execution-pane",
                    &format!("trail-node-{step_key}"),
                ],
            )?;
            screenshot(
                rt,
                &dir.join(if i == 2 {
                    "trails-tablet-before.png"
                } else {
                    "trails-tablet-evidence.png"
                }),
            )?;
            let card = rt.presented(&format!("trail-card-{step_key}")).unwrap().0;
            let viewport = rt.presented("trail-graph").unwrap().0;
            ensure!(
                card[0] >= viewport[0]
                    && card[0] + card[2] <= viewport[0] + viewport[2]
                    && card[1] >= viewport[1]
                    && card[1] + card[3] <= viewport[1] + viewport[3],
                "Wrapped map lost the selected worker at pass {i}"
            );
        }
    }
    ensure!(
        rt.find("trail-list-pane").is_none(),
        "Tablet overrode hidden desktop runs"
    );
    tap(rt, "trail-toggle-runs")?;
    tap(rt, "trails-query")?;
    rt.paste("demo");
    step(rt);
    settle(rt, 949.);
    ensure!(
        crate::proof::focused(rt, "trails-query"),
        "Resize lost search focus"
    );
    visible_controls(rt, &["trails-clear", "trail-execution-pane"])?;
    tap(rt, "trails-clear")?;
    tap(rt, "trail-details")?;
    android_back(rt);
    step(rt);
    ensure!(crate::proof::focused(rt, "trail-graph") && rt.find("trail-inspector").is_none());
    android_back(rt);
    step(rt);
    visible_controls(rt, &["trails-query", "trail-execution-pane"])?;
    tap(rt, "trail-details")?;
    settle(rt, 1440.);
    tap(rt, "trail-toggle-runs")?;
    rt.set_viewport((1440., 900.), 1.);
    rt.update(|_, tx| tx.scroll_to_instant("trail-inspector", 0., 0.));
    for _ in 0..16 {
        step(rt);
    }
    tap(rt, "trail-summary")?;
    Ok(())
}

pub(super) fn review_map(
    rt: &mut rune::Runtime<State>,
    dir: &Path,
    step_key: &str,
) -> anyhow::Result<()> {
    let key = format!("trail-node-{step_key}");
    rt.set_viewport((1440., 900.), 1.);
    for _ in 0..12 {
        step(rt);
    }
    tap(rt, "trail-toggle-runs")?;
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &[&key, "trail-resize", "trail-toggle-details"])?;
    rt.update(|_, tx| tx.focus("trail-graph", true));
    step(rt);
    rt.key(rune::Key::Down.into());
    step(rt);
    ensure!(
        crate::trails_ui::resume(&rt.state)["location"]["node"] != step_key,
        "Review map did not move to the next worker"
    );
    rt.key(rune::Key::Up.into());
    step(rt);
    ensure!(
        crate::trails_ui::resume(&rt.state)["location"]["node"] == step_key,
        "Review map lost the selected worker"
    );
    screenshot(rt, &dir.join("trails-parallel.png"))?;
    // Open both side panes and resize the inspector across the list threshold.
    tap(rt, "trail-toggle-runs")?;
    rt.set_viewport((1100., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    rt.update(|_, tx| tx.focus("trail-resize", true));
    step(rt);
    let card = format!("trail-card-{step_key}");
    visible_controls(rt, &[&card])?;
    for _ in 0..6 {
        rt.key(rune::Key::Left.into());
        step(rt);
    }
    for _ in 0..12 {
        step(rt);
    }
    ensure!(
        rt.find("trail-canvas").is_none(),
        "Narrow map did not switch to a list"
    );
    visible_controls(rt, &[&key])?;
    screenshot(rt, &dir.join("trails-resize-list.png"))?;
    rt.key(rune::Key::Home.into());
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &[&card])?;
    let other = rt
        .state
        .trails
        .trace
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|node| node.role == "critic")
        .context("Missing critic batch")?
        .parent
        .clone();
    let fold = format!("trail-fold-{other}");
    screenshot(rt, &dir.join("trails-resize-map.png"))?;
    let viewport = rt.presented("trail-graph").unwrap().0;
    let canvas = rt.presented("trail-canvas").unwrap().0;
    ensure!(
        canvas[2] <= viewport[2] + 1. && canvas[3] > viewport[3],
        "Long map should wrap vertically"
    );
    ensure!(
        rt.presented(&fold).unwrap().0[1] > rt.presented(&card).unwrap().0[1] + 68.,
        "The next batch belongs on a new row"
    );
    let reveal = fold.clone();
    rt.update(move |_, tx| tx.scroll_center_in_instant("trail-graph", reveal.clone()));
    for _ in 0..8 {
        step(rt);
    }
    visible_controls(rt, &[&fold])?;
    ensure!(crate::trails_ui::resume(&rt.state)["location"]["node"] == step_key);
    tap(rt, "trail-toggle-runs")?;
    rt.set_viewport((1440., 900.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    visible_controls(rt, &[&fold, "trail-evidence"])?;
    tap(rt, "trail-evidence")?;
    wait(rt, |s| s.trails.has_evidence())?;
    resize_with_evidence(rt, dir, step_key)?;
    let current_stage = rt
        .state
        .trails
        .trace
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.key == step_key)
        .unwrap()
        .parent
        .clone();
    let jump = format!("trail-jump-{current_stage}");
    visible_controls(rt, &[&jump])?;
    rt.set_viewport((1300., 900.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    rt.update(|_, tx| tx.scroll_to_instant("trail-stages", 61., 0.));
    for _ in 0..10 {
        step(rt);
    }
    rt.set_viewport((1440., 900.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-resized-stages.png"))?;
    let viewport = rt.presented("trail-stages").unwrap().0;
    let selected = rt.presented(&jump).unwrap().0;
    let offset = selected[0] - viewport[0];
    ensure!(
        offset < 1. || (offset - selected[2] - 16.).abs() < 1.,
        "Partial stage at {offset} with {selected:?}"
    );
    ensure!(rt.state.trails.has_evidence());
    tap(rt, &jump)?;
    ensure!(
        rt.state.trails.has_evidence(),
        "Jump within a stage cleared reviewer evidence"
    );
    for closed in [true, false] {
        tap(rt, &fold)?;
        for _ in 0..12 {
            step(rt);
        }
        if closed {
            screenshot(rt, &dir.join("trails-map-folded.png"))?;
        }
        let state = crate::trails_ui::resume(&rt.state);
        ensure!(
            state["location"]["folded"]
                .as_array()
                .unwrap()
                .iter()
                .any(|k| k == &other)
                == closed,
            "Critique stage did not toggle"
        );
        ensure!(
            state["location"]["node"] == step_key && rt.state.trails.has_evidence(),
            "Toggling the critique stage discarded reviewer evidence"
        );
    }
    visible_controls(rt, &[&key])?;
    tap(rt, &key)?;
    ensure!(
        rt.state.trails.has_evidence(),
        "Reselecting a step cleared its evidence"
    );
    let parent = rt
        .state
        .trails
        .trace
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|node| node.key == step_key)
        .unwrap()
        .parent
        .clone();
    let own = format!("trail-fold-{parent}");
    tap(rt, &own)?;
    ensure!(
        crate::trails_ui::resume(&rt.state)["location"]["node"] == parent
            && !rt.state.trails.has_evidence(),
        "Folding the selected worker did not select its stage"
    );
    tap(rt, &jump)?;
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &[&key])?;
    tap(rt, &own)?;
    tap(rt, "trail-linear")?;
    rt.update(|_, tx| tx.scroll_center_in_instant("trail-graph", key.clone()));
    for _ in 0..12 {
        step(rt);
    }
    tap(rt, &key)?;
    tap(rt, "trail-linear")?;
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &[&key])?;
    tap(rt, "trail-toggle-details")?;
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &[&key])?;
    screenshot(rt, &dir.join("trails-map.png"))?;
    tap(rt, "trail-toggle-details")?;
    tap(rt, "trail-toggle-runs")?;
    rt.set_viewport((1100., 780.), 1.);
    for _ in 0..12 {
        step(rt);
    }
    Ok(())
}

pub(super) fn review_keyboard(
    rt: &mut rune::Runtime<State>,
    dir: &Path,
    id: &str,
    step_key: &str,
) -> anyhow::Result<()> {
    rt.set_viewport((256., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    tap(rt, "trail-details")?;
    visible_controls(rt, &["trail-actions", "trail-raw"])?;
    tap(rt, "trail-raw")?;
    screenshot(rt, &dir.join("trails-raw-256.png"))?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    tap(rt, "trail-copy-evidence")?;
    let copied = clipboard.text().context("No copied evidence")?;
    ensure!(
        Some(copied.as_str()) == rt.state.trails.evidence_text(),
        "Raw evidence changed on copy"
    );
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((256., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    visible_controls(rt, &["trail-summary", "trail-raw", "trail-copy-evidence"])?;
    tap(rt, "trail-summary")?;
    ensure!(rt.find("trail-source").is_none());
    visible_controls(rt, &["trail-actions", "trail-run-title"])?;
    let title = rt.presented("trail-run-title").unwrap().0;
    let full = rune::text::measure("demo/engine#7", &[], crate::ui::font(15., 600.), None).0;
    ensure!(title[2] >= full, "Review header lost the PR number");
    screenshot(rt, &dir.join("trails-summary-125.png"))?;
    tap(rt, "trail-execution")?;
    visible_controls(rt, &["trail-actions", "trail-run-title", "trail-live"])?;
    screenshot(rt, &dir.join("trails-paused-125.png"))?;
    for arrow in ["trail-stages-next", "trail-stages-prev"] {
        tap(rt, arrow)?;
        for _ in 0..16 {
            step(rt);
        }
        ensure!(rt.state.trails.has_evidence(), "Stage arrow lost evidence");
    }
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
    rt.update(|_, tx| tx.focus("trail-live", true));
    step(rt);
    rt.key(rune::Key::Tab.into());
    step(rt);
    ensure!(crate::proof::focused(rt, "trail-open-report"));
    for _ in 0..2 {
        rt.key(rune::Key::Tab.into());
        step(rt);
    }
    ensure!(
        crate::proof::focused(rt, &stages[1]),
        "Tab missed selected review stage"
    );
    for (key, index) in [
        (rune::Key::End, stages.len() - 1),
        (rune::Key::Home, 0),
        (rune::Key::Right, 1),
        (rune::Key::Left, 0),
        (rune::Key::Right, 1),
    ] {
        rt.key(key.into());
        for _ in 0..16 {
            step(rt);
        }
        ensure!(
            crate::proof::focused(rt, &stages[index]),
            "Stage navigation missed {}",
            stages[index]
        );
        visible_controls(rt, &[&stages[index]])?;
        ensure!(
            rt.state.trails.has_evidence(),
            "Browsing stages lost evidence"
        );
    }
    rt.key(rune::Key::Enter.into());
    step(rt);
    ensure!(
        crate::proof::focused(rt, "trail-graph") && rt.state.trails.has_evidence(),
        "Stage jump lost worker or graph focus"
    );
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport((256., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    tap(rt, "trail-runs")?;
    let snapshot = crate::trails_ui::resume(&rt.state);
    let host = snapshot["location"]["address"]["host"].as_str().unwrap();
    let run = format!("trail-run-{}", collie::server_id::qualify(host, id));
    visible_controls(rt, &[&run])?;
    screenshot(rt, &dir.join("trails-runs-256.png"))?;
    tap(rt, "trails-query")?;
    rt.paste("demo");
    step(rt);
    visible_controls(rt, &["trails-clear"])?;
    tap(rt, "trail-filters")?;
    visible_controls(rt, &["trail-filter-true-epic", "trail-Repository"])?;
    screenshot(rt, &dir.join("trails-filters-256.png"))?;
    tap(rt, "trail-filter-true-epic")?;
    tap(rt, "trail-filters")?;
    crate::proof::expect_element(rt, "trail-empty")?;
    visible_controls(rt, &["trail-scope", "trail-clear-filters"])?;
    screenshot(rt, &dir.join("trails-no-match-256.png"))?;
    tap(rt, "trail-clear-filters")?;
    ensure!(
        rt.find("trails-clear").is_some(),
        "Clearing filters erased the query"
    );
    ensure!(
        crate::trails_ui::resume(&rt.state)["location"] == snapshot["location"],
        "Clearing filters changed selection"
    );
    tap(rt, "trails-clear")?;
    crate::proof::expect_element(rt, &run)?;
    ensure!(
        crate::trails_ui::resume(&rt.state)["host"] == host,
        "Clearing filters changed search host"
    );
    tap(rt, "trails-query")?;
    rt.paste("test query");
    step(rt);
    visible_controls(rt, &["trails-clear"])?;
    rt.key(rune::Key::Escape.into());
    step(rt);
    ensure!(
        rt.state.trails.open && rt.find("trails-clear").is_none(),
        "Escape failed to clear just the query"
    );
    crate::proof::expect_element(rt, &run)?;
    ensure!(
        crate::proof::focused(rt, "trails-query"),
        "Search lost focus after Escape"
    );
    for (key, target) in [
        (rune::Key::Down, run.as_str()),
        (rune::Key::Up, "trails-query"),
        (rune::Key::Down, run.as_str()),
    ] {
        rt.key(key.into());
        for _ in 0..4 {
            step(rt);
        }
        ensure!(
            crate::proof::focused(rt, target),
            "Run keyboard focus missed {target}, focused {:?}",
            rt.elements()
                .iter()
                .filter(|e| e.focused)
                .map(|e| &e.key)
                .collect::<Vec<_>>()
        );
    }
    rt.key(rune::Key::Enter.into());
    for _ in 0..8 {
        step(rt);
    }
    ensure!(
        rt.state.trails.has_evidence()
            && crate::trails_ui::resume(&rt.state)["location"]["node"] == step_key,
        "Opening the selected run discarded its reviewer and evidence"
    );
    ensure!(
        crate::proof::focused(rt, "trail-graph"),
        "Opening a run did not focus execution"
    );
    rt.key(rune::Key::Down.into());
    step(rt);
    ensure!(
        crate::trails_ui::resume(&rt.state)["location"]["node"] != step_key,
        "Linear Down did not select the next step"
    );
    rt.key(rune::Key::Up.into());
    step(rt);
    rt.key(rune::Key::Enter.into());
    for _ in 0..8 {
        step(rt);
    }
    ensure!(
        crate::proof::focused(rt, "trail-inspector")
            && crate::trails_ui::resume(&rt.state)["location"]["node"] == step_key,
        "Enter did not inspect the selected step"
    );
    android_back(rt);
    rt.set_viewport((1100., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    Ok(())
}
