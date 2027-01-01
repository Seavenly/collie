//! Native first-frame, focus and safe area checks for transient feedback and dialogs.
use super::*;
use crate::command_ui::navigation;

pub(super) fn run(mut state: State, dir: &Path) -> Result<()> {
    state.last_server_read = Some(0);
    Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses[0].state = "done".into();
    let mut issues = Vec::new();
    let size = (360.0, 780.0);
    let spec = rune::AppSpec {
        families: ("Inter", "ui-monospace"),
        poll: Some(poll),
        on_key: Some(crate::client_key),
        ..rune::AppSpec::new("Collie status motion", size, crate::init, |s, cx| {
            ui::view_for_device(s, cx, true)
        })
    };
    let mut rt = rune::App::new(spec)
        .init(move || state)
        .headless_runtime(size, Env::new(true, 1.0));
    cpu_boot::attach_text(&mut rt.text.atlas);
    for (route, width, instant, reduced) in [
        ("short", 360.0, false, false),
        ("instant", 360.0, true, false),
        ("narrow", 256.0, false, false),
        ("hinge", 590.0, false, false),
        ("reduced", 360.0, false, true),
    ] {
        rt.set_viewport((width, 780.0), 1.0);
        rt.set_system_reduced_motion(reduced);
        if route == "hinge" {
            rt.set_display_features([rune::DisplayFeature::hinge(
                [278.0, 0.0, 20.0, 780.0],
                rune::DisplayFeatureOrientation::Vertical,
                rune::DisplayFeatureState::Flat,
            )]);
        } else {
            rt.set_display_features([]);
        }
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        // The same notice may be set by a background update or alongside
        // immediate focus changes. Both paths should have the same entrance.
        rt.update(|s, tx| {
            if instant {
                tx.instant();
            }
            navigation::set_feedback(
                s,
                "The file could not be uploaded. Reconnect to Rex and try again.".into(),
                tx,
            );
        });
        let mut trace = Vec::new();
        for n in 0..12 {
            rt.frame(1.0 / 60.0);
            let (rect, alpha) = rt
                .presented("navigation-feedback-overlay")
                .context("Missing notification")?;
            if n == 0 || n == 11 {
                capture_presented(&mut rt, &dir.join(format!("status-{route}-{n}.png")))?;
            }
            if n == 11 {
                visible_controls(&rt, &["navigation-feedback-overlay", "navigation-feedback"])?;
                if route == "narrow" {
                    ensure!(rect[3] > 32.0, "Long message did not wrap");
                }
                let left = if route == "hinge" { 298.0 } else { 0.0 };
                if rect[0] < left || rect[0] + rect[2] > width + 0.5 {
                    issues.push(format!("{route} outside viewport {rect:?}"));
                }
            }
            trace.push((100.0 * alpha).round() as i32);
        }
        println!("{route} {trace:?}");
        if trace[11] != 100
            || (reduced && trace[0] != 100)
            || (!reduced && trace[0] >= 100)
            || !trace.windows(2).all(|p| p[0] <= p[1])
        {
            issues.push(format!("{route} bad entrance {trace:?}"));
        }
        rt.update(|s, tx| {
            navigation::poll_feedback(s, Instant::now() + Duration::from_secs(4), tx);
        });
        let mut exit = Vec::new();
        for _ in 0..9 {
            rt.frame(1.0 / 60.0);
            exit.push(
                rt.presented("navigation-feedback-overlay")
                    .map_or(0, |(_, a)| (a * 100.0).round() as i32),
            );
        }
        println!("{route} exit {exit:?}");
        if exit[8] != 0
            || (!reduced && exit[0] == 0)
            || (reduced && exit[0] != 0)
            || !exit.windows(2).all(|p| p[0] >= p[1])
        {
            issues.push(format!("{route} bad dismissal {exit:?}"));
        }
    }
    upload_progress(&mut rt, dir)?;
    phone_commands(&mut rt, dir)?;
    search_alerts(&mut rt, dir)?;
    connection(&mut rt, dir, &mut issues)?;
    dialogs(&mut rt, dir, &mut issues)?;
    settings(&mut rt, dir, &mut issues)?;
    terminal_info(&mut rt, dir)?;
    task_resources(&mut rt, dir)?;
    persistent_notice(&mut rt, dir)?;
    ensure!(issues.is_empty(), "{issues:#?}");
    Ok(())
}

fn upload_progress(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    use collie::worker::UploadStatus;

    rt.set_viewport((320., 640.), 1.);
    let mut sender = None;
    rt.update(|s, _| sender = Some(crate::terminal::file_upload::fixture(s)));
    let sender = sender.context("Upload fixture")?;
    step(rt);
    for (status, expected, name) in [
        (UploadStatus::Sending { sent: 12_000_000, total: 32_000_000 }, "37% of 32.0 MB", "sending"),
        (UploadStatus::Confirming, "confirm the file", "confirming"),
    ] {
        sender.send(status)?;
        step(rt);
        ensure!(rt.elements().iter().any(|node| node.key.as_deref() == Some("navigation-feedback")
            && node.text.as_deref().is_some_and(|text| text.contains(expected))), "Missing {expected}");
        capture_presented(rt, &dir.join(format!("upload-{name}.png")))?;
        if name == "sending" {
            for trigger in ["mobile-sessions", "mobile-details"] {
                tap(rt, trigger)?;
                for _ in 0..18 { step(rt); }
                capture_presented(rt, &dir.join(format!("upload-{trigger}.png")))?;
                ensure!(rt.find("navigation-feedback").is_none(), "Upload obscures {trigger}");
                android_back(rt);
                for _ in 0..18 { step(rt); }
            }
            visible_controls(rt, &["navigation-feedback", "upload-progress"])?;
            rt.set_viewport((195., 640.), 1.);
            rt.set_keyboard_inset(460.);
            for _ in 0..12 { step(rt); }
            let area = |rt: &Runtime<State>, key: &str| rt.presented(key)
                .map(|(rect, _)| rect).with_context(|| key.to_owned());
            let toolbar = area(rt, "terminal-context-toolbar")?;
            let input = area(rt, "compact-terminal-input")?;
            let before = area(rt, "navigation-feedback-overlay")?;
            for sent in [320_000, 12_000_000, 32_000_000] {
                sender.send(UploadStatus::Sending { sent, total: 32_000_000 })?;
                step(rt);
                let bounds = area(rt, "navigation-feedback-overlay")?;
                capture_presented(rt, &dir.join(format!("upload-keyboard-{sent}.png")))?;
                ensure!(before == bounds && bounds[1] >= toolbar[1] + toolbar[3]
                    && bounds[1] + bounds[3] <= input[1],
                    "Upload moved or obscured controls: {before:?} {bounds:?}, {toolbar:?}, {input:?}");
            }
            rt.set_keyboard_inset(0.);
            rt.set_viewport((320., 640.), 1.);
            for _ in 0..12 { step(rt); }
        }
    }
    rt.update(|s, _| s.today.open = true);
    step(rt);
    ensure!(!rt.elements().iter().any(|node| node.key.as_deref() == Some("navigation-feedback")
        && node.visible[2] > 0.), "Command file progress followed the user into Today");
    rt.update(|s, _| s.today.open = false);
    step(rt);
    drop(sender);
    step(rt);
    visible_controls(rt, &["notice-dismiss"])?;
    capture_presented(rt, &dir.join("upload-interrupted.png"))?;
    tap(rt, "notice-dismiss")?;
    let mut receiver = None;
    rt.update(|s, _| receiver = Some(crate::terminal::file_upload::fixture(s)));
    let receipt = receiver.context("Second upload")?;
    tap(rt, "mobile-sessions")?;
    for _ in 0..18 { step(rt); }
    receipt.send(UploadStatus::Finished(Ok(())))?;
    for _ in 0..12 { step(rt); }
    capture_presented(rt, &dir.join("upload-complete-drawer.png"))?;
    ensure!(rt.find("navigation-feedback").is_none(), "Completion obscured Sessions");
    android_back(rt);
    for _ in 0..18 { step(rt); }
    capture_presented(rt, &dir.join("upload-complete.png"))?;
    ensure!(rt.elements().iter().any(|el| el.key.as_deref() == Some("navigation-feedback")
        && el.text.as_deref() == Some("File path pasted in Claude Code")));
    let mut next = None;
    rt.update(|s, _| next = Some(crate::terminal::file_upload::fixture(s)));
    let next = next.context("Following upload")?;
    next.send(UploadStatus::Sending { sent: 5_000_000, total: 10_000_000 })?;
    for _ in 0..10 { step(rt); }
    capture_presented(rt, &dir.join("upload-consecutive.png"))?;
    visible_controls(rt, &["upload-progress"])?;
    next.send(UploadStatus::Finished(Ok(())))?;
    step(rt);
    rt.update(|s, tx| { navigation::poll_feedback(s, Instant::now() + Duration::from_secs(5), tx); });
    for _ in 0..18 { step(rt); }
    Ok(())
}

fn dialogs(rt: &mut Runtime<State>, dir: &Path, issues: &mut Vec<String>) -> Result<()> {
    let mut time = 0.0;
    for reduced in [false, true] {
        rt.set_system_reduced_motion(reduced);
        rt.set_viewport((412., 800.), 1.);
        for _ in 0..18 {
            rt.frame(1. / 60.);
        }
        for (trigger, field) in [
            ("show-finder", "finder-input"),
            ("finder-commands", "palette-query"),
            ("palette-close", ""),
        ] {
            let (x, y) = rt
                .find(trigger)
                .with_context(|| format!("Missing {trigger}"))?;
            rt.touch(1, rune::TouchPhase::Started, x, y, time);
            rt.frame(1. / 60.);
            rt.touch(1, rune::TouchPhase::Ended, x, y, time + 0.05);
            time += 1.;
            let mut trace = Vec::new();
            let mut field_rect = None;
            for frame in 0..14 {
                rt.frame(1. / 60.);
                if !field.is_empty() {
                    let (rect, alpha) = rt
                        .presented(field)
                        .with_context(|| format!("Missing {field}"))?;
                    ensure!(
                        alpha > 0.999 && *field_rect.get_or_insert(rect) == rect,
                        "{field} moved or faded during entry {rect:?} {alpha}"
                    );
                    ensure!(
                        rt.presented_focus_key() == Some(field),
                        "Focus lost at {trigger}"
                    );
                }
                let alpha = rt.presented("dialog-backdrop-0").map_or(0.0, |(_, a)| a);
                trace.push((alpha * 100.).round() as i32);
                if !reduced && matches!(frame, 0 | 4 | 13) {
                    capture_presented(rt, &dir.join(format!("{trigger}-{frame}.png")))?;
                }
            }
            println!("{trigger} reduced={reduced} {trace:?}");
            let expected = match trigger {
                "show-finder" => {
                    trace[13] == 100
                        && (reduced || trace[0] < 100)
                        && trace.windows(2).all(|p| p[0] <= p[1])
                }
                "palette-close" => {
                    trace[13] == 0
                        && (reduced || trace[0] > 0)
                        && trace.windows(2).all(|p| p[0] >= p[1])
                }
                _ => trace.iter().all(|&a| a == 100),
            };
            if !expected || (reduced && trace[0] != trace[13]) {
                issues.push(format!("{trigger} reduced={reduced} {trace:?}"));
            }
        }
    }
    Ok(())
}

fn persistent_notice(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let warning = "Could not save this setting. Collie will retry the write after the connection returns. The last change is still held in memory. The other windows have not received this update yet.";
    rt.set_system_reduced_motion(false);
    rt.set_viewport((256., 640.), 1.);
    rt.update(|s, tx| {
        tx.focus("mobile-details", true);
        navigation::poll_feedback(s, Instant::now() + Duration::from_secs(5), tx);
        s.notice = warning.into();
    });
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    capture_presented(rt, &dir.join("notice-narrow.png"))?;
    ensure!(focused(rt, "mobile-details"), "A new warning stole toolbar focus");
    let overlay = "collie-notice-overlay";
    let dismiss = "notice-dismiss";
    let (x, y) = rt.find("mobile-details").context("Details trigger")?;
    rt.touch(71, rune::TouchPhase::Started, x, y, 12.);
    rt.frame(1. / 60.);
    rt.touch(71, rune::TouchPhase::Ended, x, y, 12.05);
    for _ in 0..18 {
        rt.frame(1. / 60.);
    }
    capture_presented(rt, &dir.join("notice-drawer.png"))?;
    ensure!(
        rt.find("compact-drawer").is_some() && rt.presented(overlay).is_none(),
        "A persistent message covers the open drawer"
    );
    android_back(rt);
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    ensure!(rt.state.notice == warning);
    visible_controls(rt, &[overlay, dismiss])?;
    let (button, _) = rt.presented(dismiss).context("Notice dismissal")?;
    ensure!(button[2] >= 44. && button[3] >= 44.);
    let text = |rt: &Runtime<State>| {
        rt.presented("collie-notice")
            .context("Notice text")
            .map(|(r, _)| r)
    };
    let scroll = navigation::notice_scroll_key(warning);
    let full = text(rt)?;
    let (bounds, _) = rt.presented(&scroll).context("Full notice viewport")?;
    ensure!(full[3] <= bounds[3] + 1., "Unnecessary scrolling: {full:?} in {bounds:?}");
    rt.set_keyboard_inset(380.);
    for _ in 0..20 { rt.frame(1. / 60.); }
    capture_presented(rt, &dir.join("notice-keyboard.png"))?;
    let original = text(rt)?;
    let (compact, _) = rt.presented(overlay).context("Compact notice")?;
    ensure!(compact[3] <= 72. && compact[1] + compact[3] <= 260.);
    let (x, y) = rt.find(&scroll).context("Message scroller")?;
    rt.touch(72, rune::TouchPhase::Started, x, y + 12., 13.);
    rt.touch(72, rune::TouchPhase::Moved, x, y - 100., 13.1);
    rt.touch(72, rune::TouchPhase::Ended, x, y - 100., 13.2);
    for _ in 0..40 {
        rt.frame(1. / 60.);
    }
    let last = text(rt)?;
    let (frame, _) = rt.presented(&scroll).context("Notice viewport")?;
    ensure!(
        last[1] < original[1] - 6. && last[1] + last[3] <= frame[1] + frame[3] + 1.,
        "End of message unreachable: {original:?} -> {last:?} in {frame:?}"
    );
    capture_presented(rt, &dir.join("notice-scroll-end.png"))?;
    rt.update(|s, _| s.notice = warning.into());
    step(rt);
    ensure!((text(rt)?[1] - last[1]).abs() <= 1., "Same warning lost its reading position");
    rt.update(|s, _| s.notice = format!("Connection interrupted. {warning}"));
    for _ in 0..20 { rt.frame(1. / 60.); }
    capture_presented(rt, &dir.join("notice-replacement.png"))?;
    let replacement = text(rt)?;
    ensure!((replacement[1] - original[1]).abs() <= 1.,
        "Replacement warning opened partway down: {original:?} -> {replacement:?}");
    tap(rt, dismiss)?;
    ensure!(rt.state.notice.is_empty() && rt.find(dismiss).is_none());
    rt.set_keyboard_inset(0.);
    rt.update(|s, _| s.notice = crate::SELECTION_PENDING_STATUS.into());
    for _ in 0..12 {
        rt.frame(1. / 60.);
    }
    ensure!(
        rt.find(dismiss).is_none(),
        "A pending switch should remain visible"
    );
    println!(
        "PASS notice scrolls, yields to drawers, clears safely and keeps pending switches visible"
    );
    Ok(())
}

fn settings(rt: &mut Runtime<State>, dir: &Path, issues: &mut Vec<String>) -> Result<()> {
    rt.set_viewport((360., 780.), 1.);
    rt.set_system_reduced_motion(false);
    step(rt);
    tap(rt, "show-finder")?;
    tap(rt, "finder-commands")?;
    for query in ["", "rename", "theme"] {
        if !query.is_empty() {
            rt.ime(rune::Ime::Commit(query.into()));
        }
        for width in [195., 256., 320., 390., 740.] {
            rt.set_viewport((width, 780.), 1.);
            step(rt);
            let name = if query.is_empty() { "all" } else { query };
            capture_presented(rt, &dir.join(format!("palette-{name}-{width}.png")))?;
            if query == "theme" {
                let swatch = |id| {
                    rt.presented(&format!("palette-swatches/theme-{id}"))
                        .map(|(bounds, _)| bounds[0])
                        .context("Expected a theme swatch")
                };
                ensure!(swatch("moon")? == swatch("graphite")?, "Misaligned theme at {width}");
            } else if query == "rename" {
                visible_controls(rt, &["palette-title/rename"])?;
            }
            for node in rt.elements() {
                if node.text_cut && node.key.as_deref().is_some_and(|key| key.starts_with("palette-title/")) {
                    issues.push(format!("Command cut at {width}: {:?}", node.text));
                }
            }
        }
        if !query.is_empty() {
            tap(rt, "palette-clear")?;
        }
    }
    rt.set_viewport((360., 780.), 1.);
    step(rt);
    rt.ime(rune::Ime::Commit("interface settings".into()));
    step(rt);
    tap(rt, "palette-command/interface-settings")?;
    rt.update(|s, _| crate::command_ui::traffic::fixture(s, 128_600_000, 120));
    let rect = |rt: &Runtime<State>, key: &str| {
        rt.presented(key)
            .with_context(|| format!("Missing {key}"))
            .map(|(rect, _)| rect)
    };
    for (n, (width, reduced)) in [(360., false), (360., true), (540., false), (540., true)]
        .into_iter()
        .enumerate()
    {
        rt.set_system_reduced_motion(reduced);
        rt.set_viewport((width, 780.), 1.);
        for _ in 0..18 {
            rt.frame(1. / 60.);
        }
        capture_presented(rt, &dir.join(format!("settings-{n}.png")))?;
        let size = rect(rt, "ui-scale-up")?;
        if size[3] < 44. {
            issues.push(format!("Touch controls {width} {size:?}"));
        }
        let left = rect(rt, "terminal-prefix-toggle")?;
        let right = rect(rt, "panel-key-hints")?;
        for (key, column) in [("data-saver", left), ("saver-metered", right)] {
            let bounds = rect(rt, key)?;
            ensure!(
                bounds[0] == column[0] && bounds[2] == column[2] && bounds[3] >= 44.,
                "{key} should align with profile controls at {width}"
            );
        }
        let start = rect(rt, "data-saver/thumb")?;
        let refresh = rect(rt, "data-refresh")?;
        let (x, y) = rt.find("data-saver").context("Data saver")?;
        let time = 7. + n as f64;
        rt.touch(80, rune::TouchPhase::Started, x, y, time);
        rt.frame(1. / 60.);
        rt.touch(80, rune::TouchPhase::Ended, x, y, time + 0.05);
        let mut trace = Vec::new();
        let mut shift = 0.0_f32;
        for _ in 0..14 {
            rt.frame(1. / 60.);
            let thumb = rect(rt, "data-saver/thumb")?;
            trace.push(((thumb[0] - start[0]).abs() * 100.).round() as i32);
            shift = shift
                .max((thumb[1] - start[1]).abs())
                .max((rect(rt, "data-refresh")?[1] - refresh[1]).abs());
        }
        println!("Settings {width} reduced={reduced} shift={shift} {trace:?}");
        if trace[13] != 1200
            || (reduced && trace[0] != 1200)
            || (!reduced && trace[0] >= 1200)
            || !trace.windows(2).all(|p| p[0] <= p[1])
            || shift > 0.5
        {
            issues.push(format!(
                "Settings {width} reduced={reduced} shift={shift} {trace:?}"
            ));
        }
    }
    rt.set_viewport((195., 780.), 1.);
    step(rt);
    capture_presented(rt, &dir.join("settings-narrow.png"))?;
    tap(rt, "shortcut-theme")?;
    capture_presented(rt, &dir.join("settings-narrow-theme.png"))?;
    rt.key(rune::Key::Escape.into());
    step(rt);
    for width in [195., 256., 320., 360., 540.] {
        rt.set_viewport((width, 780.), 1.);
        step(rt);
        rt.update(|_, tx| tx.scroll_to_bottom("shortcut-settings-controls"));
        step(rt);
        let keys = ["data-measure", "data-refresh"];
        visible_controls(rt, &keys)?;
        let controls =
            |rt: &Runtime<State>| -> Result<_> { Ok([rect(rt, keys[0])?, rect(rt, keys[1])?]) };
        let before = controls(rt)?;
        if before[0][1] != before[1][1] {
            issues.push(format!("Measurement actions separated at {width}"));
        }
        capture_presented(rt, &dir.join(format!("measure-{width}-start.png")))?;
        tap(rt, keys[0])?;
        rt.update(|s, _| crate::command_ui::traffic::fixture(s, 129_000_000, 330));
        step(rt);
        visible_controls(rt, &keys)?;
        let tree = rt.accessibility_json().to_string();
        ensure!(tree.contains("114.3 KB per minute on average"));
        ensure!(tree.contains("Metered") && tree.contains("Unmetered") && tree.contains("50.0 KB"));
        visible_controls(rt, &["data-networks"])?;
        let share = |title| rect(rt, &format!("traffic-share-{title}")).map(|r| r[2]);
        ensure!((share("Rex")? - 2. * share("Collie")?).abs() < 2.);
        ensure!((share("Unmetered")? - 4. * share("Metered")?).abs() < 3.);
        ensure!(share("Updates")? == 0.);
        capture_presented(rt, &dir.join(format!("measure-{width}-clear.png")))?;
        let after = controls(rt)?;
        if before != after {
            issues.push(format!(
                "Measurement at {width} moved {before:?} -> {after:?}"
            ));
        }
        tap(rt, keys[0])?;
        rt.update(|s, _| crate::command_ui::traffic::fixture(s, 128_600_000, 120));
    }
    rt.set_viewport((320., 320.), 1.);
    rt.update(|_, tx| tx.focus("close-shortcuts", true));
    step(rt);
    let revision = rt.state.terminal_interaction_revision;
    for (key, target) in [
        (rune::Key::Home, "shortcut-theme"),
        (rune::Key::End, "data-measure"),
        (rune::Key::Home, "shortcut-theme"),
    ] {
        rt.key(key.into());
        for _ in 0..10 {
            step(rt);
        }
        visible_controls(rt, &[target])?;
        ensure!(revision == rt.state.terminal_interaction_revision);
    }
    println!("PASS Home and End navigate Settings without sending terminal input");
    rt.set_viewport((360., 780.), 1.);
    step(rt);
    tap(rt, "shortcut-settings")?;
    tap(rt, "shortcut-filter")?;
    for (width, inset) in [(360., 0.), (320., 410.), (195., 590.)] {
        rt.set_viewport((width, 780.), 1.);
        rt.set_keyboard_inset(inset);
        step(rt);
        let field = rect(rt, "shortcut-filter")?;
        for (name, text) in [("one", "terminal output"), ("none", " xyz"), ("clear", "")] {
            if text.is_empty() {
                tap(rt, "clear-shortcut-filter")?;
            } else {
                rt.ime(rune::Ime::Commit(text.into()));
            }
            step(rt);
            capture_presented(rt, &dir.join(format!("shortcuts-{width}-{name}.png")))?;
            let tree = rt.accessibility_json().to_string();
            ensure!(tree.contains("No matching shortcuts") == (name == "none"));
            ensure!(rt.find("clear-shortcut-filter").is_some() == !text.is_empty());
            let after = rect(rt, "shortcut-filter")?;
            if field != after {
                issues.push(format!("Shortcut filter moved at {width}/{name} {field:?} -> {after:?}"));
            }
        }
    }
    rt.set_keyboard_inset(0.);
    step(rt);
    android_back(rt);
    if rt.find("shortcut-settings-controls").is_none() || !focused(rt, "shortcut-settings") {
        issues.push("Back from Shortcuts lost the parent Settings dialog".into());
    } else {
        return_on(rt, "shortcut-settings")?;
        if !focused(rt, "shortcut-filter") {
            issues.push("Keyboard navigation to Shortcuts left the search field unfocused".into());
        }
        rt.ime(rune::Ime::Commit("terminal output".into()));
        step(rt);
        ensure!(rt.find("clear-shortcut-filter").is_some());
        rt.key(rune::Key::Escape.into());
        step(rt);
        ensure!(focused(rt, "shortcut-settings"));
        tap(rt, "close-shortcuts")?;
    }
    Ok(())
}

fn connection(rt: &mut Runtime<State>, dir: &Path, issues: &mut Vec<String>) -> Result<()> {
    rt.set_viewport((412., 840.), 1.);
    rt.set_system_reduced_motion(true);
    step(rt);
    tap(rt, "mobile-details")?;
    visible_controls(rt, &["connection-details", "show-agent-usage"])?;
    screenshot(rt, &dir.join("connection-entry.png"))?;
    tap(rt, "connection-details")?;
    rt.update(|s, _| crate::connection_ui::preview_device_actions(s));
    for (width, inset) in [(412., 0.), (932., 286.), (256., 592.), (195., 650.)] {
        rt.set_viewport((width, 840.), 1.);
        rt.set_keyboard_inset(inset);
        step(rt);
        screenshot(rt, &dir.join(format!("connection-{width}.png")))?;
        visible_controls(
            rt,
            &["connection-close", "server-settings-home", "server-add"],
        )?;
        ensure!(rt.find("connection-check-updates").is_none());
        if width >= 330. {
            visible_controls(rt, &["server-settings/"])?;
        }
        if let Some(([_, _, _, h], _)) = rt.presented("connection-close")
            && h < 44.
        {
            issues.push(format!(
                "Connection close touch target is {h} pt at {width}"
            ));
        }
    }
    rt.set_keyboard_inset(0.);
    rt.set_viewport((412., 840.), 1.);
    step(rt);
    tap(rt, "server-settings-home")?;
    tap(rt, "settings-updates")?;
    rt.update(|s, _| crate::connection_ui::preview_device_actions(s));
    step(rt);
    visible_controls(rt, &["updates-Stable", "updates-Preview"])?;
    ensure!(rt.find("updates-more/").is_none(), "Terminal-only hosts cannot roll back");
    screenshot(rt, &dir.join("updates-phone.png"))?;
    tap(rt, "connection-close")?;
    if rt.state.compact_drawer.is_some() {
        android_back(rt);
    }
    tap(rt, "show-finder")?;
    tap(rt, "finder-commands")?;
    rt.ime(rune::Ime::Commit("connection".into()));
    step(rt);
    screenshot(rt, &dir.join("connection-search.png"))?;
    tap(rt, "palette-command/connection")?;
    step(rt);
    visible_controls(rt, &["connection-close"])?;
    android_back(rt);
    ensure!(rt.find("connection-dialog").is_none());
    Ok(())
}

fn phone_commands(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.set_system_reduced_motion(true);
    for width in [195., 256.] {
        rt.set_viewport((width, 760.), 1.);
        step(rt);
        tap(rt, "show-finder")?;
        rt.set_keyboard_inset(460.);
        step(rt);
        for (query, clear, switch) in [
            ("finder-input", "finder-clear", "finder-commands"),
            ("palette-query", "palette-clear", "palette-tasks"),
        ] {
            let bounds = rt.presented(query).context("Narrow search field")?.0;
            rt.ime(rune::Ime::Commit("rename".into()));
            step(rt);
            screenshot(rt, &dir.join(format!("{query}-{width}.png")))?;
            visible_controls(rt, &[query, clear, switch])?;
            let end = rt.presented(clear).context("Clear button")?.0[0];
            ensure!(end - bounds[0] >= 100., "Narrow {query} edit area {}", end - bounds[0]);
            tap(rt, clear)?;
            tap(rt, switch)?;
        }
        tap(rt, "finder-close")?;
        rt.set_keyboard_inset(0.);
        step(rt);
    }
    for width in [390., 280.] {
        rt.set_viewport((width, 760.), 1.);
        step(rt);
        tap(rt, "show-finder")?;
        tap(rt, "finder-commands")?;
        rt.set_keyboard_inset(570.);
        step(rt);
        screenshot(rt, &dir.join(format!("commands-{width}.png")))?;
        let (list, _) = rt.presented("palette-results").context("Commands list")?;
        ensure!((list[3] - 100.0).abs() < 1.0, "Expected two whole rows above the keyboard: {list:?}");
        rt.ime(rune::Ime::Commit("toggle".into()));
        step(rt);
        screenshot(rt, &dir.join(format!("commands-toggle-{width}.png")))?;
        visible_controls(rt, &["palette-query", "palette-close", "palette-tasks",
            "palette-command/sidebar", "palette-command/inspector"])?;
        ensure!(rt.find("palette-hint/sidebar").is_some() == (width >= 390.0));
        tap(rt, "palette-close")?;
        rt.set_keyboard_inset(0.);
        step(rt);
    }
    println!("PASS Commands fits a folded screen above a tall keyboard");
    Ok(())
}

fn search_alerts(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.set_system_reduced_motion(true);
    rt.set_viewport((360., 760.), 1.);
    rt.update(|s, _| {
        s.last_server_read = Some(0);
        s.attention.notifications = (0..60)
            .map(|i| collie::server_api::Notification {
                id: format!("n{i}"),
                target: None,
                agent: None,
                agent_archived_at: None,
                pr: None,
                question: (i == 46).then(|| "demo-q".into()),
                day: None,
                title: if i == 46 {
                    "Review the search panel".into()
                } else {
                    format!("Build {i} completed")
                },
                body: if i == 46 {
                    "Is the device layout ready?".into()
                } else {
                    "Check the changes".into()
                },
                level: "info".into(),
                source: "agent".into(),
                at: 0,
                dismissed: (i == 50).then_some(1),
            })
            .collect();
    });
    let terminal = rt.state.snapshot.selected.clone();
    rt.key(palette_chord());
    step(rt);
    rt.paste("search alerts");
    step(rt);
    tap(rt, "palette-command/search-notifications")?;
    step(rt);
    ensure!(focused(rt, "notification-query"));
    android_back(rt);
    ensure!(rt.state.show_notifications && rt.find("notification-query").is_none());
    tap(rt, "close-notifications")?;
    ensure!(rt.state.snapshot.selected == terminal);
    rt.key(palette_chord());
    step(rt);
    rt.paste("open notifications");
    step(rt);
    tap(rt, "palette-command/notifications")?;
    step(rt);
    ensure!(rt.state.show_notifications && rt.find("notification-query").is_none());
    screenshot(rt, &dir.join("inbox-many.png"))?;
    tap(rt, "notification-search")?;
    ensure!(focused(rt, "notification-query"));
    rt.set_keyboard_inset(480.);
    step(rt);
    rt.ime(rune::Ime::Commit("REVIEW device".into()));
    step(rt);
    visible_controls(
        rt,
        &[
            "notification-row/n46",
            "notification-query",
            "notification-clear",
        ],
    )?;
    ensure!(rt.find("notification-row/n0").is_none());
    ensure!(rt.find("notification-dismiss-all").is_none());
    visible_controls(rt, &["notification-filter"])?;
    screenshot(rt, &dir.join("inbox-filtered.png"))?;
    ensure!(rt.find("notification-expand/n46").is_none());
    let mut query_y = None;
    for (width, height) in [(195., 303.), (195., 265.), (360., 305.), (360., 220.)] {
        rt.set_viewport((width, 760.), 1.);
        rt.set_keyboard_inset(760. - height);
        for _ in 0..8 { step(rt); }
        screenshot(rt, &dir.join(format!("inbox-{width}-{height}.png")))?;
        visible_controls(rt, &["notification-query", "notification-row/n46", "notification-dismiss/n46"])?;
        let y = rt.find("notification-query").unwrap().1;
        ensure!((y - *query_y.get_or_insert(y)).abs() < 1., "Search moved on keyboard resize");
        visible_controls(rt, &["notification-all", "notification-needs-you", "notification-filter"])?;
        ensure!((rt.find("notification-all").unwrap().1 - rt.find("notification-filter").unwrap().1).abs() < 1.);
    }
    rt.set_keyboard_inset(480.);
    step(rt);
    rt.update(|s, _| {
        let event = &mut s.attention.notifications[46];
        s.attention.agents.push(serde_json::from_value(json!({
            "id":"reviewer", "provider":"claude", "title":"Fold polish",
            "session":"session:demo", "block":"block:demo", "starting":false
        })).unwrap());
        event.agent = Some("reviewer".into());
        event.body = "Is the device layout ready for review on both the folded and unfolded screens?".into();
        event.at = crate::ui::unix_time().saturating_sub(300);
    });
    rt.set_viewport((195., 760.), 1.);
    rt.set_keyboard_inset(0.);
    step(rt);
    screenshot(rt, &dir.join("inbox-narrow-request.png"))?;
    let original = rt.state.attention.notifications[46].clone();
    rt.update(|s, _| {
        let event = &mut s.attention.notifications[46];
        event.title = "Review the search panel before enabling the new navigation for all agents".into();
        event.body = "Is the device layout ready for review on both the folded and unfolded screens? See src/command_ui/worktrees/branches.rs for the last change. Can I publish this branch?".into();
    });
    step(rt);
    screenshot(rt, &dir.join("inbox-request-preview.png"))?;
    visible_controls(rt, &["notification-expand/n46"])?;
    let detail_height = |rt: &Runtime<State>| {
        rt.elements().iter().find(|el| el.key.as_deref() == Some("notification-body/n46")).unwrap().rect[3]
    };
    let preview = detail_height(rt);
    tap(rt, "notification-expand/n46")?;
    step(rt);
    screenshot(rt, &dir.join("inbox-request-expanded.png"))?;
    ensure!(detail_height(rt) > preview && rt.state.show_notifications
        && rt.state.attention.notifications[46].dismissed.is_none()
        && rt.state.notification_search.as_ref().unwrap().text == "REVIEW device",
        "Expanding a notification should reveal the whole message in place");
    for width in [740., 1160., 195.] {
        rt.set_viewport((width, 760.), 1.);
        for _ in 0..6 { step(rt); }
        visible_controls(rt, &["notification-expand/n46", "notification-title/n46", "notification-body/n46"])?;
        ensure!(rt.state.expanded_notifications.contains("n46"));
        ensure!(rt.elements().iter().filter(|node| matches!(node.key.as_deref(),
            Some("notification-title/n46" | "notification-body/n46"))).all(|node| !node.text_cut));
        screenshot(rt, &dir.join(format!("inbox-expanded-{width}.png")))?;
    }
    rt.update(|_, tx| tx.focus("notification-expand/n46", true));
    step(rt);
    rt.key(Key::Enter.into());
    step(rt);
    ensure!(rt.state.expanded_notifications.is_empty() && detail_height(rt) == preview);
    rt.update(|s, _| s.attention.notifications[46] = original);
    step(rt);
    visible_controls(rt, &["notification-agent/n46", "notification-dismiss/n46"])?;
    ensure!(!rt.accessibility_json().to_string().contains("No action"));
    tap(rt, "notification-clear")?;
    rt.paste("POLISH");
    step(rt);
    visible_controls(rt, &["notification-row/n46"])?;
    ensure!(rt.find("notification-row/n0").is_none());
    tap(rt, "notification-clear")?;
    rt.paste("REVIEW device");
    step(rt);
    rt.update(|s, _| {
        let event = &mut s.attention.notifications[46];
        s.attention.agents.retain(|a| a.id != "reviewer");
        event.agent = None;
        event.body = "Is the device layout ready?".into();
        event.at = 0;
    });
    rt.set_viewport((360., 760.), 1.);
    step(rt);
    rt.set_keyboard_inset(580.);
    step(rt);
    visible_controls(
        rt,
        &[
            "notification-query",
            "notification-search-done",
            "notification-row/n46",
        ],
    )?;
    screenshot(rt, &dir.join("inbox-filtered-short.png"))?;
    tap(rt, "notification-clear")?;
    ensure!(focused(rt, "notification-query"));
    for _ in 0..6 { step(rt); }
    screenshot(rt, &dir.join("inbox-many-above-keyboard.png"))?;
    visible_controls(rt, &["notification-filter", "notification-title/n0"])?;
    rt.key(Key::Text("d".into()).into());
    step(rt);
    ensure!(
        accessibility_node(&rt.accessibility_json(), "notification-query").unwrap()["value"] == "d"
    );
    android_back(rt);
    ensure!(rt.state.show_notifications && rt.find("notification-query").is_none());
    rt.set_keyboard_inset(0.);
    step(rt);
    visible_controls(rt, &["notification-dismiss-all"])?;
    tap(rt, "close-notifications")?;
    rt.set_viewport((1152., 800.), 1.);
    rt.update(|s, tx| s.open_notifications(tx));
    step(rt);
    rt.key(Key::Text("/".into()).into());
    step(rt);
    ensure!(focused(rt, "notification-query"));
    rt.paste("Build 50");
    step(rt);
    ensure!(rt.find("notification-row/n50").is_none());
    tap(rt, "notification-filter")?;
    visible_controls(rt, &["notification-row/n50"])?;
    screenshot(rt, &dir.join("inbox-history.png"))?;
    rt.key(Key::Text("D".into()).into());
    step(rt);
    ensure!(
        rt.state
            .attention
            .notifications
            .iter()
            .filter(|n| n.dismissed.is_none())
            .count()
            == 59
    );
    tap(rt, "notification-search-done")?;
    tap(rt, "close-notifications")?;
    rt.update(|s, _| {
        s.show_dismissed = false;
        s.attention.notifications.clear();
    });
    println!("PASS notification search, History, keyboard, Back and hidden bulk dismissal");
    Ok(())
}

fn terminal_info(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.set_system_reduced_motion(true);
    rt.set_viewport((412., 800.), 1.);
    rt.update(|s, _| s.last_server_read = None);
    step(rt);
    ensure!(!rt.state.server_expected());
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    tap(rt, "mobile-details")?;
    visible_controls(rt, &["show-agent-usage", "inspector-terminal-details"])?;
    screenshot(rt, &dir.join("terminal-only-details.png"))?;
    visible_controls(rt, &["rename-space", "copy-working-directory"])?;
    tap(rt, "inspector-terminal-details")?;
    ensure!(rt.find("copy-working-directory").is_none());
    tap(rt, "inspector-terminal-details")?;
    for width in [412., 280., 256., 195.] {
        rt.set_viewport((width, 800.), 1.);
        step(rt);
        screenshot(rt, &dir.join(format!("terminal-info-{width}.png")))?;
        let elements = rt.elements();
        let heading = elements.iter().find(|node| node.text.as_deref() == Some("Working directory"))
            .context("Working directory label")?.rect;
        let copy = rt.presented("copy-working-directory").context("Copy path")?.0;
        if width <= 256. {
            let path = rt.presented("terminal-working-path").context("Working path")?.0;
            ensure!(path[1] >= heading[1] + heading[3] && copy[1] >= path[1] + path[3],
                "Keep the directory with its label: {heading:?} {path:?} {copy:?}");
        }
        for key in [
            "inspector-terminal-details",
            "rename-space",
            "copy-working-directory",
        ] {
            visible_controls(rt, &[key])?;
            let (bounds, _) = rt.presented(key).context("Terminal info action")?;
            ensure!(
                bounds[2] >= 44. && bounds[3] >= 44.,
                "Small touch target {key} at {width}: {bounds:?}"
            );
        }
    }
    tap(rt, "copy-working-directory")?;
    screenshot(rt, &dir.join("terminal-path-copied.png"))?;
    ensure!(clipboard.text().as_deref().map(String::as_str) == Some("~/projects/native-workspace"));
    ensure!(rt.find("navigation-feedback").is_some(), "Copy path needs visible confirmation");
    rt.update(|s, tx| {
        navigation::poll_feedback(s, Instant::now() + Duration::from_secs(4), tx);
    });
    step(rt);
    ensure!(rt.find("navigation-feedback").is_none());
    rt.set_viewport((412., 800.), 1.);
    step(rt);
    tap(rt, "inspector-terminal-details")?;
    tap(rt, "show-agent-usage")?;
    visible_controls(rt, &["usage-close", "usage-connection"])?;
    screenshot(rt, &dir.join("terminal-only-usage.png"))?;
    tap(rt, "usage-connection")?;
    visible_controls(rt, &["connection-close"])?;
    ensure!(rt.find("usage-close").is_none());
    visible_controls(rt, &["server-toggle", "server-diagnostics"])?;
    android_back(rt);
    visible_controls(rt, &["usage-close", "usage-connection"])?;
    android_back(rt);
    if rt.state.compact_drawer.is_some() {
        android_back(rt);
    }
    rt.set_viewport((932., 650.), 1.);
    step(rt);
    if !rt.state.command.inspector() {
        tap(rt, "toggle-inspector")?;
    }
    visible_controls(rt, &["show-agent-usage", "inspector-terminal-details"])?;
    tap(rt, "show-agent-usage")?;
    visible_controls(rt, &["usage-close", "usage-connection"])?;
    android_back(rt);
    rt.update(|s, _| s.last_server_read = Some(0));
    step(rt);
    println!(
        "PASS terminal-only connection keeps Usage visible through a fold and offers a connection check"
    );
    Ok(())
}

fn task_resources(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.set_system_reduced_motion(true);
    rt.set_viewport((412., 800.), 1.);
    let url = "https://example.org/fold/layout";
    let path = "/workspace/review/mobile-layout.html";
    rt.update(|s, _| {
        s.last_server_read = Some(0);
        s.attention.agents.push(
            serde_json::from_value(json!({
                "id":"editor", "provider":"claude", "title":"Fold design review",
                "session":"session:demo", "block":"block:demo", "starting":false
            }))
            .unwrap(),
        );
        s.attention.task_links.push(collie::server_api::TaskLink {
            id: "doc".into(),
            agent: "editor".into(),
            title: "Mobile layout notes".into(),
            url: url.into(),
        });
        s.attention.task_pages.push(collie::server_api::TaskPage {
            agent: "editor".into(),
            path: path.into(),
            seen: 0,
            modified: 0,
        });
    });
    step(rt);
    tap(rt, "mobile-details")?;
    tap(rt, "task-pages")?;
    tap(rt, "task-links")?;
    let mut problems = Vec::new();
    for width in [412., 256.] {
        rt.set_viewport((width, 800.), 1.);
        step(rt);
        screenshot(rt, &dir.join(format!("task-resources-{width}.png")))?;
        for key in [
            "task-page/0/open",
            "task-link/doc/open",
            "task-page-copy/0",
            "task-link-copy/doc",
            "task-link-remove/doc",
            "task-link-add",
            "task-link-url",
            "task-link-label",
        ] {
            visible_controls(rt, &[key])?;
            let (r, alpha) = rt
                .presented(key)
                .with_context(|| format!("Missing {key}"))?;
            if alpha < 0.5 || r[2] < 44. || r[3] < 44. || r[0] < 0. || r[0] + r[2] > width + 0.5 {
                problems.push(format!("{key} at {width}: {r:?}"));
            }
        }
    }
    ensure!(
        problems.is_empty(),
        "Task actions are too small: {problems:?}"
    );
    tap(rt, "task-link-url")?;
    rt.ime(rune::Ime::Commit("https://example.org/review".into()));
    rt.set_keyboard_inset(380.);
    for _ in 0..8 { step(rt); }
    screenshot(rt, &dir.join("task-link-keyboard.png"))?;
    visible_controls(rt, &["task-link-url", "task-link-label", "task-link-add"])?;
    tap(rt, "task-link-label")?;
    rt.ime(rune::Ime::Commit("Review notes".into()));
    step(rt);
    ensure!(focused(rt, "task-link-label"));
    for width in [1100., 390., 256.] {
        rt.set_viewport((width, 800.), 1.);
        for _ in 0..8 { step(rt); }
        screenshot(rt, &dir.join(format!("task-link-keyboard-{width}.png")))?;
        visible_controls(rt, &["task-link-url", "task-link-label", "task-link-add"])?;
        ensure!(focused(rt, "task-link-label"), "Lost link label focus at {width}");
    }
    rt.set_keyboard_inset(0.);
    step(rt);
    rt.update(|_, tx| tx.scroll_to_instant("inspector-activity-scroll", 0., 0.));
    step(rt);
    rt.update(|s, _| {
        s.attention
            .task_links
            .iter_mut()
            .find(|l| l.id == "doc")
            .unwrap()
            .title = "Mobile layout notes and review follow-up for the next iteration".into();
    });
    step(rt);
    let title = rt
        .presented("task-link/doc/open")
        .context("Missing link title")?
        .0;
    ensure!(title[3] > 44.0, "Long link should wrap above its actions");
    screenshot(rt, &dir.join("task-resources-wrapped.png"))?;
    for (key, expected) in [("task-page-copy/0", path), ("task-link-copy/doc", url)] {
        tap(rt, key)?;
        ensure!(clipboard.text().as_deref().map(String::as_str) == Some(expected));
    }
    if !Path::new(path).exists() {
        tap(rt, "task-page/0/open")?;
        visible_controls(rt, &["navigation-feedback"])?;
        screenshot(rt, &dir.join("task-resources-missing.png"))?;
    }
    rt.update(|s, tx| {
        navigation::poll_feedback(s, Instant::now() + Duration::from_secs(4), tx);
    });
    tap(rt, "task-links")?;
    tap(rt, "task-pages")?;
    question_choices(rt, dir)?;
    rt.update(|s, _| {
        s.attention.agents.retain(|a| a.id != "editor");
        s.attention.task_links.clear();
        s.attention.task_pages.clear();
    });
    println!("PASS task resources expose full touch actions and copy the exact path or URL");
    Ok(())
}

fn question_choices(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.update(|s, _| {
        s.attention.questions.push(serde_json::from_value(json!({
            "id":"rollout", "agent":"editor", "session":"session:demo", "block":"block:demo",
            "body":"How should we release the notification fix?",
            "details":{
                "context":"The staged rollout can be reverted.",
                "groups":[{"heading":"Release strategy", "options":[
                    {"label":"Canary rollout", "text":"Start with 5% of devices and check for errors.", "recommended":true},
                    {"label":"Immediate release", "text":"Update all devices.", "recommended":false}
                ]}]
            }
        })).unwrap());
    });
    step(rt);
    open_question_card(rt, "rollout")?;
    for width in [390., 256.] {
        rt.set_viewport((width, 800.), 1.);
        step(rt);
        screenshot(rt, &dir.join(format!("question-choices-{width}.png")))?;
        visible_controls(rt, &["question-body/rollout", "question-advice/rollout/0/0",
            "question-reply/rollout", "question-copy/rollout", "question-resolve/rollout"])?;
        let nodes = rt.elements();
        let words = nodes.iter().find(|node| node.text.as_deref().is_some_and(|text| text.starts_with("Start with 5%")))
            .context("Missing option description")?;
        ensure!(words.rect[2] >= 100. && words.rect[0] + words.rect[2] <= width,
            "Option description squeezed between label and recommendation: {:?}", words.rect);
    }
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    tap(rt, "question-copy/rollout")?;
    ensure!(clipboard.text().as_deref().map(String::as_str) == Some(concat!(
        "How should we release the notification fix?\n\nThe staged rollout can be reverted.\n\n",
        "Release strategy\n- Canary rollout (recommended) - Start with 5% of devices and check for errors.",
        "\n- Immediate release - Update all devices."
    )));
    tap(rt, "question-reply/rollout")?;
    for _ in 0..6 { step(rt); }
    ensure!(focused(rt, "compact-terminal-input"), "Reply should focus the current draft");
    ensure!(rt.state.compact_drawer.is_none());
    rt.update(|s, _| s.attention.questions.retain(|q| q.id != "rollout"));
    Ok(())
}
