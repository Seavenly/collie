mod library;
use super::*;
use crate::proof::{focused, laptop_scale, screenshot, step, tap, visible_controls, wait};
use anyhow::{Context, Result, ensure};
use collie::server_api::Worker;
use std::path::Path;

pub(super) fn verify(
    rt: &mut rune::Runtime<State>,
    dir: &Path,
    primary: Worker,
    second: &str,
) -> Result<()> {
    let remote = Worker::start(second, Path::new("secondary/token"), || {})?;
    let pair = |remote| {
        Worker::combine(
            vec![(String::new(), primary.clone()), ("mac".into(), remote)],
            "",
        )
    };
    let worker = pair(remote.clone())?;
    rt.update(move |s, tx| {
        crate::servers::demo(s);
        s.server_worker = Some(worker);
        crate::trails_ui::open(s, tx, "", None);
    });
    wait(rt, |s| {
        s.server_worker
            .as_ref()
            .is_some_and(|w| w.supports_flock("") && w.supports_flock("mac"))
    })?;
    let workers = rt.state.server_worker.as_ref().context("Missing hosts")?;
    for server in ["", "mac"] {
        let host = workers
            .reference_host(server)
            .context("Missing reference host")?;
        ensure!(
            workers.reference_server(&host)? == server,
            "Reference selected another host"
        );
    }
    tap(rt, "trail-filters")?;
    rt.update(|s, _| crate::servers::demo_named(s, "VM", "All hosts"));
    step(rt);
    tap(rt, r#"trail-host-Some("mac")"#)?;
    ensure!(crate::trails_ui::resume(&rt.state)["host"] == "mac");
    screenshot(rt, &dir.join("trails-host-names.png"))?;
    tap(rt, "trail-host-None")?;
    // Both feeds exist before the primary's initial rows and selection arrive.
    wait(rt, |s| {
        crate::trails_ui::launch_hosts(s).count() == 2 && s.trails.trace.is_some()
    })?;
    tap(rt, "trail-filters")?;
    let before = crate::trails_ui::resume(&rt.state);
    ensure!(before["allHosts"] == true);
    laptop_scale(rt, true);
    rt.set_viewport((256., 780.), 1.);
    for _ in 0..16 {
        step(rt);
    }
    rt.update(|s, _| {
        crate::servers::demo_named(
            s,
            "Engineering-01-Production-Worker",
            "Engineering-02-Production-Worker",
        )
    });
    step(rt);
    tap(rt, "trail-filters")?;
    screenshot(rt, &dir.join("trails-filter-host-125.png"))?;
    tap(rt, "trail-filters")?;
    screenshot(rt, &dir.join("trails-long-host-125.png"))?;
    tap(rt, "trail-new")?;
    visible_controls(rt, &["trail-create-", "trail-create-mac"])?;
    let d = rt.state.workflows.as_ref().context("Missing picker")?;
    ensure!(d.pending.is_none() && d.catalog.is_null());
    screenshot(rt, &dir.join("trails-pick-host-125.png"))?;
    tap(rt, "trail-create-mac")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    let d = rt
        .state
        .workflows
        .as_ref()
        .context("Missing remote draft")?;
    ensure!(d.host == "mac" && d.catalog.is_object() && d.error.is_none());
    ensure!(
        d.catalog["config"]["profiles"]["Work"].is_null(),
        "Primary profile leaked into the remote catalog"
    );
    let dynamic = d.catalog["dynamic"] == true;
    screenshot(rt, &dir.join("trails-new-125.png"))?;
    visible_controls(
        rt,
        &[
            "trail-device-mac",
            "flock-feature",
            "flock-epic",
            if dynamic { "wf-text" } else { "wf-practice" },
            "flow-preview",
        ],
    )?;
    ensure!(
        rt.presented("trail-device-mac").unwrap().0[3] > 20.,
        "Long device name fit only one line"
    );
    rt.update(|s, _| crate::servers::demo(s));
    step(rt);
    tap(rt, "flock-epic")?;
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", "flock-story-filters"));
    for _ in 0..16 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-new-epic-125.png"))?;
    visible_controls(rt, &["flock-more", "flock-fewer", "flock-story-filters"])?;
    let minus = rt.presented("flock-fewer").unwrap().0;
    let plus = rt.presented("flock-more").unwrap().0;
    ensure!(minus[1] == plus[1] && minus[2] >= 44. && plus[2] >= 44.);
    tap(rt, "flock-story-filters")?;
    for _ in 0..24 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-stories-125.png"))?;
    visible_controls(rt, &["flock-field-only"])?;
    ensure!(
        rt.presented("flock-story-filters").unwrap().0[1]
            < rt.presented("flock-field-only").unwrap().0[1],
        "Story filters appeared above the control"
    );
    tap(rt, "flock-story-filters")?;
    rt.update(|_, tx| tx.scroll_to_instant("flow-scroll", 0., 0.));
    step(rt);
    tap(rt, "flock-feature")?;
    let profile = "flow-profile-Engineering-Production-Verification-11";
    let trigger = "flow-profiles-open";
    rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", trigger));
    step(rt);
    tap(rt, trigger)?;
    let input = "flow-choice-search";
    let y = rt.find(input).context("Missing profile search")?.1;
    tap(rt, input)?;
    rt.ime(rune::Ime::Commit("11".into()));
    step(rt);
    ensure!(
        rt.find("flow-profile-Engineering-Production-Verification-10")
            .is_none()
    );
    for _ in 0..16 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-catalog-125.png"))?;
    let filtered_y = rt.find(input).context("Missing filtered search")?.1;
    visible_controls(rt, &[profile])?;
    tap(rt, profile)?;
    ensure!(
        rt.state.workflows.as_ref().unwrap().profile == "Engineering-Production-Verification-11"
    );
    for _ in 0..12 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-profile-125.png"))?;
    visible_controls(rt, &[trigger])?;
    ensure!(focused(rt, trigger), "Profile focus lost");
    tap(rt, trigger)?;
    rt.key(rune::Key::Escape.into());
    step(rt);
    ensure!(focused(rt, trigger), "Profile focus lost on Escape");
    tap(rt, trigger)?;
    tap(rt, "flow-close")?;
    ensure!(
        focused(rt, trigger),
        "Close discarded draft, search shifted from {y} to {filtered_y}"
    );
    ensure!(
        (y - filtered_y).abs() < 1.,
        "Filtering moved the search field"
    );
    tap(rt, trigger)?;
    tap(rt, input)?;
    rt.ime(rune::Ime::Commit("nothing".into()));
    step(rt);
    ensure!((rt.find(input).unwrap().1 - y).abs() < 1.);
    rt.key(rune::Key::Enter.into());
    step(rt);
    visible_controls(rt, &[input, "flow-choice-clear"])?;
    tap(rt, "flow-choice-clear")?;
    rt.key(rune::Key::Up.into());
    for _ in 0..24 {
        step(rt);
    }
    visible_controls(rt, &[input, profile])?;
    screenshot(rt, &dir.join("trails-catalog-keys.png"))?;
    rt.key(rune::Key::Up.into());
    step(rt);
    rt.key(rune::Key::Enter.into());
    step(rt);
    ensure!(
        rt.state.workflows.as_ref().unwrap().profile == "Engineering-Production-Verification-10"
    );
    verify_drafts(rt)?;
    library::verify(rt, dir)?;
    let replacement = pair(Worker::start(second, Path::new("secondary/token"), || {})?)?;
    wait(rt, |_| replacement.supports_flock("mac"))?;
    rt.update(move |s, _| s.server_worker = Some(replacement));
    step(rt);
    ensure!(rt.find("flow-reload").is_none() && rt.find("flock-preview").is_none());
    screenshot(rt, &dir.join("trails-replaced-host.png"))?;
    rt.update(list);
    let d = rt.state.workflows.as_ref().context("Missing old draft")?;
    ensure!(
        d.pending.is_none() && d.error.is_some(),
        "Stale draft used a replacement host"
    );
    tap(rt, "flow-close")?;
    ensure!(
        focused(rt, "trail-new"),
        "Closing the picker lost New trail focus"
    );
    ensure!(
        crate::trails_ui::resume(&rt.state) == before,
        "Replacing Mac changed the primary run selection"
    );
    tap(rt, "trail-new")?;
    tap(rt, "trail-create-")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    let d = rt.state.workflows.as_ref().context("Missing local draft")?;
    ensure!(d.host.is_empty() && d.catalog["config"]["profiles"]["Work"].is_object());
    let original = pair(remote)?;
    rt.update(move |s, _| s.server_worker = Some(original));
    step(rt);
    tap(rt, "flow-reload")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    let d = rt
        .state
        .workflows
        .as_ref()
        .context("Missing primary draft")?;
    ensure!(
        d.error.is_none() && d.catalog["config"]["profiles"]["Work"].is_object(),
        "Unrelated reconnect invalidated primary draft"
    );
    // A fast Practice response replaces Preview under the very same pointer.
    let (x, y) = rt
        .find("flow-preview")
        .context("Missing practice preview")?;
    tap(rt, "flow-preview")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    for _ in 0..8 {
        step(rt);
    }
    visible_controls(rt, &["flow-start"])?;
    tap(rt, "flow-start")?;
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .is_some_and(|d| d.pending.is_none() && plan::active(d)),
        "Early Start tap submitted the preview"
    );
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    step(rt);
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .is_some_and(|d| d.pending.is_none() && plan::active(d)),
        "Repeated Preview tap left the practice preview"
    );
    for _ in 0..30 {
        step(rt);
    }
    screenshot(rt, &dir.join("trails-practice-preview.png"))?;
    tap(rt, "flow-start")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .is_some_and(|d| d.detail["id"].is_string()),
        "Practice did not start after a deliberate tap"
    );
    tap(rt, "flow-close")?;
    tap(rt, "trail-new")?;
    tap(rt, "trail-create-mac")?;
    wait(rt, |s| {
        s.workflows.as_ref().is_some_and(|d| d.pending.is_none())
    })?;
    tap(rt, "wf-library")?;
    tap(rt, "flow-profile-new")?;
    tap(rt, "wf-name")?;
    rt.ime(rune::Ime::Commit("Unsaved".into()));
    step(rt);
    rt.update(|s, _| s.server_worker = None);
    step(rt);
    tap(rt, "flow-close")?;
    visible_controls(rt, &["wf-keep", "wf-discard-confirm"])?;
    tap(rt, "wf-keep")?;
    ensure!(rt.find("flow-save").is_none());
    ensure!(
        focused(rt, "flow-close"),
        "Keep left focus in an inert form"
    );
    crate::proof::android_back(rt);
    step(rt);
    for _ in 0..32 {
        step(rt);
    }
    tap(rt, "wf-discard-confirm")?;
    ensure!(
        focused(rt, "flow-close"),
        "Discard left focus in an inert form"
    );
    ensure!(
        rt.state
            .workflows
            .as_ref()
            .is_some_and(|d| d.editor.is_none() && d.pending.is_none())
    );
    tap(rt, "flow-close")?;
    ensure!(rt.state.workflows.is_none());
    Ok(())
}

fn verify_drafts(rt: &mut rune::Runtime<State>) -> Result<()> {
    let press = |rt: &mut rune::Runtime<State>, key: &'static str| -> Result<()> {
        rt.update(|_, tx| tx.scroll_center_in_instant("flow-scroll", key));
        for _ in 0..8 {
            step(rt);
        }
        tap(rt, key)
    };
    let type_in = |rt: &mut rune::Runtime<State>, key: &'static str, text: &str| -> Result<()> {
        press(rt, key)?;
        rt.ime(rune::Ime::Commit(text.into()));
        step(rt);
        Ok(())
    };
    type_in(rt, "flock-field-repo", "/work/feature")?;
    press(rt, "flock-extra")?;
    type_in(rt, "flock-field-suite", "test-feature")?;
    press(rt, "flock-extra")?;
    press(rt, "flock-epic")?;
    let epic = flock::preview_request(rt.state.workflows.as_ref().unwrap());
    press(rt, "flock-review")?;
    press(rt, "wf-pr")?;
    type_in(rt, "flow-target", "#42")?;
    let relative = rt.state.workflows.as_ref().unwrap().checkout_pull();
    ensure!(
        epic["gate"].is_null() && !relative,
        "Unrelated Epic gate {:?}, relative Review {relative}",
        epic["gate"]
    );
    press(rt, "flock-epic")?;
    press(rt, "flock-extra")?;
    type_in(rt, "flock-field-suite", "test-epic")?;
    press(rt, "flock-extra")?;
    for (key, command) in [
        ("flock-feature", "test-feature"),
        ("flock-epic", "test-epic"),
    ] {
        press(rt, key)?;
        let request = flock::preview_request(rt.state.workflows.as_ref().unwrap());
        ensure!(
            request["gate"]["suiteCmd"] == command,
            "Changed command for {key}"
        );
    }
    press(rt, "flock-feature")?;
    Ok(())
}
