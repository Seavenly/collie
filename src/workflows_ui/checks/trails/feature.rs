//! Compact Feature decisions, launch and preview recovery.
use super::*;

pub(super) fn compact_feature(
    rt: &mut rune::Runtime<State>,
    dir: &Path,
    id: &str,
) -> anyhow::Result<()> {
    tap(rt, "mobile-sessions")?;
    for _ in 0..16 {
        step(rt);
    }
    visible_controls(rt, &TABS)?;
    screenshot(rt, &dir.join("trails-drawer-256.png"))?;
    android_back(rt);
    ensure!(rt.state.compact_drawer.is_none() && rt.state.trails.open);
    tap(rt, "trail-details")?;
    visible_controls(rt, &["trail-actions"])?;
    screenshot(rt, &dir.join("trails-details-256.png"))?;
    tap(rt, "trail-actions")?;
    wait(rt, |s| {
        s.workflows
            .as_ref()
            .is_some_and(|d| d.error.is_some() || d.native.data["id"] == id)
    })?;
    visible_controls(rt, &["trail-device-", "flock-approve", "flock-revise"])?;
    screenshot(rt, &dir.join("trails-decision-256.png"))?;
    tap(rt, "flock-stop")?;
    visible_controls(rt, &["flock-stop-keep", "flock-stop-confirm"])?;
    ensure!(rt.find("flock-approve").is_none());
    rt.key(rune::Key::Escape.into());
    step(rt);
    ensure!(
        crate::proof::focused(rt, "flock-stop"),
        "Escape lost Stop origin"
    );
    tap(rt, "flock-stop")?;
    tap(rt, "flow-back")?;
    visible_controls(rt, &["flock-approve", "flock-revise"])?;
    tap(rt, "flock-field-answer")?;
    rt.paste("   ");
    step(rt);
    tap(rt, "flock-revise")?;
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .is_some_and(|d| d.pending.is_none() && d.error.is_none()),
        "Whitespace submitted a revision"
    );
    tap(rt, "flock-field-answer")?;
    rt.paste("Keep the public interface stable.");
    step(rt);
    screenshot(rt, &dir.join("trails-response-256.png"))?;
    ensure!(
        rt.find("flow-trail").is_none(),
        "Decision offered to reopen the same execution"
    );
    tap(rt, "flow-close")?;
    ensure!(
        crate::proof::focused(rt, "trail-actions"),
        "Closing Decision lost its origin"
    );
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((256., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    tap(rt, "trail-actions")?;
    wait(rt, |s| {
        s.workflows
            .as_ref()
            .is_some_and(|d| d.native.data["id"] == id)
    })?;
    tap(rt, "flock-field-answer")?;
    rt.paste("Keep the public interface stable.");
    step(rt);
    rt.set_viewport((256., 360.), 1.);
    rt.set_keyboard_inset(180.);
    for _ in 0..24 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-decision-keyboard.png"))?;
    ensure!(
        rt.zoom() > 1.24 && crate::proof::focused(rt, "flock-field-answer"),
        "Zoom or focus lost in decision dialog at {}",
        rt.zoom()
    );
    for key in ["flock-approve", "flock-revise", "flock-field-answer"] {
        let (frame, _) = rt.presented(key).context("Missing decision control")?;
        ensure!(
            (frame[1] + frame[3]) * rt.zoom() <= 180.5 && frame[3] >= 44.,
            "{key} below keyboard or too small {frame:?}"
        );
        visible_controls(rt, &[key])?;
    }
    rt.set_keyboard_inset(0.);
    rt.set_viewport((256., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    tap(rt, "flow-back")?;
    ensure!(
        rt.state.workflows.is_none() && crate::proof::focused(rt, "trail-actions"),
        "Back from Decision lost its origin"
    );
    crate::proof::laptop_scale(rt, false);
    for _ in 0..16 {
        step(rt);
    }
    visible_controls(rt, &["trail-technical", "trail-evidence"])?;
    tap(rt, "trail-technical")?;
    rt.update(|_, tx| tx.scroll_into_view_in("trail-inspector", "trail-field-Head"));
    for _ in 0..16 {
        step(rt);
    }
    visible_controls(rt, &["trail-field-Head", "trail-actions"])?;
    screenshot(rt, &dir.join("trails-technical-256.png"))?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.update(|_, tx| tx.scroll_into_view_in("trail-inspector", "trail-copy-id"));
    for _ in 0..16 {
        step(rt);
    }
    tap(rt, "trail-copy-id")?;
    ensure!(
        clipboard.text().as_deref().map(String::as_str) == Some(id),
        "Wrong run ID copied"
    );
    rt.update(|_, tx| tx.scroll_to_instant("trail-inspector", 0., 0.));
    step(rt);
    tap(rt, "trail-technical")?;
    android_back(rt);
    ensure!(
        rt.state.trails.open,
        "Back from the inspector must stay in Trails"
    );
    visible_controls(rt, &["trail-actions"])?;
    rt.set_viewport((664., 800.), 1.);
    rt.set_display_features([rune::DisplayFeature::hinge(
        [320., 0., 24., 800.],
        rune::DisplayFeatureOrientation::Vertical,
        rune::DisplayFeatureState::Flat,
    )]);
    for _ in 0..12 {
        step(rt);
    }
    tap(rt, "trail-runs")?;
    tap(rt, "trails-query")?;
    rt.set_keyboard_inset(340.);
    for _ in 0..12 {
        step(rt);
    }
    let query = rt
        .presented("trails-query")
        .context("Missing folded search")?
        .0;
    ensure!(
        query[0] + query[2] <= 320.5
            && query[1] + query[3] <= 460.5
            && crate::proof::focused(rt, "trails-query"),
        "Folded search crossed hinge or lost focus {query:?}"
    );
    visible_controls(
        rt,
        &[
            "trail-runs",
            "trail-execution",
            "trail-details",
            "trail-new",
            "trails-query",
        ],
    )?;
    screenshot(rt, &dir.join("trails-folded-search.png"))?;
    rt.set_keyboard_inset(0.);
    rt.set_display_features([]);
    rt.set_viewport((256., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    tap(rt, "trail-new")?;
    wait(rt, |s| {
        s.workflows
            .as_ref()
            .is_some_and(|d| d.pending.is_none() && d.catalog.is_object())
    })?;
    screenshot(rt, &dir.join("trails-new-256.png"))?;
    rt.set_viewport((390., 780.), 1.);
    for _ in 0..12 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-new-390.png"))?;
    tap(rt, "flock-feature")?;
    visible_controls(rt, &["flock-preview", "trail-preview-hint"])?;
    screenshot(rt, &dir.join("trails-new-feature-390.png"))?;
    for (choice, expected) in [("flow-profile-Personal", "Personal"), ("flow-default", "")] {
        rt.update(|_, tx| tx.scroll_into_view_in("flow-scroll", choice));
        for _ in 0..16 {
            step(rt);
        }
        tap(rt, choice)?;
        ensure!(
            rt.state.workflows.as_ref().unwrap().profile == expected,
            "Profile selection did not follow {choice}"
        );
    }
    for key in ["flock-field-story", "flock-field-repo", "flock-extra"] {
        ensure!(
            rt.presented(key).context("Missing feature form control")?.0[3] >= 44.,
            "{key} is too short for touch"
        );
    }
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "flock-field-repo"));
    for _ in 0..12 {
        step(rt);
    }
    crate::proof::laptop_scale(rt, true);
    rt.set_viewport((256., 360.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "flock-field-repo"));
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &["flock-preview", "flock-field-repo"])?;
    tap(rt, "flock-field-repo")?;
    rt.set_keyboard_inset(180.);
    for _ in 0..20 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-new-keyboard.png"))?;
    ensure!(crate::proof::focused(rt, "flock-field-repo"));
    for key in ["flock-preview", "flock-field-repo"] {
        visible_controls(rt, &[key])?;
        let (frame, _) = rt.presented(key).unwrap();
        ensure!(
            frame[3] >= 44. && (frame[1] + frame[3]) * rt.zoom() <= 180.5,
            "{key} clipped by keyboard {frame:?}"
        );
    }
    rt.set_keyboard_inset(0.);
    rt.update(|_, tx| {
        tx.blur();
        tx.scroll_center_in_instant("flow-scroll", "flock-field-goal-container");
    });
    for _ in 0..12 {
        step(rt);
    }
    tap(rt, "flock-field-goal")?;
    rt.paste("Verify that users keep their selected step.\n".repeat(12));
    for _ in 0..16 {
        step(rt);
    }
    rt.set_keyboard_inset(180.);
    for _ in 0..20 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-long-brief-keyboard.png"))?;
    crate::proof::input_caret_visible(rt, "flock-field-goal")?;
    visible_controls(rt, &["flock-preview"])?;
    rt.key(rune::Key::Command('a').into());
    rt.key(rune::Key::Backspace.into());
    rt.set_keyboard_inset(0.);
    for _ in 0..12 {
        step(rt);
    }
    preview_recovery(rt, dir)?;
    crate::proof::laptop_scale(rt, false);
    rt.set_viewport((390., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    tap(rt, "flow-close")?;
    ensure!(
        crate::proof::focused(rt, "trail-new"),
        "Closing New trail lost its origin"
    );
    tap(rt, "trail-execution")?;
    Ok(())
}

fn preview_recovery(rt: &mut rune::Runtime<State>, dir: &Path) -> anyhow::Result<()> {
    let reveal = |rt: &mut rune::Runtime<State>, key: &str| -> anyhow::Result<()> {
        rt.update(|_, tx| {
            tx.blur();
            tx.scroll_center_in_instant(
                "flow-scroll",
                if key == "flock-field-goal" {
                    "flock-field-goal-container"
                } else {
                    key
                },
            );
        });
        for _ in 0..12 {
            step(rt);
        }
        visible_controls(rt, &[key])
    };
    // The fixture launches the client in a disposable directory containing demo/.
    let repo = std::env::current_dir()?.join("demo");
    let path = repo.to_str().context("Fixture path")?;
    for (key, input) in [
        ("flock-field-repo", path.strip_suffix('o').unwrap()),
        ("flock-field-goal", "Check the public API"),
    ] {
        reveal(rt, key)?;
        tap(rt, key)?;
        rt.ime(rune::Ime::Commit(input.into()));
        step(rt);
    }
    reveal(rt, "flow-default")?;
    tap(rt, "flock-preview")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    for _ in 0..12 {
        step(rt);
    }
    ensure!(
        rt.state.workflows.as_ref().unwrap().error.is_some(),
        "Bad path didn't produce an error"
    );
    screenshot(rt, &dir.join("trails-new-error.png"))?;
    visible_controls(rt, &["trail-preview-error", "flock-preview"])?;
    tap(rt, "trail-fix-preview")?;
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &["flock-field-repo"])?;
    ensure!(crate::proof::focused(rt, "flock-field-repo"));
    rt.key(rune::Key::End.into());
    rt.ime(rune::Ime::Commit("o".into()));
    step(rt);
    ensure!(rt.state.workflows.as_ref().unwrap().native.repo.text == path);
    reveal(rt, "flow-default")?;
    tap(rt, "flock-preview")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    for _ in 0..12 {
        step(rt);
    }
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .unwrap()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("No test runner"))
    );
    visible_controls(rt, &["trail-preview-error"])?;
    screenshot(rt, &dir.join("trails-no-runner.png"))?;
    tap(rt, "trail-fix-preview")?;
    for _ in 0..12 {
        step(rt);
    }
    visible_controls(rt, &["flock-field-suite"])?;
    ensure!(crate::proof::focused(rt, "flock-field-suite"));
    rt.ime(rune::Ime::Commit("python3 test_answer.py".into()));
    step(rt);
    reveal(rt, "flow-default")?;
    let point = rt.find("flock-preview").context("Missing Preview button")?;
    tap(rt, "flock-preview")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    for _ in 0..12 {
        step(rt);
    }
    ensure!(crate::proof::focused(rt, "flow-back"));
    rt.pointer_down(point.0, point.1);
    rt.pointer_up(point.0, point.1);
    step(rt);
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .is_some_and(|d| d.pending.is_none() && d.native.approval()),
        "Second Preview tap submitted approval"
    );
    for _ in 0..30 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-new-preview.png"))?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.native.approval() && d.error.is_none(),
        "Preview failed: {:?}",
        d.error
    );
    ensure!(d.approval_ready_at.is_none(), "Approval stayed blocked");
    visible_controls(rt, &["flock-run-title", "flock-approve"])?;
    ensure!(rt.find("flock-preview").is_none());
    android_back(rt);
    ensure!(
        rt.state.workflows.is_some(),
        "Android Back discarded the draft"
    );
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    ensure!(rt.state.workflows.as_ref().unwrap().native.repo.text == path);
    visible_controls(rt, &["flock-preview"])?;
    Ok(())
}

pub(super) fn long_map(rt: &mut rune::Runtime<State>, dir: &Path) -> anyhow::Result<()> {
    use collie::server_api::trails::Node;
    let original = rt.state.trails.trace.as_ref().unwrap();
    let count = original.nodes.len();
    let original = original.run.clone();
    rt.set_viewport((1740., 940.), 1.);
    rt.update(|s, _| {
        let trace = s.trails.trace.as_mut().unwrap();
        trace.run.story = "DEMO-47".into();
        trace.run.title = concat!(
            "Add Playwright tests for status sync on the local stack ",
            "with sandbox accounts and validate the resulting profile"
        )
        .into();
        let mut history = Vec::new();
        let stages = [
            ("Setup", "failed"),
            ("Setup", "complete"),
            ("Plan", "complete"),
            ("Build", "interrupted"),
        ];
        for (i, (title, state)) in stages.into_iter().enumerate() {
            let key = format!("past-{i}");
            history.push(Node {
                key: key.clone(),
                kind: "stage".into(),
                title: title.into(),
                state: state.into(),
                ..Default::default()
            });
            history.push(Node {
                key: format!("task-{i}"),
                parent: key,
                kind: "step".into(),
                title: format!("{title} workspace"),
                state: state.into(),
                ..Default::default()
            });
        }
        trace.nodes.splice(0..0, history);
    });
    for _ in 0..16 {
        step(rt);
    }
    ensure!(rt.find("trail-card-task-0").is_none());
    screenshot(rt, &dir.join("trails-history.png"))?;
    tap(rt, "trail-fold-past-0")?;
    ensure!(rt.find("trail-card-task-0").is_some());
    screenshot(rt, &dir.join("trails-history-expanded.png"))?;
    tap(rt, "trail-fold-past-0")?;
    ensure!(rt.find("trail-card-task-0").is_none());
    rt.update(move |s, _| {
        let trace = s.trails.trace.as_mut().unwrap();
        trace.run = original.clone();
        trace.nodes.drain(..trace.nodes.len() - count);
    });
    rt.set_viewport((1100., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    Ok(())
}
