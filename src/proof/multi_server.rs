//! Drives the production registry, Rex workers and launcher across cold starts.
use super::*;
use crate::{server_id, servers};

fn shows(s: &State, marker: &str) -> bool {
    s.snapshot
        .frame
        .as_ref()
        .is_some_and(|f| f.contents().contains(marker))
}

#[track_caller]
fn wait(rt: &mut Runtime<State>, check: impl Fn(&State) -> bool) -> Result<()> {
    let caller = std::panic::Location::caller();
    super::wait(rt, check).with_context(|| {
        let s = &rt.state;
        format!(
            "{caller} active={} sessions={} interactive={} notice={} frame={:?}",
            servers::active(s),
            s.snapshot.sessions.len(),
            s.snapshot.interactive,
            s.notice,
            s.snapshot.frame.as_ref().map(|f| f.contents())
        )
    })
}

pub(super) fn run(rt: &mut Runtime<State>, dir: &Path, phase: &str) -> Result<()> {
    let socket = std::env::var("COLLIE_SECOND_SOCKET")?;
    if matches!(phase, "add" | "motion") {
        wait(rt, |s| shows(s, "FIRST"))?;
        ensure!(!servers::multiple(&rt.state));
        let config = servers::Config {
            name: "Office".into(),
            socket,
            server_url: std::env::var("COLLIE_SECOND_HQ_URL")?,
            token_file: std::env::var("COLLIE_SECOND_HQ_TOKEN_FILE")?,
            ..Default::default()
        };
        servers::save_with_style(&mut rt.state, None, config.clone(),
            servers::Style { tint: 1, icon: 1 })?;
        ensure!(
            servers::save(
                &mut rt.state,
                None,
                servers::Config {
                    name: "Duplicate".into(),
                    ..config
                }
            )
            .is_err()
        );
        wait(rt, |s| s.snapshot.sessions.len() == 2 && shows(s, "FIRST"))?;
        let owner = servers::list(&rt.state)[1].id.clone();
        wait(rt, |s| {
            s.attention.agents.len() == 2
                && s.archive.agents.len() == 2
                && s.attention.notifications.len() == 4
        })?;
        if phase == "motion" {
            // Switching Rex workers publishes a new snapshot in the same frame.
            rt.poll = Some(poll);
            rt.set_touch_controls(true);
            rt.set_viewport((390., 800.), 1.);
            rt.update(|s, tx| s.begin_launch(tx));
            let remote = format!("launch-server/{owner}");
            let mut time = 0.;
            super::drawer_motion::slide(rt, &mut time, dir, "launch-server/", &remote, false)?;
            wait(rt, |s| shows(s, "SECOND"))?;
            super::drawer_motion::slide(rt, &mut time, dir, &remote, "launch-server/", false)?;
            wait(rt, |s| shows(s, "FIRST"))?;
            println!("PASS live server selection motion in both directions");
            return Ok(());
        }
        ensure!(servers::portable_links_ready(&rt.state));
        let first = &rt.state.attention.agents[0];
        let second = &rt.state.attention.agents[1];
        ensure!(
            first.id != second.id && server_id::local(&first.id) == server_id::local(&second.id)
        );
        let note = server_id::qualify(&owner, &"3".repeat(32));
        let brief = server_id::qualify(&owner, &"4".repeat(32));
        rt.set_viewport((390.0, 840.0), 1.0);
        rt.update(|s, tx| s.open_notifications(tx));
        step(rt);
        screenshot(rt, &dir.join("shared-alerts.png"))?;
        ensure!(
            rt.find(&format!("notification-today/{brief}")).is_none(),
            "An Office brief offered to open the primary host's unrelated edition"
        );
        ensure!(
            rt.find(&format!("notification-today/{}", "4".repeat(32)))
                .is_some()
        );
        tap(rt, "notification-search")?;
        rt.paste("oFfiCE ready");
        step(rt);
        screenshot(rt, &dir.join("office-alerts.png"))?;
        ensure!(
            rt.elements()
                .iter()
                .any(|item| item.key.as_deref() == Some("notification-all/count")
                    && item.text.as_deref() == Some("1")),
            "Notification count should match the filtered list"
        );
        let dismiss = format!("notification-dismiss/{note}");
        visible_controls(rt, &[&dismiss, &format!("notification-agent/{note}")])?;
        ensure!(
            rt.find(&format!("notification-row/{}", "3".repeat(32)))
                .is_none()
        );
        ensure!(rt.find(&format!("notification-row/{brief}")).is_none());
        rt.set_viewport((280.0, 740.0), 1.0);
        rt.set_keyboard_inset(510.0);
        step(rt);
        screenshot(rt, &dir.join("office-short.png"))?;
        visible_controls(rt, &[&dismiss, &format!("notification-agent/{note}")])?;
        tap(rt, &dismiss)?;
        wait(rt, |s| {
            s.attention.notifications.len() == 3
                && s.attention
                    .notifications
                    .iter()
                    .any(|event| event.id == "3".repeat(32))
        })?;
        ensure!(
            focused(rt, "notification-query"),
            "Lost search focus after the final filtered alert"
        );
        rt.set_keyboard_inset(0.0);
        step(rt);
        tap(rt, "notification-search-done")?;
        tap(rt, "close-notifications")?;
        rt.set_viewport((1280.0, 840.0), 1.0);
        step(rt);
        println!("PASS notification search, dismissal and brief actions respect the server");
        let home_archive = "2".repeat(32);
        let remote_archive = server_id::qualify(&owner, &home_archive);
        tap(rt, "show-finder")?;
        rt.paste("oFfiCe completed");
        step(rt);
        visible_controls(rt, &[&format!("finder-archived/{remote_archive}")])?;
        ensure!(rt.find(&format!("finder-archived/{home_archive}")).is_none());
        screenshot(rt, &dir.join("archive-finder.png"))?;
        tap(rt, "finder-close")?;
        if !rt.state.command.inspector() {
            tap(rt, "toggle-inspector")?;
        }
        select_inspector_panel(rt, "inspector-archive")?;
        tap(rt, "archive-search")?;
        rt.paste("oFfiCe completed");
        step(rt);
        visible_controls(rt, &[&format!("archive-row/{remote_archive}")])?;
        ensure!(rt.find(&format!("archive-row/{home_archive}")).is_none());
        tap(rt, "archive-clear")?;
        visible_controls(rt, &[
            &format!("archive-row/{home_archive}"),
            &format!("archive-row/{remote_archive}"),
        ])?;
        tap(rt, "sidebar-archive-toggle")?;
        visible_controls(rt, &[
            &format!("sidebar-archive/{home_archive}"),
            &format!("sidebar-archive/{remote_archive}"),
        ])?;
        screenshot(rt, &dir.join("archive-servers.png"))?;
        tap(rt, "sidebar-archive-toggle")?;
        select_inspector_panel(rt, "inspector-activity")?;
        println!("PASS archived tasks retain their server in search and the shared list");
        servers::make_primary(&mut rt.state, &owner)?;
        wait(rt, |s| {
            s.attention.agents.len() == 2 && s.archive.agents.len() == 2
        })?;
        rt.update(|s, tx| s.open_notifications(tx));
        step(rt);
        screenshot(rt, &dir.join("office-primary.png"))?;
        ensure!(rt.find(&format!("notification-today/{brief}")).is_some());
        ensure!(
            rt.find(&format!("notification-today/{}", "4".repeat(32)))
                .is_none()
        );
        tap(rt, "close-notifications")?;
        let space = rt
            .state
            .snapshot
            .sessions
            .iter()
            .find(|space| server_id::server_of(&space.session_id) == owner)
            .context("missing remote space")?;
        let remote = crate::Target {
            session: space.session_id.clone(),
            block: space.blocks[0].block_id.clone(),
        };
        {
            // Both live servers run in the same fixture directory.
            let catalog = crate::command_ui::Catalog::new(&rt.state);
            let path = &space.blocks[0].cwd;
            ensure!(!path.is_empty() && rt.state.snapshot.sessions.iter()
                .all(|session| session.blocks[0].cwd == *path), "Expected matching checkout paths");
            for session in rt.state.snapshot.sessions.iter() {
                let expected = crate::Target {
                    session: session.session_id.clone(),
                    block: session.blocks[0].block_id.clone(),
                };
                let actual = crate::command_ui::repositories::checkout_targets(&catalog, &expected).remove(path.as_str());
                ensure!(actual.as_ref() == Some(&expected),
                    "Worktree reuse crossed Rex hosts: {actual:?} instead of {expected:?}");
            }
            println!("PASS identical worktree paths reuse the terminal on the selected Rex host");
        }
        let sender = crate::terminal::file_upload::fixture(&mut rt.state);
        let home_name = servers::name(&rt.state, "").context("home name")?.to_owned();
        rt.update(|s, tx| s.open_terminal(&remote, tx));
        wait(rt, |s| shows(s, "SECOND"))?;
        sender.send(collie::worker::UploadStatus::Finished(Ok(())))?;
        for _ in 0..12 { step(rt); }
        screenshot(rt, &dir.join("upload-complete-switched.png"))?;
        let expected = format!("File path pasted in {home_name} · Same task");
        ensure!(rt.elements().iter().any(|el| el.key.as_deref() == Some("navigation-feedback")
            && el.text.as_deref() == Some(&expected)), "Expected upload receipt for {expected}");
        rt.update(|s, tx| {
            crate::command_ui::navigation::poll_feedback(s, Instant::now() + Duration::from_secs(5), tx);
        });
        rt.update(|s, tx| crate::command_ui::order::set_pinned(s, &remote.block, true, tx));
        step(rt);
        command(rt, "owner-check")?;
        wait(rt, |s| shows(s, "owner-check"))?;
        tap_sidebar_option(rt, "show-repos")?;
        ensure!(rt.elements().iter().any(|item| {
            item.key.as_deref() == Some("repo-picker-status")
                && item.text.as_deref().is_some_and(|text| text.contains("Office"))
        }), "The repository picker should identify the selected Rex server");
        expect_element(rt, "repo-picker-error")?;
        ensure!(rt.elements().iter().any(|item| item.text.as_deref()
            .is_some_and(|text| text.contains("Enter a full path"))));
        screenshot(rt, &dir.join("repo-picker-office.png"))?;
        let original_viewport = rt.window_viewport();
        rt.set_touch_controls(true);
        rt.set_viewport((340., 640.), 1.);
        rt.set_keyboard_inset(474.);
        step(rt);
        screenshot(rt, &dir.join("repo-picker-office-keyboard.png"))?;
        visible_controls(rt, &["repo-picker-input", "repo-picker-close", "repo-picker-refresh", "repo-picker-error"])?;
        let result = rt.elements().into_iter().filter_map(|node| node.key)
            .find(|key| key.starts_with("repo-picker-result/")).context("Missing local fallback")?;
        visible_controls(rt, &[&result])?;
        ensure!(rt.elements().iter().any(|item| item.key.as_deref() == Some("repo-picker-status")
            && item.text.as_deref().is_some_and(|text| text.contains("Office"))),
            "Short keyboard view lost the selected server");
        ensure!(focused(rt, "repo-picker-input"));
        tap(rt, "repo-picker-refresh")?;
        expect_element(rt, "repo-picker-result//projects/office-repo")?;
        ensure!(rt.find("repo-picker-error").is_none());
        screenshot(rt, &dir.join("repo-picker-office-recovered.png"))?;
        ensure!(focused(rt, "repo-picker-input"), "Rescan dropped search focus");
        let tree = rt.accessibility_json();
        let field = accessibility_node(&tree, "repo-picker-input").context("Missing search field")?;
        ensure!(field["activeDescendant"] == result, "Rescan moved the selection");
        rt.ime(rune::Ime::Commit("office".into()));
        step(rt);
        visible_controls(rt, &["repo-picker-clear", "repo-picker-result//projects/office-repo"])?;
        ensure!(rt.find(&result).is_none());
        println!("PASS repository discovery retains the host and recovers on Rescan above the keyboard");
        rt.set_keyboard_inset(0.);
        rt.set_viewport(original_viewport, 1.);
        rt.set_touch_controls(false);
        step(rt);
        tap(rt, "repo-picker-close")?;
        ensure!(shows(&rt.state, "SECOND"));
        screenshot(rt, &dir.join("unified.png"))?;
        rt.set_touch_controls(true);
        rt.set_viewport((195., 740.), 1.);
        step(rt);
        let alerts = rt.state.toast_ids.clone();
        ensure!(!alerts.is_empty());
        tap(rt, "mobile-sessions")?;
        for width in [195., 256., 390.] {
            rt.set_viewport((width, 740.), 1.);
            for _ in 0..18 { step(rt); }
            screenshot(rt, &dir.join(format!("unified-{width}.png")))?;
            ensure!(rt.find("notification-toasts").is_none());
            ensure!(rt.state.toast_ids == alerts);
            let badges: Vec<_> = rt.elements().iter()
                .filter(|el| el.key.as_deref().is_some_and(|key| key.starts_with("task-server/")))
                .map(|el| (el.text.clone(), el.text_cut)).collect();
            ensure!(badges.len() == 2 && badges.iter().all(|(_, cut)| !cut), "{badges:?}");
        }
        tap(rt, "close-compact-drawer")?;
        for _ in 0..18 { step(rt); }
        ensure!(rt.state.toast_ids == alerts && rt.find("notification-toasts").is_some());
        for width in [195., 256., 320., 390., 740.] {
            rt.set_viewport((width, 740.), 1.);
            for _ in 0..18 { step(rt); }
            screenshot(rt, &dir.join(format!("active-host-{width}.png")))?;
            let elements = rt.elements();
            for key in ["terminal-task-title", "terminal-server"] {
                let item = elements.iter().find(|item| item.key.as_deref() == Some(key))
                    .with_context(|| format!("Missing {key} at {width}"))?;
                ensure!(!item.text_cut && item.rect[0] + item.rect[2] <= width,
                    "{key} clipped at {width}: {:?}", item.rect);
            }
        }
        let home = servers::config(&rt.state, "")?;
        let office = servers::config(&rt.state, &owner)?;
        servers::save(&mut rt.state, Some(""), servers::Config {
            name: "Development host 01".into(), ..home.clone()
        })?;
        servers::save(&mut rt.state, Some(&owner), servers::Config {
            name: "Development host 02".into(), ..office.clone()
        })?;
        laptop_scale(rt, true);
        ensure!((rt.zoom() - 1.25).abs() < 0.01);
        for width in [320., 390., 500.] {
            rt.set_viewport((width, 800.), 1.);
            for _ in 0..18 { step(rt); }
            screenshot(rt, &dir.join(format!("long-host-{width}.png")))?;
            for key in ["terminal-task-title", "terminal-server"] {
                ensure!(rt.elements().iter().any(|el| el.key.as_deref() == Some(key)
                    && !el.text_cut && el.visible[2] >= el.rect[2] - 0.5),
                    "Lost {key} at 125% on {width}");
            }
            tap(rt, "mobile-sessions")?;
            for _ in 0..18 { step(rt); }
            screenshot(rt, &dir.join(format!("long-sessions-{width}.png")))?;
            let elements = rt.elements();
            let badges: Vec<_> = elements.iter()
                .filter(|el| el.key.as_deref().is_some_and(|key| key.starts_with("task-server/")))
                .collect();
            ensure!(badges.len() == 2 && badges.iter().all(|el| el.visible[2] >= 63.),
                "Use the drawer width to size server labels at {width}");
            if width == 320. {
                servers::save(&mut rt.state, Some(""), servers::Config {
                    name: "Development workstation east 01".into(), ..home.clone()
                })?;
                rt.set_viewport((244., 820.), 1.);
                for _ in 0..18 { step(rt); }
                tap(rt, "sidebar-archive-toggle")?;
                for _ in 0..18 { step(rt); }
                screenshot(rt, &dir.join("long-archive-list.png"))?;
                for id in [&home_archive, &remote_archive] {
                    let key = format!("sidebar-archive-provider/{id}");
                    ensure!(rt.elements().iter().any(|el| el.key.as_deref() == Some(&key)
                        && !el.text_cut && el.visible[2] >= el.rect[2] - 0.5),
                        "Archived provider obscured on {id}");
                }
                tap(rt, "sidebar-archive-toggle")?;
                tap(rt, "close-compact-drawer")?;
                for _ in 0..18 { step(rt); }
                tap(rt, "mobile-details")?;
                for _ in 0..18 { step(rt); }
                select_inspector_panel(rt, "inspector-archive")?;
                for _ in 0..18 { step(rt); }
                screenshot(rt, &dir.join("long-archive-details.png"))?;
                for id in [&home_archive, &remote_archive] {
                    let key = format!("archive-provider/{id}");
                    ensure!(rt.elements().iter().any(|el| el.key.as_deref() == Some(&key)
                        && !el.text_cut && el.text.as_deref() == Some("Codex")),
                        "The server name clipped the provider on {id}");
                }
                select_inspector_panel(rt, "inspector-activity")?;
                rt.set_viewport((width, 800.), 1.);
                for _ in 0..18 { step(rt); }
            }
            tap(rt, "close-compact-drawer")?;
            for _ in 0..18 { step(rt); }
        }
        servers::save(&mut rt.state, Some(&owner), servers::Config {
            name: "Development workstation east 02".into(), ..office.clone()
        })?;
        for width in [244., 320., 390., 1040.] {
            rt.set_viewport((width, 820.), 1.);
            for _ in 0..18 { step(rt); }
            tap(rt, "show-finder")?;
            rt.set_keyboard_inset(if width < 500. { 400. } else { 0. });
            for _ in 0..18 { step(rt); }
            screenshot(rt, &dir.join(format!("long-finder-{width}.png")))?;
            rt.paste("completed");
            for _ in 0..18 { step(rt); }
            screenshot(rt, &dir.join(format!("long-finder-archive-{width}.png")))?;
            let results = rt.elements();
            for (id, suffix) in [(&home_archive, "01"), (&remote_archive, "02")] {
                let field = |part: &str| {
                    let key = format!("finder-{part}/{id}");
                    results.iter().find(|el| el.key.as_deref() == Some(&key))
                        .with_context(|| format!("Missing {key} at {width}"))
                };
                let host = field("server")?;
                let status = field("context")?;
                let note = field("note")?;
                ensure!(host.visible[2] >= 55. && host.text.as_deref().is_some_and(|s| s.ends_with(suffix)));
                ensure!(status.visible[2] >= 48. && status.text.as_deref().is_some_and(|s| s.starts_with("Archived")));
                ensure!(note.visible[2] >= 32. && note.text.as_deref() == Some("Check deployment logs"));
            }
            tap(rt, "finder-close")?;
            rt.set_keyboard_inset(0.);
        }
        laptop_scale(rt, false);
        servers::save(&mut rt.state, Some(""), home)?;
        servers::save(&mut rt.state, Some(&owner), office)?;
        rt.set_touch_controls(false);
        rt.set_viewport(original_viewport, 1.);
        step(rt);
        wait(rt, |s| shows(s, "SECOND"))?;
        visible_controls(
            rt,
            &["connection-details", "show-agent-usage", "show-finder"],
        )?;
        tap(rt, "show-agent-usage")?;
        for (current, stale) in [("62% used", "17% used"), ("17% used", "62% used")] {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                step(rt);
                let tree = rt.accessibility_json().to_string();
                ensure!(
                    !tree.contains(stale),
                    "Usage leaked across server selection"
                );
                if tree.contains(current) {
                    break;
                }
                ensure!(Instant::now() < deadline, "Missing account usage {current}");
                std::thread::sleep(Duration::from_millis(20));
            }
            if current == "62% used" {
                screenshot(rt, &dir.join("usage.png"))?;
                tap(rt, "usage-server/")?;
            }
        }
        tap(rt, "usage-close")?;
        ensure!(shows(&rt.state, "owner-check") && servers::active(&rt.state) == owner);
        rt.update(|s, tx| s.begin_shell_launch(tx));
        step(rt);
        ensure!(rt.state.launch.server == owner);
        screenshot(rt, &dir.join("launch.png"))?;
        rt.set_touch_controls(true);
        tap(rt, "choose-codex")?;
        for width in [320., 390., 432.] {
            rt.set_viewport((width, 630.), 1.);
            step(rt);
            visible_controls(rt, &[
                "launch-server/", &format!("launch-server/{owner}"),
                "choose-claude", "choose-codex", "choose-shell",
            ])?;
            let ([_, top, _, height], _) = rt.presented("launch-actions").context("Launch footer")?;
            for key in ["launch-cancel", "launch-start"] {
                let ([_, y, _, h], _) = rt.presented(key).context("Launch action")?;
                ensure!(h >= 44. && y - top >= 9.5 && top + height - y - h >= 9.5,
                    "{key} needs a full touch target and vertical padding at {width}");
            }
            screenshot(rt, &dir.join(format!("launch-hosts-{width}.png")))?;
        }
        rt.set_viewport(original_viewport, 1.);
        rt.set_touch_controls(false);
        step(rt);
        tap(rt, "choose-shell")?;
        // Simulate losing the selected destination while the form is open.
        rt.update(|s, _| s.launch.server.clear());
        step(rt);
        visible_controls(rt, &["launch-unavailable"])?;
        rt.update(|s, tx| s.submit_launch(tx));
        step(rt);
        ensure!(rt.state.launch.open && !rt.state.launch.pending && rt.state.launch.error.is_none());
        rt.update(|s, _| s.launch.server = owner.to_string());
        step(rt);
        ensure!(rt.find("launch-unavailable").is_none());
        tap(rt, "launch-server/")?;
        wait(rt, |s| shows(s, "FIRST"))?;
        ensure!(rt.state.launch.server.is_empty() && rt.state.launch.session.is_none());
        ensure!(!shows(&rt.state, "owner-check"));
        let local = rt.state.snapshot.selected.clone().context("Local space")?;
        ensure!(server_id::server_of(&local.session).is_empty());
        screenshot(rt, &dir.join("launch-switched.png"))?;
        tap(rt, "launch-destination")?;
        ensure!(!rt.state.launch.new_session && rt.state.launch.session.as_ref() == Some(&local.session));
        tap(rt, &format!("launch-server/{owner}"))?;
        wait(rt, |s| shows(s, "SECOND"))?;
        ensure!(rt.state.launch.new_session && rt.state.launch.session.is_none());
        tap(rt, "launch-destination")?;
        ensure!(!rt.state.launch.new_session && rt.state.launch.session.as_ref() == Some(&remote.session));
        tap(rt, "launch-cancel")?;
        ensure!(
            rt.state.command.last_target() == Some(remote),
            "secondary target not saved"
        );
    } else if phase == "retry-hq" || phase == "retry-home" {
        let (marker, token, count) = if phase == "retry-home" {
            ("FIRST", "COLLIE_SERVER_TOKEN_FILE", 1)
        } else {
            ("SECOND", "COLLIE_SECOND_HQ_TOKEN_FILE", 2)
        };
        wait_through_reconnect(rt, |s| {
            s.snapshot.sessions.len() == count && shows(s, marker)
        })?;
        let owner = servers::active(&rt.state);
        let epoch = rt.state.snapshot.connection_epoch;
        let selected = rt.state.snapshot.selected.clone();
        ensure!(owner.is_empty() == (count == 1));
        ensure!(
            rt.state.server_expected(),
            "Lost Collie Server startup error during initial catalog setup"
        );
        let healthy_rex = |s: &State| {
            s.snapshot.connection_epoch == epoch
                && s.snapshot.selected == selected
                && shows(s, marker)
                && s.snapshot.sessions.len() == count
        };
        rt.update(crate::connection_ui::open);
        step(rt);
        tap(rt, &format!("server-settings/{owner}"))?;
        tap(rt, "server-retry")?;
        ensure!(
            healthy_rex(&rt.state),
            "Retry of unavailable Collie Server disconnected a healthy Rex terminal"
        );
        let path = PathBuf::from(std::env::var(token)?);
        // A well-formed stale credential starts a reader but gets HTTP 401.
        std::fs::write(&path, "0".repeat(64))?;
        tap(rt, "server-retry")?;
        wait(rt, |s| {
            s.server_worker.as_ref().is_some_and(|server_api| server_api.error_for(&owner).is_some())
        })?;
        ensure!(healthy_rex(&rt.state), "Rejected Collie Server token interrupted Rex");
        std::fs::remove_file(&path)?;
        std::fs::hard_link(path.with_extension("held"), path)?;
        tap(rt, "server-retry")?;
        wait(rt, |s| {
            s.attention.agents.len() == count && servers::ready(s, &owner)
        })?;
        ensure!(
            healthy_rex(&rt.state) && rt.find("server-retry").is_none(),
            "Restoring the Collie Server token must preserve the active terminal and clear Retry"
        );
        tap(rt, "connection-close")?;
        if !owner.is_empty() {
            let original = servers::config(&rt.state, &owner)?;
            let mut edited = original.clone();
            edited.token_file = PathBuf::from(&original.token_file)
                .with_extension("held")
                .to_string_lossy()
                .into_owned();
            servers::save(&mut rt.state, Some(&owner), edited.clone())?;
            ensure!(healthy_rex(&rt.state), "Changing only Collie Server restarted Rex");
            wait(rt, |s| {
                s.attention.agents.len() == count && servers::ready(s, &owner)
            })?;
            let mut missing = edited.clone();
            missing.token_file.push_str(".missing");
            ensure!(
                servers::save(&mut rt.state, Some(&owner), missing).is_err(),
                "Invalid token path replaced working Collie Server settings"
            );
            ensure!(servers::config(&rt.state, &owner)? == edited && healthy_rex(&rt.state));
            servers::save(&mut rt.state, Some(&owner), original)?;
            wait(rt, |s| {
                s.attention.agents.len() == count && servers::ready(s, &owner)
            })?;
            ensure!(healthy_rex(&rt.state));
        }
    } else if phase == "restore" {
        wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 2 && shows(s, "SECOND"))?;
        let owner = servers::active(&rt.state);
        ensure!(!owner.is_empty() && servers::primary(&rt.state) == owner);
        ensure!(servers::style(&rt.state, Some(&owner)) == servers::Style { tint: 1, icon: 1 },
            "Server appearance lost after rename or restart");
        wait(rt, |s| {
            s.attention.agents.len() == 2 && s.archive.agents.len() == 2
        })?;
        let pin = server_id::qualify(&owner, &"1".repeat(32));
        ensure!(
            crate::command_ui::order::saved_pin(&rt.state, &pin),
            "lost pin on restart"
        );
        let target = rt.state.snapshot.selected.clone().unwrap();
        rt.state
            .compact_drafts
            .insert(target.clone(), rune::TextEdit::new("unfinished"));
        servers::set_enabled(&mut rt.state, &owner, false)?;
        wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 1 && shows(s, "FIRST"))?;
        ensure!(
            rt.state
                .compact_drafts
                .get(&target)
                .is_some_and(|d| d.text == "unfinished")
        );
        ensure!(servers::counts(&rt.state) == Some((1, 2)));
        wait(rt, |s| {
            s.attention.agents.len() == 1 && s.archive.agents.len() == 1
        })?;
        ensure!(
            crate::command_ui::order::saved_pin(&rt.state, &pin),
            "lost disconnected pin"
        );
        ensure!(!rt.state.server_worker.as_ref().unwrap().has_server(&owner));
    } else if phase == "disconnected" {
        wait(rt, |s| shows(s, "FIRST"))?;
        let owner = servers::list(&rt.state)[1].id.clone();
        ensure!(!servers::is_enabled(&rt.state, &owner));
        ensure!(rt.state.worker.as_ref().unwrap().server_statuses().len() == 1);
        servers::set_enabled(&mut rt.state, &owner, true)?;
        wait(rt, |s| s.snapshot.sessions.len() == 2)?;
        servers::set_enabled(&mut rt.state, "", false)?;
        wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 1 && shows(s, "SECOND"))?;
    } else {
        ensure!(phase == "secondary");
        wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 1 && shows(s, "SECOND"))?;
        ensure!(!servers::is_enabled(&rt.state, ""));
        let owner = servers::active(&rt.state);
        servers::set_enabled(&mut rt.state, "", true)?;
        wait(rt, |s| s.snapshot.sessions.len() == 3 && shows(s, "SECOND"))?;
        let other = rt.state.snapshot.sessions.iter().find(|space| space.label == "Other local space")
            .context("Expected second local space")?.session_id.clone();
        let remote = rt.state.snapshot.selected.clone().context("Remote target")?;
        rt.set_touch_controls(true);
        rt.set_viewport((390., 800.), 1.);
        rt.update(|s, tx| s.begin_launch(tx));
        step(rt);
        tap(rt, "launch-server/")?;
        tap(rt, "launch-destination")?;
        let option = format!("context-menu-item-space/{other}");
        visible_controls(rt, &["context-menu-item-new", &option])?;
        ensure!(rt.find(&format!("context-menu-item-space/{}", remote.session)).is_none());
        screenshot(rt, &dir.join("launch-spaces.png"))?;
        tap(rt, &option)?;
        ensure!(rt.state.launch.session.as_ref() == Some(&other) && !rt.state.launch.new_session);
        ensure!(rt.state.launch.cwd.text.is_empty());
        tap(rt, "launch-destination")?;
        tap(rt, "context-menu-item-new")?;
        ensure!(rt.state.launch.new_session);
        tap(rt, "launch-cancel")?;
        servers::remove(&mut rt.state, &owner)?;
        wait_through_reconnect(rt, |s| s.snapshot.sessions.len() == 2 && shows(s, "FIRST"))?;
        ensure!(!servers::multiple(&rt.state));
    }
    rt.state.command.close_settings();
    println!("PASS multi-server {phase}");
    Ok(())
}
