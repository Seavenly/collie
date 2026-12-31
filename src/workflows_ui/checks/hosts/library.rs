//! Library journeys on the secondary host with a large catalog.
use super::*;

pub(super) fn verify(rt: &mut rune::Runtime<State>, dir: &Path) -> Result<()> {
    rt.update(|_, tx| tx.scroll_to_instant("flow-scroll", 0., 0.));
    step(rt);
    for exit in 0..3 {
        tap(rt, "wf-library")?;
        visible_controls(rt, &["flow-back", "flow-profile-new"])?;
        ensure!(rt.find("wf-history-open").is_none() && focused(rt, "flow-back"));
        match exit {
            0 => {
                screenshot(rt, &dir.join("trails-library-125.png"))?;
                crate::proof::android_back(rt);
            }
            1 => rt.key(rune::Key::Escape.into()),
            _ => tap(rt, "flow-back")?,
        }
        step(rt);
        ensure!(
            rt.state
                .workflows
                .as_ref()
                .is_some_and(|d| d.creating_trail()
                    && d.native.repo.text == "/work/feature"
                    && d.profile == "Engineering-Production-Verification-10"),
            "Library discarded the Feature draft"
        );
        ensure!(focused(rt, "wf-library"), "Library lost keyboard focus");
    }
    tap(rt, "wf-library")?;
    tap(rt, "flow-profile-new")?;
    screenshot(rt, &dir.join("trails-profile-editor-125.png"))?;
    visible_controls(
        rt,
        &[
            "wf-section-Roles",
            "wf-section-Limits",
            "wf-section-Overrides",
            "wf-section-Defaults",
        ],
    )?;
    tap(rt, "wf-section-Defaults")?;
    visible_controls(rt, &["wf-diversity", "wf-default"])?;
    let y = rt.presented("wf-default").unwrap().0[1];
    rt.update(|_, tx| tx.focus("wf-diversity", true));
    step(rt);
    for expected in [true, false] {
        rt.key(rune::Key::Text(" ".into()).into());
        step(rt);
        let e = rt
            .state
            .workflows
            .as_ref()
            .unwrap()
            .editor
            .as_ref()
            .unwrap();
        ensure!(e.data["profile"]["require_diversity"] == expected);
        ensure!(rt.presented("wf-default").unwrap().0[1] == y);
        if expected {
            screenshot(rt, &dir.join("trails-defaults-125.png"))?;
        }
    }
    tap(rt, "wf-section-Overrides")?;
    screenshot(rt, &dir.join("trails-overrides-125.png"))?;
    tap(rt, "wf-section-Roles")?;
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "wf-model-0"));
    step(rt);
    tap(rt, "wf-model-0")?;
    rt.ime(rune::Ime::Commit("sample".into()));
    rt.set_keyboard_inset(390.);
    for _ in 0..16 {
        step(rt);
    }
    visible_controls(rt, &["wf-model-0", "flow-discard", "flow-save"])?;
    screenshot(rt, &dir.join("trails-model-keyboard.png"))?;
    rt.set_keyboard_inset(0.);
    for _ in 0..16 {
        step(rt);
    }
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "wf-parents-open"));
    step(rt);
    tap(rt, "wf-parents-open")?;
    tap(rt, "flow-choice-search")?;
    rt.ime(rune::Ime::Commit("11".into()));
    step(rt);
    tap(rt, "wf-parent-Engineering-Production-Verification-11")?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.editor.as_ref().unwrap().data["profile"]["extends"]
            == "Engineering-Production-Verification-11"
    );
    ensure!(d.profile == "Engineering-Production-Verification-10");
    rt.update(|_, tx| tx.scroll_to_instant("flow-scroll", 0., 0.));
    step(rt);
    tap(rt, "wf-section-Limits")?;
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "wf-limit-feature_calls"));
    step(rt);
    visible_controls(rt, &["wf-calls--1", "wf-calls-1"])?;
    let minus = rt.presented("wf-calls--1").unwrap().0;
    let plus = rt.presented("wf-calls-1").unwrap().0;
    ensure!(minus[1] == plus[1] && minus[2] >= 44. && plus[2] >= 44.);
    let dialog = rt.state.workflows.as_ref().unwrap();
    let standard = dialog.catalog["reviewEstimates"]["full"]["calls"]
        .as_u64()
        .context("Missing Full Review estimate")?;
    ensure!(dialog.editor.as_ref().unwrap().data["profile"]["calls"] == standard);
    for (key, expected) in [("wf-calls-1", standard + 1), ("wf-calls--1", standard)] {
        tap(rt, key)?;
        ensure!(
            rt.state
                .workflows
                .as_ref()
                .unwrap()
                .editor
                .as_ref()
                .unwrap()
                .data["profile"]["calls"]
                == expected
        );
    }
    screenshot(rt, &dir.join("trails-limit-editor-125.png"))?;
    crate::proof::android_back(rt);
    step(rt);
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .is_some_and(|d| d.editor.is_some()),
        "Android Back discarded profile and Feature"
    );
    visible_controls(rt, &["wf-keep", "wf-discard-confirm"])?;
    screenshot(rt, &dir.join("trails-discard-profile-125.png"))?;
    tap(rt, "wf-keep")?;
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .unwrap()
            .editor
            .as_ref()
            .unwrap()
            .data["profile"]["extends"]
            == "Engineering-Production-Verification-11"
    );
    tap(rt, "flow-discard")?;
    visible_controls(rt, &["wf-keep", "wf-discard-confirm"])?;
    tap(rt, "wf-discard-confirm")?;
    ensure!(focused(rt, "wf-keep"), "Repeat discarded profile");
    for _ in 0..32 {
        step(rt);
    }
    tap(rt, "wf-discard-confirm")?;
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .is_some_and(|d| d.pending.is_none() && d.draft_library()),
        "Discard depended on the host"
    );
    ensure!(focused(rt, "flow-profile-new"), "Discard lost focus");
    if rt.state.workflows.as_ref().unwrap().catalog["dynamic"] == true {
        program_preview(rt, dir)?;
        delete_program(rt, dir)?;
    }
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    tap(rt, "flow-back")?;
    visible_controls(rt, &["trail-device-mac", "flock-field-goal"])?;
    Ok(())
}

fn program_preview(rt: &mut rune::Runtime<State>, dir: &Path) -> Result<()> {
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "flow-create"));
    step(rt);
    tap(rt, "flow-create")?;
    rt.update(|_, tx| tx.scroll_to_bottom_instant("flow-scroll"));
    for _ in 0..16 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-program-125.png"))?;
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "wf-source"));
    step(rt);
    tap(rt, "wf-source")?;
    let source = rt
        .state
        .workflows
        .as_ref()
        .unwrap()
        .editor
        .as_ref()
        .unwrap()
        .data["source"]
        .as_str()
        .unwrap()
        .to_owned();
    rt.key(rune::Key::Command('a').into());
    rt.ime(rune::Ime::Commit(format!(
        "{}{source}",
        "// line\n".repeat(20)
    )));
    rt.set_keyboard_inset(390.);
    for _ in 0..20 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-source-keyboard.png"))?;
    crate::proof::input_caret_visible(rt, "wf-source")?;
    visible_controls(rt, &["wf-try", "flow-discard", "flow-save"])?;
    rt.set_viewport((256., 360.), 1.);
    rt.set_keyboard_inset(180.);
    for _ in 0..20 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-source-short.png"))?;
    crate::proof::input_caret_visible(rt, "wf-source")?;
    rt.update(|s, _| {
        s.workflows.as_mut().unwrap().error = Some(format!(
            "Cannot load /work/{}",
            "long-project-name/".repeat(14)
        ));
    });
    for _ in 0..16 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-program-error.png"))?;
    visible_controls(rt, &["wf-try", "flow-save"])?;
    ensure!(focused(rt, "wf-editor-error"));
    ensure!(rt.presented("wf-editor-error").unwrap().0[1] < 20.);
    let scroll = rt.presented("flow-scroll").unwrap().0;
    ensure!(scroll[3] >= 72., "Too little editor space: {scroll:?}");
    for key in ["wf-try", "flow-save"] {
        let (frame, _) = rt.presented(key).unwrap();
        ensure!(frame[3] >= 44. && (frame[1] + frame[3]) * rt.zoom() <= 180.5);
    }
    rt.set_keyboard_inset(0.);
    rt.set_viewport((256., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    rt.update(|_, tx| tx.scroll_to_bottom_instant("flow-scroll"));
    step(rt);
    tap(rt, "wf-input")?;
    rt.ime(rune::Ime::Commit("Analyze this text".into()));
    step(rt);
    tap(rt, "wf-try")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.detail["target"] == "input",
        "Program used hidden Review target {:?}, {:?}",
        d.detail["target"],
        d.error
    );
    ensure!(
        d.focus.text.is_empty() && d.input.text.is_empty(),
        "Program input changed launch fields"
    );
    ensure!(focused(rt, "flow-back"));
    tap(rt, "flow-start")?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.pending.is_none() && plan::active(d),
        "Repeated preview started program"
    );
    let original = d.detail.clone();
    let picker = "wf-routes-open";
    visible_controls(rt, &[picker, "flow-start"])?;
    screenshot(rt, &dir.join("trails-program-preview-125.png"))?;
    tap(rt, picker)?;
    rt.key(rune::Key::Escape.into());
    step(rt);
    ensure!(focused(rt, picker) && rt.state.workflows.as_ref().unwrap().detail == original);
    tap(rt, picker)?;
    tap(rt, "flow-choice-search")?;
    rt.ime(rune::Ime::Commit("11".into()));
    step(rt);
    rt.key(rune::Key::Enter.into());
    step(rt);
    wait(rt, |s| s.workflows.as_ref().unwrap().pending.is_none())?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.detail["profile"] == "Engineering-Production-Verification-11"
            && d.detail["input"] == original["input"]
            && d.detail["receipt"] != original["receipt"],
        "Reroute failed: {:?}",
        d.error
    );
    ensure!(d.profile == "Engineering-Production-Verification-10");
    tap(rt, "flow-start")?;
    ensure!(rt.state.workflows.as_ref().unwrap().pending.is_none());
    rt.update(|s, tx| plan::refresh(s, tx, "Missing profile"));
    wait(rt, |s| s.workflows.as_ref().unwrap().pending.is_none())?;
    for _ in 0..32 {
        step(rt);
    }
    tap(rt, "flow-start")?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.pending.is_none() && d.error.is_some() && d.refresh_required,
        "Failed reroute allowed an outdated start"
    );
    tap(rt, "wf-refresh")?;
    wait(rt, |s| s.workflows.as_ref().unwrap().pending.is_none())?;
    ensure!(!rt.state.workflows.as_ref().unwrap().refresh_required);

    rt.key(rune::Key::Escape.into());
    step(rt);
    ensure!(focused(rt, "wf-try"));
    rt.key(rune::Key::Escape.into());
    step(rt);
    visible_controls(rt, &["wf-keep", "wf-discard-confirm"])?;
    screenshot(rt, &dir.join("trails-discard-program-125.png"))?;
    for _ in 0..32 {
        step(rt);
    }
    tap(rt, "wf-discard-confirm")?;
    ensure!(focused(rt, "flow-create"));
    Ok(())
}

fn delete_program(rt: &mut rune::Runtime<State>, dir: &Path) -> Result<()> {
    let edit = "flow-edit-programs-Temporary";
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", edit));
    step(rt);
    tap(rt, edit)?;
    rt.update(|_, tx| tx.scroll_to_bottom_instant("flow-scroll"));
    for _ in 0..16 {
        step(rt);
    }
    visible_controls(rt, &["wf-delete"])?;
    tap(rt, "wf-delete")?;
    screenshot(rt, &dir.join("trails-delete-125.png"))?;
    visible_controls(rt, &["wf-keep", "wf-delete-confirm", "trail-device-mac"])?;
    tap(rt, "wf-delete-confirm")?;
    wait(rt, |s| s.workflows.as_ref().unwrap().pending.is_none())?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.catalog["config"]["programs"]["Temporary"].is_object(),
        "Repeated Delete removed program"
    );
    ensure!(focused(rt, "wf-keep"));
    crate::proof::android_back(rt);
    step(rt);
    ensure!(focused(rt, "wf-delete"));
    tap(rt, "wf-delete")?;
    for _ in 0..32 {
        step(rt);
    }
    tap(rt, "wf-delete-confirm")?;
    wait(rt, |s| s.workflows.as_ref().unwrap().pending.is_none())?;
    let d = rt.state.workflows.as_ref().unwrap();
    ensure!(
        d.catalog["config"]["programs"]["Temporary"].is_null() && d.draft_library(),
        "Delete failed: {:?}",
        d.error
    );
    Ok(())
}
