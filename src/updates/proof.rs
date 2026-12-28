//! Exercise error recovery and operation feedback through the real demo panel.
use super::*;
use crate::proof::{screenshot, step, tap};
use anyhow::{Result, ensure};
use rune::Runtime;
use std::path::Path;

pub(crate) fn mixed_hosts(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    ensure!(rt.state.demo);
    rt.update(|s, _| {
        s.updates.hosts.get_mut("").unwrap().1 =
            Err("Update service unavailable. Check Python 3.10+ and SSH permissions.".into());
    });
    step(rt);
    tap(rt, "updates-error/")?;
    screenshot(rt, &dir.join("updates-error.png"))?;
    tap(rt, "updates-retry/")?;
    ensure!(rt.find("updates-retry/").is_none());
    ensure!(rt.find("updates-install/mac").is_some());
    screenshot(rt, &dir.join("updates-retry.png"))?;

    // The device and two current hosts should fit on a folded phone without scrolling.
    rt.set_viewport((430., 620.), 1.);
    rt.update(|s, tx| {
        check(s, None, tx);
        for (_, result) in s.updates.hosts.values_mut() {
            let st = result.as_mut().unwrap();
            st.running = Some("0.1.11".into());
            st.verified = false;
            st.message = "Verified Collie Server 0.1.11".into();
        }
        s.updates.rex = Some("1.0.0".into());
    });
    for _ in 0..5 {
        step(rt);
    }
    let checks: Vec<_> = rt
        .elements()
        .iter()
        .filter(|node| node.help.as_deref() == Some("Up to date") && node.visible[3] >= 15.)
        .map(|node| node.rect[0] + node.rect[2])
        .collect();
    ensure!(
        checks.len() == 5 && checks.iter().all(|x| (x - checks[0]).abs() <= 1.),
        "Current components must be visible and aligned: {checks:?}"
    );
    screenshot(rt, &dir.join("updates-current.png"))?;
    // A server built from a checkout names its commit instead of the release checkmark.
    let set_build = |rt: &mut Runtime<State>, build: Option<&str>| {
        let build = build.map(str::to_owned);
        rt.update(move |s, _| {
            let st = s.updates.hosts.get_mut("mac").unwrap().1.as_mut().unwrap();
            st.build = build;
        });
        step(rt);
    };
    set_build(rt, Some("local 0123456789ab"));
    let current = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .filter(|node| node.help.as_deref() == Some("Up to date") && node.visible[3] >= 15.)
            .count()
    };
    ensure!(
        current(rt) == 4
            && rt.elements().iter().any(|e| e.visible[3] >= 10.
                && e.text.as_deref() == Some("0.1.11 · Local build 0123456")),
        "A local server build must replace its checkmark with the commit"
    );
    screenshot(rt, &dir.join("updates-local-build.png"))?;
    set_build(rt, None);
    ensure!(current(rt) == 5);
    let bounds = |rt: &Runtime<State>| {
        ["connection-dialog", "updates-host/", "updates-host/mac"].map(|key| {
            rt.elements()
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
                .rect
        })
    };
    let current = bounds(rt);
    let (_pending, rx) = mpsc::channel();
    rt.update(move |s, _| {
        s.updates.pending = Some(rx);
        s.updates.hosts.clear();
        s.updates.releases.clear();
        s.updates.rex = None;
        s.updates.note = "Checking releases…".into();
    });
    for _ in 0..5 {
        step(rt);
    }
    screenshot(rt, &dir.join("updates-loading.png"))?;
    let loading = bounds(rt);
    ensure!(
        loading == current,
        "Updates moved: {loading:?} → {current:?}"
    );
    rt.update(|s, tx| {
        check(s, None, tx);
        s.updates.hosts.get_mut("").unwrap().1 = Err("No response".into());
        s.updates.note = "Release check failed".into();
        s.updates.catalog_error = Some("Could not reach GitHub Releases".into());
        s.updates.releases.clear();
        s.updates.rex = None;
    });
    step(rt);
    ensure!(
        rt.find("updates-retry/").is_some() && bounds(rt) == current,
        "Failed checks moved the dialog: {:?}",
        bounds(rt)
    );
    screenshot(rt, &dir.join("updates-failed.png"))?;
    tap(rt, "updates-catalog-error")?;
    ensure!(rt.find("updates-catalog-error/content").is_some());
    tap(rt, "connection-close")?;
    crate::proof::laptop_scale(rt, true);
    ensure!((rt.zoom() - 1.25).abs() < 0.01);
    rt.set_viewport((360., 780.), 1.);
    rt.update(|s, tx| {
        crate::command_ui::navigation::clear_size_confirmation(s);
        crate::connection_ui::check_updates(s, tx);
        retry(s, "", tx);
        let release = json!({
            "schema":1, "tag":"android-v1.0.0","commit":"a".repeat(40),"versionCode":999,
            "assets":[{"name":"collie-android-1.0.0-arm64-v8a.apk","sha256":"b".repeat(64),"bytes":61515236},
                {"name":"collie-android-1.0.0-arm64-v8a.apk.gz","sha256":"c".repeat(64),"bytes":28397909}]
        });
        s.updates.releases[1] = serde_json::from_value(release).unwrap();
    });
    step(rt);
    ensure!(rt.find("update-device").is_some());
    ensure!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref().is_some_and(|v| v.contains("28.4 MB")))
    );
    screenshot(rt, &dir.join("updates-apk.png"))?;
    tap(rt, "connection-close")?;
    crate::proof::laptop_scale(rt, false);
    ensure!((rt.zoom() - 1.).abs() < 0.01);
    rt.set_viewport((1240., 780.), 1.);
    rt.update(|s, tx| {
        crate::command_ui::navigation::clear_size_confirmation(s);
        crate::connection_ui::check_updates(s, tx);
        retry(s, "", tx);
    });
    step(rt);

    // Keep the simulated worker alive until the locked state has been rendered.
    let (_sender, rx) = mpsc::channel();
    rt.update(move |s, _| {
        s.updates.active = plan(s, "mac", false);
        s.updates.operation = Some(rx);
        s.updates
            .outcomes
            .push(("VM".into(), "Updated to 0.1.11".into()));
        let st = s.updates.hosts.get_mut("mac").unwrap().1.as_mut().unwrap();
        st.busy = true;
        st.message = "Installing and checking service health".into();
    });
    step(rt);
    tap(rt, "updates-Preview")?;
    ensure!(!rt.state.command.update_preview());
    screenshot(rt, &dir.join("updates-progress.png"))?;
    rt.update(|s, tx| {
        s.updates = Default::default();
        check(s, None, tx);
    });
    step(rt);
    Ok(())
}
