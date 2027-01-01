//! Exercise the real modal and saved-server API against the in-memory demo registry.
use crate::{
    State,
    proof::{android_back, return_on, screenshot, step, tap, visible_controls},
    servers,
};
use anyhow::{Result, ensure};
use rune::{Env, Runtime, render::cpu_boot};
use std::{path::Path, sync::Arc};

pub(crate) fn run(mut state: State, dir: &Path) -> Result<()> {
    ensure!(state.demo);
    Arc::make_mut(&mut state.snapshot.sessions)[0].blocks[0].statuses[0].state = "done".into();
    servers::demo(&mut state);
    // A second Rex server can use the same labels and local IDs as the first.
    let mut sessions = state.snapshot.sessions.to_vec();
    let mut mac = sessions[0].clone();
    mac.session_id = collie::server_id::qualify("mac", &mac.session_id);
    mac.windows.clear();
    mac.blocks = vec![collie::backend::Block {
        block_id: collie::server_id::qualify("mac", "shell"),
        creator_name: sessions[0].blocks[0].creator_name.clone(),
        label: "Build".into(),
        cwd: "/work/collie".into(),
        ..Default::default()
    }];
    sessions.push(mac);
    state.snapshot.sessions = sessions.into();
    let size = (1240., 780.);
    let spec = rune::AppSpec {
        families: ("Inter", "ui-monospace"),
        poll: Some(crate::poll),
        on_key: Some(crate::client_key),
        ..rune::AppSpec::new("Collie servers", size, crate::init, |s, cx| {
            let phone = cx.window_size().0 < 750.;
            crate::ui::view_for_device(s, cx, phone)
        })
    };
    let mut rt = rune::App::new(spec)
        .init(move || state)
        .headless_runtime(size, Env::new(true, 1.));
    cpu_boot::attach_text(&mut rt.text.atlas);
    rt.set_system_reduced_motion(true);
    for _ in 0..10 {
        step(&mut rt);
    }
    desktop(&mut rt, dir)?;
    rt.update(|s, _| s.local_rex_error = Some("Collie Server unavailable. Check the server connection.".into()));
    step(&mut rt);
    screenshot(&mut rt, &dir.join("server-warning-desktop.png"))?;
    let warning_shown = |rt: &Runtime<State>| rt.elements().iter().any(|node| {
        node.key.as_deref() == Some("connection-details")
            && node.help.as_deref().is_some_and(|help| help.contains("Warning on VM"))
    });
    ensure!(warning_shown(&rt));
    rt.update(|s, _| s.local_rex_error = None);
    step(&mut rt);
    ensure!(!warning_shown(&rt) && rt.elements().iter().any(|node|
        node.key.as_deref() == Some("connection-status-text")
            && node.text.as_deref() == Some("2 online") && !node.text_cut));
    rt.update(|s, _| s.local_rex_error = Some("Collie Server unavailable. Check the server connection.".into()));
    rt.set_viewport((390., 780.), 1.);
    step(&mut rt);
    tap(&mut rt, "mobile-details")?;
    screenshot(&mut rt, &dir.join("server-warning-phone.png"))?;
    ensure!(warning_shown(&rt));
    tap(&mut rt, "connection-details")?;
    screenshot(&mut rt, &dir.join("server-warning.png"))?;
    visible_controls(&rt, &["server-warning/"])?;
    ensure!(
        super::fields(&rt.state, "")
            .iter()
            .any(|(_, value)| value.contains("Collie Server unavailable"))
    );
    ensure!(rt.find("server-warning/mac").is_none());
    let home = servers::config(&rt.state, "")?;
    let mac = servers::config(&rt.state, "mac")?;
    let names = ["Engineering workspace north", "Engineering workspace south"];
    for ((id, config), name) in [("", &home), ("mac", &mac)].into_iter().zip(names) {
        servers::save(&mut rt.state, Some(id), servers::Config {
            name: name.into(), ..config.clone()
        })?;
    }
    rt.set_viewport((195., 780.), 1.);
    step(&mut rt);
    screenshot(&mut rt, &dir.join("server-identities.png"))?;
    tap(&mut rt, "server-settings/")?;
    screenshot(&mut rt, &dir.join("server-identity-actions.png"))?;
    ensure!(rt.elements().iter().any(|node| node.text.as_deref() == Some(names[0]) && !node.text_cut),
        "Server controls must show which host they affect");
    tap(&mut rt, "server-back")?;
    for name in names {
        ensure!(rt.elements().iter().any(|node| node.text.as_deref() == Some(name) && !node.text_cut),
            "Server list must distinguish {name}");
    }
    tap(&mut rt, "connection-close")?;
    crate::proof::laptop_scale(&mut rt, true);
    ensure!((rt.zoom() - 1.25).abs() < 0.01, "Expected enlarged interface, got {}", rt.zoom());
    rt.update(super::open);
    rt.set_viewport((195., 780.), 1.);
    step(&mut rt);
    screenshot(&mut rt, &dir.join("server-identities-zoom.png"))?;
    tap(&mut rt, "server-settings/")?;
    screenshot(&mut rt, &dir.join("server-identity-actions-zoom.png"))?;
    visible_controls(&rt, &["server-full-name", "server-back", "connection-close", "server-retry"])?;
    let check_heading = |rt: &Runtime<State>| -> Result<()> {
        ensure!(rt.elements().iter().any(|el| el.key.as_deref() == Some("server-heading") && !el.text_cut),
            "Heading clipped at 125%");
        Ok(())
    };
    check_heading(&rt)?;
    tap(&mut rt, "server-diagnostics")?;
    screenshot(&mut rt, &dir.join("server-identity-details-zoom.png"))?;
    check_heading(&rt)?;
    visible_controls(&rt, &["connection-copy", "connection-reconnect"])?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.set_text("Previous text");
    clipboard.fail_writes(Some("Unavailable"));
    tap(&mut rt, "connection-copy")?;
    for _ in 0..5 { step(&mut rt); }
    screenshot(&mut rt, &dir.join("server-copy-rejected.png"))?;
    ensure!(clipboard.text().as_deref().map(String::as_str) == Some("Previous text"));
    ensure!(!rt.accessibility_json().to_string().contains("Connection details copied"),
        "Rejected writes must not report that connection details were copied");
    clipboard.fail_writes(None);
    tap(&mut rt, "connection-copy")?;
    for _ in 0..5 { step(&mut rt); }
    screenshot(&mut rt, &dir.join("server-copy-success.png"))?;
    ensure!(clipboard.text().is_some_and(|text| text.contains(names[0])));
    ensure!(rt.accessibility_json().to_string().contains("Connection details copied"));
    visible_controls(&rt, &["connection-copy", "connection-reconnect"])?;
    rt.update(|s, tx| {
        super::copy(s, tx);
        super::manager::details(s, "mac", tx);
    });
    for _ in 0..5 { step(&mut rt); }
    ensure!(!rt.state.connection_details.copy.copied(), "Copy was acknowledged on a different server");
    rt.update(|s, tx| super::manager::details(s, "", tx));
    step(&mut rt);
    tap(&mut rt, "server-back")?;
    tap(&mut rt, "server-back")?;
    tap(&mut rt, "connection-close")?;
    crate::proof::laptop_scale(&mut rt, false);
    crate::command_ui::navigation::clear_size_confirmation(&mut rt.state);
    ensure!((rt.zoom() - 1.).abs() < 0.01);
    rt.update(super::open);
    servers::save(&mut rt.state, Some(""), home)?;
    servers::save(&mut rt.state, Some("mac"), mac)?;
    rt.set_viewport((390., 780.), 1.);
    step(&mut rt);
    tap(&mut rt, "server-settings/")?;
    visible_controls(&rt, &["server-retry"])?;
    tap(&mut rt, "connection-close")?;
    rt.update(|s, _| s.local_rex_error = None);
    offline(&mut rt, dir)?;
    mobile(&mut rt, dir)
}

fn desktop(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    ensure!(servers::counts(&rt.state) == Some((2, 2)));
    screenshot(rt, &dir.join("servers-workspace.png"))?;
    rt.update(|s, _| {
        assert!(crate::command_ui::references::queue_link(s, "collie://open-host/name/Mac"));
    });
    step(rt);
    ensure!(matches!(&rt.state.connection_details.page, super::manager::Page::Server(id) if id == "mac"));
    screenshot(rt, &dir.join("server-cli-open.png"))?;
    tap(rt, "connection-close")?;
    tap(rt, "sidebar-settings")?;
    visible_controls(rt, &["settings-servers", "settings-updates", "reduce-motion"])?;
    screenshot(rt, &dir.join("settings-desktop.png"))?;
    tap(rt, "settings-updates")?;
    screenshot(rt, &dir.join("updates-wide.png"))?;
    tap(rt, "updates-all")?;
    visible_controls(rt, &["updates-all-confirm", "updates-all-cancel"])?;
    for _ in 0..5 { step(rt); }
    screenshot(rt, &dir.join("updates-batch.png"))?;
    tap(rt, "updates-all-cancel")?;
    crate::updates::proof::mixed_hosts(rt, dir)?;
    tap(rt, "connection-close")?;
    ensure!(rt.state.updates.available(&rt.state));
    tap(rt, "sidebar-settings")?;
    screenshot(rt, &dir.join("updates-badge.png"))?;
    rt.update(|s,_| s.updates=Default::default());
    step(rt);
    tap(rt, "reduce-motion")?;
    ensure!(rt.state.command.reduce_motion());
    tap(rt, "reduce-motion")?;
    ensure!(!rt.state.command.reduce_motion());
    tap(rt, "close-shortcuts")?;
    let id = collie::server_id::qualify("mac", "shell");
    tap(rt, "show-finder")?;
    rt.ime(rune::Ime::Commit("mac".into()));
    step(rt);
    screenshot(rt, &dir.join("servers-finder.png"))?;
    let host = format!("finder-server/{id}");
    let context = format!("finder-context/{id}");
    visible_controls(rt, &[&format!("finder-result/{id}"), &host, &context])?;
    let results = rt.elements();
    ensure!(results.iter().any(|el| el.key.as_deref() == Some(&host)
        && el.text.as_deref() == Some("Mac") && !el.text_cut));
    ensure!(results.iter().any(|el| el.key.as_deref() == Some(&context)
        && el.text.as_deref().is_some_and(|t| t.starts_with("Terminal · "))));
    tap(rt, "finder-close")?;
    let before = rt.state.snapshot.sessions.clone();
    let mut sessions = before.to_vec();
    let mac = sessions.last_mut().unwrap();
    let uuid = "01a26ab1-691e-7695-bd5a-399161b94dfc";
    mac.session_id = collie::server_id::qualify("mac", &format!("session:{uuid}"));
    let block = collie::server_id::qualify("mac", &format!("block:{uuid}"));
    mac.blocks[0].block_id = block.clone();
    rt.update(|s, tx| {
        s.snapshot.sessions = sessions.into();
        crate::command_ui::finder::open_session(s, &format!("collie://session/{uuid}/{uuid}"), tx);
    });
    step(rt);
    visible_controls(rt, &[&format!("finder-result/{block}")])?;
    tap(rt, "finder-close")?;
    rt.update(|s, _| s.snapshot.sessions = before);
    step(rt);
    return_on(rt, "connection-details")?;
    screenshot(rt, &dir.join("servers-desktop.png"))?;
    visible_controls(
        rt,
        &[
            "server-settings/",
            "server-settings/mac",
            "server-add",
            "server-settings-home",
        ],
    )?;
    return_on(rt, "server-settings/mac")?;
    screenshot(rt, &dir.join("servers-settings.png"))?;
    tap(rt, "server-health")?;
    screenshot(rt, &dir.join("health-desktop.png"))?;
    for (w, h) in [(390., 820.), (270., 660.), (760., 840.)] {
        rt.set_viewport((w, h), 1.);
        for _ in 0..5 {
            step(rt);
        }
        tap(rt, "health-range-4")?;
        visible_controls(rt, &["health-range-0", "health-range-4", "health-chart-0"])?;
        screenshot(rt, &dir.join(format!("health-{w}.png")))?;
        tap(rt, "health-chart-0")?;
        visible_controls(rt, &["health-live"])?;
        screenshot(rt, &dir.join(format!("health-selected-{w}.png")))?;
        tap(rt, "health-live")?;
        tap(rt, "health-range-0")?;
    }
    rt.set_viewport((1240., 780.), 1.);
    for _ in 0..5 {
        step(rt);
    }
    tap(rt, "server-back")?;
    let selected = rt.state.snapshot.selected.clone();
    tap(rt, "server-diagnostics")?;
    ensure!(rt.find("connection-field/Terminal").is_none());
    ensure!(rt.state.snapshot.selected == selected);
    tap(rt, "server-back")?;
    return_on(rt, "server-primary")?;
    ensure!(
        servers::list(&rt.state)
            .iter()
            .any(|server| server.id == "mac" && server.primary)
    );
    tap(rt, "server-settings/mac")?;
    tap(rt, "server-toggle")?;
    ensure!(servers::counts(&rt.state) == Some((1, 2)));
    tap(rt, "server-back")?;
    tap(rt, "server-settings/")?;
    tap(rt, "server-toggle")?;
    tap(rt, "server-back")?;
    ensure!(servers::counts(&rt.state) == Some((0, 2)));
    screenshot(rt, &dir.join("servers-disconnected.png"))?;
    for key in ["server-settings/", "server-settings/mac"] {
        tap(rt, key)?;
        ensure!(rt.find("server-diagnostics").is_some());
        tap(rt, "server-toggle")?;
        tap(rt, "server-back")?;
    }
    ensure!(servers::counts(&rt.state) == Some((2, 2)));
    tap(rt, "server-settings/mac")?;
    tap(rt, "server-edit")?;
    screenshot(rt, &dir.join("servers-edit.png"))?;
    ensure!(rt.find("server-host").is_none());
    rt.key(rune::Key::End.into());
    step(rt);
    rt.ime(rune::Ime::Commit("Book".into()));
    step(rt);
    tap(rt, "server-style-Server")?;
    tap(rt, "server-style-Mint")?;
    tap(rt, "server-save")?;
    ensure!(servers::style(&rt.state, Some("mac")) == servers::Style { tint: 2, icon: 2 });
    ensure!(servers::name(&rt.state, "mac") == Some("MacBook"));
    tap(rt, "server-back")?;
    tap(rt, "server-add")?;
    visible_controls(rt, &["server-embedded", "server-local", "server-paste", "server-key"])?;
    screenshot(rt, &dir.join("servers-embedded.png"))?;
    tap(rt, "server-local")?;
    ensure!(rt.find("server-host").is_none());
    visible_controls(rt, &["server-socket", "server-hq-url"])?;
    ensure!(rt.find("server-paste").is_none());
    screenshot(rt, &dir.join("servers-add.png"))?;
    tap(rt, "server-name")?;
    rt.ime(rune::Ime::Commit("Studio".into()));
    step(rt);
    tap(rt, "server-save")?;
    visible_controls(rt, &["server-error"])?;
    ensure!(servers::counts(&rt.state) == Some((2, 2)));
    tap(rt, "server-socket")?;
    rt.ime(rune::Ime::Commit("/tmp/demo-rex.sock".into()));
    step(rt);
    tap(rt, "server-save")?;
    let added = servers::list(&rt.state)
        .into_iter()
        .find(|server| server.name == "Studio")
        .expect("new server");
    tap(rt, &format!("server-settings/{}", added.id))?;
    tap(rt, "server-remove")?;
    tap(rt, "server-confirm")?;
    ensure!(servers::counts(&rt.state) == Some((2, 2)));
    tap(rt, "server-settings/mac")?;
    tap(rt, "server-open/mac")?;
    ensure!(!rt.state.connection_details.open);
    Ok(())
}

// A retry on one host must not replace the live catalog of another with
// the active host's stale, inert sidebar.
fn offline(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    let saved = rt.state.snapshot.clone();
    rt.update(|s, _| {
        let snapshot = &mut s.snapshot;
        snapshot.connection = collie::worker::Connection::Offline("Reconnecting".to_owned());
        snapshot.cached_sessions = Some(snapshot.sessions[..1].to_vec().into());
        snapshot.sessions = snapshot.sessions[1..].to_vec().into();
        snapshot.frame = None;
    });
    let block = format!("block/{}", collie::server_id::qualify("mac", "shell"));
    for width in [1240., 390.] {
        rt.set_viewport((width, 780.), 1.);
        step(rt);
        visible_controls(rt, &["terminal-retry", "terminal-connection-details"])?;
        tap(rt, "terminal-retry")?;
        ensure!(!rt.state.connection_details.open);
        screenshot(rt, &dir.join(format!("servers-offline-{width}.png")))?;
        if width < 750. {
            tap(rt, "mobile-sessions")?;
            for _ in 0..12 {
                step(rt);
            }
        }
        screenshot(rt, &dir.join(format!("servers-live-{width}.png")))?;
        visible_controls(rt, &[&block])?;
        if width < 750. {
            android_back(rt);
        }
        tap(rt, "terminal-connection-details")?;
        visible_controls(rt, &["server-settings/mac"])?;
        tap(rt, "connection-close")?;
    }
    rt.update(|s, _| {
        servers::set_enabled(s, "mac", false).unwrap();
        servers::set_enabled(s, "", false).unwrap();
        s.snapshot.sessions = Arc::default();
        s.snapshot.cached_sessions = None;
        s.snapshot.selected = None;
    });
    step(rt);
    ensure!(rt.find("terminal-retry").is_none());
    screenshot(rt, &dir.join("servers-disabled.png"))?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("Disconnected"))
    );
    tap(rt, "terminal-connection-details")?;
    for key in ["server-settings/", "server-settings/mac"] {
        tap(rt, key)?;
        ensure!(rt.find("server-diagnostics").is_some());
        tap(rt, "server-toggle")?;
        tap(rt, "server-back")?;
    }
    ensure!(servers::is_enabled(&rt.state, "") && servers::is_enabled(&rt.state, "mac"));
    tap(rt, "connection-close")?;
    rt.update(move |s, _| s.snapshot = saved);
    step(rt);
    Ok(())
}

fn mobile(rt: &mut Runtime<State>, dir: &Path) -> Result<()> {
    rt.set_viewport((390., 840.), 1.);
    step(rt);
    tap(rt, "mobile-details")?;
    tap(rt, "show-agent-usage")?;
    visible_controls(rt, &["usage-server/", "usage-server/mac"])?;
    tap(rt, "usage-server/")?;
    tap(rt, "usage-server/mac")?;
    for _ in 0..12 {
        step(rt);
    }
    screenshot(rt, &dir.join("servers-usage.png"))?;
    ensure!(
        rt.accessibility_json()
            .to_string()
            .contains("Usage on MacBook, selected")
    );
    ensure!(
        rt.accessibility_json()
            .to_string()
            .contains("Server settings, MacBook")
    );
    rt.set_viewport((195., 460.), 1.);
    rt.update(|_, tx| tx.focus("usage-server/mac", true));
    step(rt);
    rt.key(rune::Key::Left.into());
    step(rt);
    screenshot(rt, &dir.join("servers-usage-keyboard.png"))?;
    ensure!(crate::proof::focused(rt, "usage-server/"),
        "Left should move focus to the previous server");
    ensure!(rt.accessibility_json().to_string().contains("Usage on MacBook, selected"),
        "Browsing servers must not fetch another account before activation");
    rt.key(rune::Key::Enter.into());
    step(rt);
    ensure!(rt.accessibility_json().to_string().contains("Usage on VM, selected"));
    rt.key(rune::Key::End.into());
    step(rt);
    ensure!(crate::proof::focused(rt, "usage-server/mac"));
    rt.key(rune::Key::Enter.into());
    step(rt);
    rt.set_viewport((390., 840.), 1.);
    step(rt);
    tap(rt, "usage-connection")?;
    visible_controls(rt, &["server-toggle", "server-diagnostics"])?;
    ensure!(
        rt.elements()
            .iter()
            .any(|node| node.text.as_deref() == Some("MacBook"))
    );
    ensure!(rt.find("usage-close").is_none() && rt.find("server-add").is_none());
    android_back(rt);
    visible_controls(rt, &["usage-close", "usage-connection"])?;
    ensure!(
        rt.accessibility_json()
            .to_string()
            .contains("Usage on MacBook, selected")
    );
    println!("PASS Agent usage opens the selected Rex host and restores that selection on Back");
    tap(rt, "usage-close")?;
    tap(rt, "connection-details")?;
    rt.update(|s, _| super::preview_device_actions(s));
    step(rt);
    rt.set_viewport((390., 840.), 1.);
    let mut stops = Vec::new();
    rt.update(|s, _| {
        for (i, session) in s.snapshot.sessions.iter().take(2).enumerate() {
            let target = collie::backend::Target {
                session: session.session_id.clone(),
                block: session.blocks[0].block_id.clone(),
            };
            let (lease, closed) = collie::worker::forward::Lease::channel(41000 + i as u16);
            s.kept_previews.push(crate::rex_ui::Preview::new(target, 3000, lease));
            stops.push(closed);
        }
    });
    step(rt);
    rt.update(|_, tx| tx.scroll_to_instant("server-directory-scroll", 0., 9999.));
    step(rt);
    screenshot(rt, &dir.join("servers-previews.png"))?;
    visible_controls(rt, &["preview-open-41000", "preview-stop-41001", "preview-stop-all"])?;
    for width in [195., 256., 720.] {
        rt.set_viewport((width, 840.), 1.);
        step(rt);
        rt.update(|_, tx| tx.scroll_to_instant("server-directory-scroll", 0., 9999.));
        step(rt);
        screenshot(rt, &dir.join(format!("servers-previews-{width}.png")))?;
        visible_controls(rt, &["preview-open-41000", "preview-stop-41001", "preview-stop-all"])?;
    }
    tap(rt, "preview-stop-all")?;
    ensure!(stops.iter_mut().all(|rx| matches!(rx.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Closed))));
    for width in [390., 256., 195.] {
        rt.set_viewport((width, 840.), 1.);
        step(rt);
        screenshot(rt, &dir.join(format!("servers-phone-{width}.png")))?;
        visible_controls(
            rt,
            &["server-settings/mac", "server-add", "server-settings-home"],
        )?;
    }
    tap(rt, "server-add")?;
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard.fail_writes(Some("Unavailable"));
    rt.set_viewport((390., 840.), 1.);
    step(rt);
    tap(rt, "server-key")?;
    for _ in 0..5 {
        step(rt);
    }
    ensure!(clipboard.text().is_none());
    ensure!(
        !rt.accessibility_json().to_string().contains("Key copied"),
        "reported success on failed SSH key copy"
    );
    visible_controls(rt, &["server-public-key"])?;
    screenshot(rt, &dir.join("server-key-failed.png"))?;
    clipboard.fail_writes(None);
    tap(rt, "server-key")?;
    for _ in 0..5 {
        step(rt);
    }
    ensure!(
        clipboard.text().as_deref().map(String::as_str) == Some("ssh-ed25519 TEST collie-android")
    );
    ensure!(rt.accessibility_json().to_string().contains("Key copied"));
    clipboard.set_text(r#"collie-v1:{"name":"Studio","host":"studio.internal","port":2222,"user":"dev","socket":"/run/rex.sock","fingerprint":"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#);
    tap(rt, "server-paste")?;
    for _ in 0..5 {
        step(rt);
    }
    let config = rt
        .state
        .connection_details
        .form
        .as_ref()
        .unwrap()
        .values(true);
    ensure!(
        config.name == "Studio"
            && config.host == "studio.internal"
            && config.port == "2222"
            && config.user == "dev"
            && config.socket == "/run/rex.sock"
    );
    ensure!(config.server_port == "8765" && config.server_token.is_empty());
    ensure!(rt.find("server-token").is_none());
    screenshot(rt, &dir.join("server-filled.png"))?;
    for width in [195., 256., 390.] {
        rt.set_viewport((width, 840.), 1.);
        step(rt);
        rt.update(|_, tx| tx.scroll_to_instant("server-form-scroll", 0., 9999.));
        step(rt);
        visible_controls(rt, &["server-fingerprint", "setup-hq-mode", "server-save"])?;
        let fingerprint = rt.elements().into_iter().find(|el| el.key.as_deref() == Some("server-fingerprint")).unwrap();
        ensure!(fingerprint.rect[3] > 44., "the full fingerprint must wrap");
        screenshot(rt, &dir.join(format!("server-confirm-{width}.png")))?;
    }
    tap(rt, "setup-hq-mode")?;
    ensure!(rt.find("server-token").is_some());
    screenshot(rt, &dir.join("server-manual-hq.png"))?;
    ensure!(
        rt.state
            .connection_details
            .form
            .as_ref()
            .unwrap()
            .values(true)
            .server_port
            .is_empty()
    );
    tap(rt, "setup-hq-mode")?;
    ensure!(
        rt.state
            .connection_details
            .form
            .as_ref()
            .unwrap()
            .values(true)
            == config
    );
    println!("PASS automatic Collie Server, manual terminal access and restoring automatic Collie Server");
    clipboard.set_text("not a code");
    tap(rt, "server-paste")?;
    for _ in 0..5 {
        step(rt);
    }
    ensure!(
        rt.state.connection_details.error.is_some()
            && rt
                .state
                .connection_details
                .form
                .as_ref()
                .unwrap()
                .values(true)
                == config
    );
    tap(rt, "server-cancel")?;
    tap(rt, "server-add")?;
    // Finish both clipboard operations after their original draft has been replaced.
    clipboard.set_text(r#"collie-v1:{"name":"Office","host":"office","port":22,"user":"dev","socket":"/rex","fingerprint":"SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#);
    rt.update(|s, tx| {
        super::form::paste(s, tx);
        s.connection_details.form = Some(Box::new(super::form::Form::new(None)));
    });
    for _ in 0..5 {
        step(rt);
    }
    ensure!(
        rt.state
            .connection_details
            .form
            .as_ref()
            .unwrap()
            .values(true)
            .host
            .is_empty()
    );
    rt.update(|s, tx| {
        super::form::copy_key(s, tx);
        s.connection_details.form = Some(Box::new(super::form::Form::new(None)));
    });
    for _ in 0..5 {
        step(rt);
    }
    ensure!(!rt.accessibility_json().to_string().contains("Key copied"));
    println!("PASS stale clipboard results leave a replacement draft untouched");
    println!(
        "PASS SSH clipboard rejection, retry and setup code import with invalid paste preserving the draft"
    );
    for (width, inset) in [(390., 0.), (256., 592.), (195., 650.)] {
        rt.set_viewport((width, 840.), 1.);
        if inset > 0. {
            rt.update(|_, tx| tx.focus("server-name", false));
        }
        rt.set_keyboard_inset(inset);
        step(rt);
        step(rt);
        screenshot(rt, &dir.join(format!("servers-add-{width}.png")))?;
        visible_controls(rt, &["server-cancel", "server-save", "server-name"])?;
    }
    rt.set_keyboard_inset(0.);
    rt.set_viewport((256., 840.), 1.);
    step(rt);
    tap(rt, "server-cancel")?;
    tap(rt, "server-settings/mac")?;
    tap(rt, "server-remove")?;
    screenshot(rt, &dir.join("servers-remove.png"))?;
    android_back(rt);
    ensure!(servers::counts(&rt.state) == Some((2, 2)));
    tap(rt, "server-remove")?;
    tap(rt, "server-confirm")?;
    ensure!(servers::counts(&rt.state).is_none());
    tap(rt, "server-settings/")?;
    ensure!(rt.find("server-remove").is_none());
    tap(rt, "server-edit")?;
    ensure!(rt.find("server-host").is_none());
    tap(rt, "server-cancel")?;
    tap(rt, "server-back")?;
    tap(rt, "server-settings/")?;
    visible_controls(rt, &["connection-edit-server", "server-diagnostics"])?;
    ensure!(rt.find("connection-check-updates").is_none());
    tap(rt, "server-back")?;
    tap(rt, "server-settings-home")?;
    ensure!(rt.find("settings-about").is_none());
    tap(rt, "settings-updates")?;
    visible_controls(rt, &["updates-Stable", "updates-Preview"])?;
    screenshot(rt, &dir.join("updates.png"))?;
    ensure!(rt.find("updates-rollback/").is_none());
    tap(rt, "updates-install/")?;
    visible_controls(rt, &["updates-confirm", "updates-cancel"])?;
    screenshot(rt, &dir.join("update-confirm.png"))?;
    tap(rt, "updates-cancel")?;
    tap(rt, "updates-more/")?;
    tap(rt, "updates-rollback/")?;
    screenshot(rt, &dir.join("updates-restore.png"))?;
    android_back(rt);
    ensure!(rt.find("updates-rollback/").is_some());
    android_back(rt);
    ensure!(rt.find("updates-rollback/").is_none());
    tap(rt, "updates-Preview")?;
    ensure!(rt.state.command.update_preview());
    android_back(rt);
    tap(rt, "settings-updates")?;
    visible_controls(rt, &["updates-Stable"])?;
    ensure!(rt.state.command.update_preview());
    tap(rt, "updates-Stable")?;
    ensure!(!rt.state.command.update_preview());
    android_back(rt);
    tap(rt, "settings-servers")?;
    rt.update(|s, _| super::preview_device_actions(s));
    step(rt);
    tap(rt, "server-settings/")?;
    tap(rt, "server-updates")?;
    visible_controls(rt, &["updates-Stable"])?;
    android_back(rt);
    visible_controls(rt, &["connection-edit-server", "server-back"])?;
    tap(rt, "server-diagnostics")?;
    rt.update(|s, _| servers::demo_handoff(s));
    step(rt);
    screenshot(rt, &dir.join("handoff-start.png"))?;
    tap(rt, "test-handoff")?;
    ensure!(rt.accessibility_json().to_string().contains("Recording"));
    screenshot(rt, &dir.join("handoff-waiting.png"))?;
    tap(rt, "test-handoff")?;
    visible_controls(rt, &["copy-handoff", "save-handoff"])?;
    screenshot(rt, &dir.join("handoff-stopped.png"))?;
    // No service is installed in the demo. A failed upload must leave a
    // visible retry and a working copy action on a narrow screen.
    ensure!(rt.state.server_worker.is_none());
    tap(rt, "save-handoff")?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !rt.accessibility_json().to_string().contains("Retry save") {
        ensure!(std::time::Instant::now() < until, "No visible save failure");
        std::thread::sleep(std::time::Duration::from_millis(10));
        step(rt);
    }
    visible_controls(rt, &["copy-handoff", "save-handoff", "handoff-save-help"])?;
    screenshot(rt, &dir.join("handoff-save-failed.png"))?;
    tap(rt, "copy-handoff")?;
    for _ in 0..5 { step(rt); }
    let summary = clipboard.text().unwrap_or_default();
    ensure!(summary.contains("collie.handoffs.v1") && !summary.contains("demo"));
    tap(rt, "test-handoff")?;
    ensure!(rt.find("save-handoff").is_none());
    android_back(rt);
    visible_controls(rt, &["connection-edit-server"])?;
    android_back(rt);
    visible_controls(rt, &["server-settings/"])?;
    tap(rt, "server-settings-home")?;
    println!("PASS catalog and per-host updates return to their originating pages");
    tap(rt, "settings-servers")?;
    visible_controls(rt, &["server-add"])?;
    android_back(rt);
    visible_controls(rt, &["settings-updates"])?;
    Ok(())
}
