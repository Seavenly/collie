mod form;
mod health;
mod manager;
pub(crate) mod setup;
pub(crate) fn poll_check(s: &mut State, tx: &mut Tx) -> bool {
    if health::poll(s, tx) || crate::updates::poll(s, tx) {
        return true;
    }
    if s.connection_details.open
        && matches!(s.connection_details.page, manager::Page::Details(_))
        && s.connection_details.device.is_some()
        && crate::ssh::handoff::pending()
    {
        let now = std::time::Instant::now();
        let next = s.connection_details.next_sample.get_or_insert(now);
        let refresh = now >= *next;
        if refresh { *next = now + std::time::Duration::from_secs(1); }
        tx.wake_after(next.saturating_duration_since(now));
        return refresh;
    }
    // Refresh once more at the deadline to replace the waiting labels.
    let finished = s.connection_details.next_sample.take().is_some();
    manager::poll_check(s, tx) || finished
}
#[cfg(feature = "desktop")]
pub(crate) mod proof;

use collie::worker::{Command, Connection};
use rune::{El, Tx, col, el, row, text};

use crate::{
    State, servers, theme,
    ui::{color, dot, font, label, relative_age, unix_time},
};

#[derive(Default)]
pub(super) struct View {
    pub open: bool,
    copy: crate::ui::controls::CopyState,
    next_sample: Option<std::time::Instant>,
    report_copy: crate::ui::controls::CopyState,
    from_settings: bool,
    server_origin: manager::ServerOrigin,
    device: Option<DeviceActions>,
    page: manager::Page,
    health: health::View,
    form: Option<Box<form::Form>>,
    error: Option<String>,
}

struct DeviceActions {
    server: fn(&mut State, &mut Tx),
}

#[cfg(feature = "desktop")]
pub(crate) fn preview_device_actions(s: &mut State) {
    assert!(s.demo && s.connection_details.open);
    s.connection_details.device = Some(DeviceActions {
        server: |_, _| panic!("Unexpected profile edit in layout check"),
    });
}

pub(crate) fn active_enabled(s: &State) -> bool {
    if servers::multiple(s) {
        servers::is_enabled(s, &servers::active(s))
    } else {
        servers::is_enabled(s, "")
    }
}

pub(crate) fn reconnecting(s: &State) -> bool {
    !matches!(s.snapshot.connection, Connection::Online(_))
        && active_enabled(s)
        && (s.snapshot.cached_sessions.is_some() || !s.snapshot.sessions.is_empty())
}

fn status(s: &State) -> (&'static str, &'static str) {
    match &s.snapshot.connection {
        _ if !active_enabled(s) => ("Disconnected", "idle"),
        _ if reconnecting(s) => ("Reconnecting", "working"),
        Connection::Connecting => ("Connecting", "working"),
        Connection::Online(_) if s.demo => ("Demo", "idle"),
        Connection::Online(_) if s.snapshot.catalog_error.is_some() => {
            ("Catalog delayed", "working")
        }
        Connection::Online(_) if s.snapshot.cached_sessions.is_some() => {
            ("Loading spaces", "working")
        }
        Connection::Online(_) if servers::multiple(s) => ("Connected", "done"),
        Connection::Online(_) if !s.server_expected() => ("Terminal only", "done"),
        Connection::Online(_) if s.server_error.is_some() => ("Retrying sync", "working"),
        Connection::Online(_)
            if s.server_worker
                .as_ref()
                .and_then(collie::server_api::Worker::last_read)
                .is_none() =>
        {
            ("Starting sync", "working")
        }
        Connection::Online(_) => ("Connected", "done"),
        Connection::Offline(_) => ("Disconnected", "error"),
    }
}

/// Collie Server follows the primary server even while the terminal is on another host.
pub(crate) fn server_unavailable(key: &str, message: &str) -> El {
    col()
        .w_full()
        .min_w(0.)
        .gap(4.)
        .child(crate::ui::controls::Feedback::Empty.row(message))
        .child(row().child(manage_servers_button(key)))
}

pub(crate) fn manage_servers_button(key: &str) -> El {
    crate::ui::chrome_button(key, "Servers", false, open)
        .h(44.)
        .label("Open Servers to check the primary Collie Server connection")
        .child(label("›").color(color(theme::LINK)))
        .gap(6.)
        .border(1., color(theme::BORDER))
}

#[cfg(feature = "desktop")]
pub(crate) fn named_server(s: &mut State, name: &str, tx: &mut Tx) {
    let mut matches = servers::list(s).into_iter().filter(|server| server.name == name);
    match (matches.next(), matches.next()) {
        (Some(server), None) => {
            open(s, tx);
            manager::settings(s, &server.id, tx);
        }
        _ => crate::command_ui::navigation::set_feedback(
            s, "Choose a unique saved server name.".into(), tx,
        ),
    }
}

pub(crate) fn active_details(s: &mut State, tx: &mut Tx) {
    let id = servers::active(s);
    open(s, tx);
    manager::details(s, &id, tx);
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    s.take_active_menu_trigger();
    s.connection_details = View {
        open: true,
        page: manager::Page::List,
        #[cfg(all(target_os = "android", feature = "android-client"))]
        device: Some(DeviceActions {
            // The Android editor replaces the whole workspace. Keep this page
            // mounted in state so Back returns to the original server.
            server: |s, _| crate::android_connection::edit(s),
        }),
        #[cfg(not(all(target_os = "android", feature = "android-client")))]
        device: None,
        ..View::default()
    };
    #[cfg(collie_webview)]
    crate::local_html::sync_cover(s);
    tx.focus("connection-close", tx.by_keys());
}

pub(super) fn from_usage(s: &mut State, id: &str, return_focus: Option<String>, tx: &mut Tx) {
    open(s, tx);
    if servers::name(s, id).is_some() {
        s.connection_details.server_origin = manager::ServerOrigin::Usage(return_focus);
        manager::settings(s, id, tx);
    }
}

pub(crate) fn open_health(s: &mut State, id: &str, tx: &mut Tx) {
    open(s, tx);
    manager::health(s, id, tx);
}

pub(crate) fn from_settings(s: &mut State, tx: &mut Tx) {
    crate::command_ui::shortcuts::toggle(s, tx);
    open(s, tx);
    s.connection_details.from_settings = true;
}

pub(crate) fn close(s: &mut State) {
    s.updates.dismiss();
    s.connection_details = View::default();
    #[cfg(collie_webview)]
    crate::local_html::sync_cover(s);
}

pub(crate) fn device_label(name: &str, style: servers::Style) -> El {
    device_caption(name, style, false)
}

/// Keep the entire destination visible when choosing where to run work.
pub(crate) fn device_name(name: &str, style: servers::Style) -> El {
    device_caption(name, style, true)
}

fn device_caption(name: &str, style: servers::Style, wrap: bool) -> El {
    let caption = text(name)
        .font(crate::ui::type_scale::control())
        .color(color(style.ink()))
        .min_w(0.);
    row()
        .items_center()
        .gap(5.)
        .min_w(0.)
        .shrink()
        .child(device_icon(style))
        .child(if wrap {
            caption.shrink().wrap_anywhere()
        } else {
            caption.truncate_middle()
        })
}

// Show the server and its status together wherever the text label will not fit.
pub(crate) fn device_icon(style: servers::Style) -> El {
    let ink = color(style.ink());
    let line = |x, y, w, h| el().pin(Some(x), Some(y), None, None)
        .size(w, h).radius(1.).fill(ink);
    let frame = |x, y, w, h| el().pin(Some(x), Some(y), None, None)
        .size(w, h).radius(1.5).border(1.2, ink);
    let icon = el().size(14., 14.).shrink_by(0.).a11y_hidden();
    match style.icon {
        1 => icon.child(frame(2., 2., 10., 9.)).child(line(0., 11., 14., 1.5)),
        2 => icon.child(frame(1., 1., 12., 5.)).child(line(3., 3., 2., 1.))
            .child(frame(1., 8., 12., 5.)).child(line(3., 10., 2., 1.)),
        _ => icon.child(frame(0., 1., 14., 9.)).child(line(6., 10., 2., 2.))
            .child(line(4., 12., 6., 1.)),
    }
}

fn server_icon(tone: &str) -> El {
    let ink = color(theme::MUTED);
    let rack = |top| {
        el().pin(Some(0.), Some(top), None, None)
            .size(16., 7.)
            .radius(2.)
            .border(1.25, ink)
            .child(
                el().pin(Some(3.), Some(2.5), None, None)
                    .size(2., 2.)
                    .radius(1.)
                    .fill(ink),
            )
    };
    el().key("connection-glyph")
        .size(18., 18.)
        .a11y_hidden()
        .child(rack(1.))
        .child(rack(9.))
        .child(
            el().pin(None, None, Some(0.), Some(0.))
                .size(9., 9.)
                .radius(4.5)
                .fill(color(theme::CHROME))
                .center()
                .child(dot(tone)),
        )
}

pub(crate) fn server_caption(summary: &servers::Summary) -> String {
    if summary.online == summary.total && summary.warnings.is_empty() {
        return format!("{} online", summary.online);
    }
    let suffix = if summary.warnings.is_empty() { "online" } else { "· warning" };
    format!("{}/{} {suffix}", summary.online, summary.total)
}

pub(super) fn status_button(s: &State, compact: bool, icon_only: bool) -> El {
    let summary = servers::summary(s);
    let (state, tone, help) = if let Some(summary) = &summary {
        let servers::Summary { online, total, warnings } = summary;
        let tone = if *online == 0 {
            "error"
        } else if online != total || !warnings.is_empty() {
            "working"
        } else {
            "done"
        };
        let mut help = format!("{online} of {total} servers online.");
        if !warnings.is_empty() {
            help.push_str(&format!(" Warning on {}.", warnings.join(", ")));
        }
        help.push_str(" Open Servers");
        (server_caption(summary), tone, help)
    } else {
        let (state, tone) = status(s);
        let help = server_read_detail(s, &servers::active(s))
            .map_or_else(|| state.to_owned(), |detail| format!("{state} · {detail}"));
        (state.to_owned(), tone, help)
    };
    let menu = summary.is_some() && tone == "done";
    let button = crate::ui::controls::toolbar_button("connection-details", "", false, open)
        .label(if summary.is_some() { help.clone() } else { format!("{state}. Open Servers") })
        .help(help)
        .h(32.0)
        .w(if icon_only {
            28.0
        } else if compact {
            112.0
        } else {
            125.0
        })
        .px(5.0)
        .gap(6.0)
        .items_center()
        .child(if icon_only {
            if let Some(servers::Summary { online, total, warnings }) = summary.filter(|info| info.total < 10) {
                let ink = if warnings.is_empty() { theme::MUTED } else { theme::WORKING };
                col().items_center().gap(1.).child(server_icon(tone)).child(
                    text(format!("{online}/{total}"))
                        .key("connection-status-text")
                        .font(font(10., 550.))
                        .color(color(ink)),
                )
            } else {
                server_icon(tone)
            }
        } else {
            dot(tone)
        });
    if icon_only {
        button.justify_center()
    } else {
        button.justify_end().child(
            label(state)
                .key("connection-status-text")
                .min_w(0.0)
                .truncate(),
        ).children(menu.then(|| label("▾").a11y_hidden()))
    }
}

pub(crate) fn retry_active(s: &mut State, id: &str, tx: &mut Tx) {
    if id != servers::active(s) || !matches!(s.snapshot.connection, Connection::Offline(_)) {
        return;
    }
    if let Err(err) = servers::retry(s, id) {
        open(s, tx);
        manager::error(s, err, tx);
    }
}

pub(super) fn reconnect(s: &mut State, tx: &mut Tx) {
    s.terminal_resize = None;
    if servers::multiple(s) {
        let id = servers::active(s);
        if let Err(err) = servers::reconnect(s, &id) {
            manager::error(s, err, tx);
        } else {
            s.connection_details.error = None;
        }
        return;
    }
    if let Some(tunnel) = &mut s.rex_forward {
        tunnel.retry_now();
    }
    if s.worker.is_some() {
        s.send(Command::Reconnect);
    }
}

// Keep reviewed screenshot fixtures stable when cutting a new version.
pub(crate) fn display_version(s: &State) -> &'static str {
    if s.demo {
        "0.508.4"
    } else {
        crate::CLIENT_VERSION
    }
}

fn fields(s: &State, server_id: &str) -> Vec<(&'static str, String)> {
    let mut fields = vec![("Collie", display_version(s).into())];
    if let Some(profile) = handoff_profile(s, server_id) {
        fields.extend(crate::ssh::handoff::details(&profile));
    }
    let current = server_id == servers::active(s);
    if servers::multiple(s) {
        if let Some(name) = servers::name(s, server_id) {
            fields.push(("Rex server", name.into()));
        }
        if let Some(primary) = servers::list(s).iter().find(|item| item.primary && item.workspace_enabled) {
            fields.push(("Today & Review", primary.name.clone()));
        }
    }
    if server_id.is_empty()
        && let Some(profile) = &s.profile
    {
        fields.push(("Profile", profile.clone()));
    }
    let other = (!current)
        .then(|| s.worker.as_ref()?.server_status(server_id))
        .flatten();
    let connection = if current {
        Some(&s.snapshot.connection)
    } else {
        other.as_ref().map(|m| &m.connection)
    };
    if let Some(connection) = connection {
        match connection {
            Connection::Online(version) if !s.demo => fields.push(("Rex", version.clone())),
            Connection::Offline(error) if servers::is_enabled(s, server_id) => {
                let message = if server_id.is_empty() {
                    s.local_rex_error.as_ref().unwrap_or(error)
                } else {
                    error
                };
                fields.push(("Error", message.clone()))
            }
            _ => {}
        }
        if let Some((reason, age, count)) = s.worker.as_ref().and_then(|w| w.last_drop(server_id)) {
            let age = if age.as_secs() < 60 {
                "just now".to_string()
            } else {
                format!("{} min ago", age.as_secs() / 60)
            };
            fields.push((
                "Last interruption",
                format!("{reason} · {age} · {count} total"),
            ));
        }
        if let Some((age, count)) = s.worker.as_ref().and_then(|w| w.last_queue_full(server_id)) {
            let now = unix_time();
            let age = relative_age(now.saturating_sub(age.as_secs()), now).unwrap_or_default();
            let when = if age == "now" {
                "just now".into()
            } else {
                format!("{age} ago")
            };
            let attempts = if count == 1 { "attempt" } else { "attempts" };
            fields.push((
                "Queue full",
                format!("{when} · {count} rejected {attempts}"),
            ));
        }
        let catalog = if current {
            s.snapshot.catalog_error.as_ref()
        } else {
            other.as_ref().and_then(|m| m.catalog_error.as_ref())
        };
        if let Some(error) = catalog
            && matches!(connection, Connection::Online(_))
        {
            fields.push(("Catalog", format!("Retrying session list · {error}")));
        }
    }
    if !server_id.is_empty() || s.bundle.as_ref().is_some_and(|b| b.collie_ssh.is_some()) {
        if let Ok(config) = servers::config(s, server_id) {
            if config.host.is_empty() {
                fields.push(("Rex socket", config.socket));
            } else {
                let host = format!("{}@{} · port {}", config.user, config.host, config.port);
                fields.push(("SSH destination", host));
                fields.push(("Host Rex socket", config.socket));
            }
        }
    } else if let Some(socket) = collie::legacy::var("COLLIE_SOCKET") {
        fields.push(("Rex socket", socket));
    } else if let Some(bundle) = &s.bundle {
        if let Some(socket) = &bundle.socket {
            fields.push(("Rex socket", socket.clone()));
        }
    } else {
        #[cfg(all(target_os = "android", feature = "android-client"))]
        if let Some(profile) = s.android.rex_profile() {
            fields.push((
                "SSH destination",
                format!("{}@{} · port {}", profile.user, profile.host, profile.port),
            ));
            fields.push(("Host Rex socket", profile.socket.clone()));
        }
    }
    if !s.demo {
        let server_api = if servers::multiple(s) {
            match &s.server_worker {
                Some(worker) if worker.has_server(server_id) => {
                    worker.error_for(server_id).unwrap_or_else(|| {
                        if worker.last_read_for(server_id).is_some() {
                            "Connected".into()
                        } else {
                            "Connecting".into()
                        }
                    })
                }
                _ if servers::list(s)
                    .iter()
                    .any(|item| item.id == server_id && item.workspace_enabled) =>
                {
                    "Unavailable".into()
                }
                _ => "Terminal only".into(),
            }
        } else if let Some(error) = &s.server_error {
            error.clone()
        } else if s.server_worker.is_some() && s.attention_loaded {
            "Connected".into()
        } else if s.server_worker.is_some()
            || s.rex_forward.is_some()
        {
            "Connecting".into()
        } else {
            "Terminal only".into()
        };
        fields.push(("Collie Server", server_api));
        if let Some(read) = server_read_detail(s, server_id) {
            fields.push(("Attention", read));
        }
        let archive_error = if servers::multiple(s) {
            s.server_worker
                .as_ref()
                .and_then(|worker| worker.archive_error_for(server_id))
        } else {
            s.archive_error.clone()
        };
        if let Some(error) = archive_error {
            fields.push(("Archive", error));
        }
    }
    if current && let Some(error) = &s.snapshot.terminal_error {
        fields.push(("Preview", error.clone()));
    }
    if current && let Some(target) = &s.snapshot.selected {
        fields.push(("Session", collie::server_id::local(&target.session).into()));
        fields.push(("Terminal", collie::server_id::local(&target.block).into()));
        if let Some(frame) = &s.snapshot.frame {
            let owner = if s.snapshot.terminal_owned_elsewhere {
                "size managed by another client"
            } else if s.snapshot.interactive {
                "size managed here"
            } else {
                "automatic sizing"
            };
            fields.push((
                "Grid",
                format!("{} × {} · {owner}", frame.columns, frame.height()),
            ));
        }
    }
    if let Some(reason) = servers::list(s)
        .into_iter()
        .find(|server| server.id == server_id)
        .and_then(|server| server.error)
        && !fields.iter().any(|(_, value)| *value == reason)
    {
        fields.push(("Warning", reason));
    }
    fields
}

fn server_read_detail(s: &State, server_id: &str) -> Option<String> {
    let (read, stale) = if servers::multiple(s) {
        let worker = s.server_worker.as_ref()?;
        (
            worker.last_read_for(server_id)?,
            worker.error_for(server_id).is_some(),
        )
    } else {
        (s.last_attention_read()?, s.server_error.is_some())
    };
    let age = relative_age(read, unix_time())?;
    let status = if stale {
        "Cached attention"
    } else {
        "Last read"
    };
    Some(format!("{status} · {age}"))
}

fn copy(s: &mut State, tx: &mut Tx) {
    let manager::Page::Details(id) = &s.connection_details.page else {
        return;
    };
    let fields = fields(s, id);
    let state = if *id == servers::active(s) {
        status(s).0
    } else {
        servers::list(s)
            .iter()
            .find(|m| m.id == *id)
            .map_or("Unavailable", |m| manager::status(m).0)
    };
    let mut summary = vec![format!("Rex connection · {state}")];
    summary.extend(
        fields
            .into_iter()
            .map(|(name, value)| format!("{name}: {value}")),
    );
    crate::ui::controls::CopyState::write(
        s, tx, |s| &mut s.connection_details.copy,
        summary.join("\n"), "Connection details copied",
    );
}

pub(crate) fn check_updates(s: &mut State, tx: &mut Tx) {
    if !s.connection_details.open {
        open(s, tx);
    }
    manager::updates(s, None, tx);
}

pub(super) fn dialog(s: &State, bounds: [f32; 4], touch: bool) -> Option<El> {
    s.connection_details
        .open
        .then(|| manager::dialog(s, bounds, touch || s.compact_layout))
}

fn handoff_profile(s: &State, id: &str) -> Option<crate::ssh::SshProfile> {
    s.connection_details.device.as_ref()?;
    servers::config(s, id).ok()?.ssh_profile().ok()
}

fn diagnostics(s: &State, id: &str, width: f32) -> El {
    let narrow = width < 310.;
    let label_width = (width * 0.26).clamp(70., 115.);
    let mut facts = col().w_full().gap(11.);
    if let Some(profile) = handoff_profile(s, id) {
        use crate::ssh::handoff;
        let recorded = !handoff::details(&profile).is_empty();
        let running = handoff::running(&profile);
        if recorded || servers::list(s).iter().any(|entry| entry.id == id && entry.connected) {
            let title = if running { "Stop test" } else if recorded { "Clear test" } else { "Test handoffs" };
            let target = profile.clone();
            let control = crate::ui::primary_button("test-handoff", title, move |s, tx| {
                if running {
                    handoff::stop();
                } else if recorded {
                    handoff::clear();
                } else {
                    handoff::arm(&target);
                    tx.wake_after(std::time::Duration::from_secs(1));
                }
                s.connection_details.report_copy = Default::default();
                s.connection_details.next_sample = None;
            }).h(44.).w_full();
            let control = if recorded && !running {
                control.fill(color(theme::PANEL)).border(1., color(theme::BORDER)).hover(color(theme::BORDER))
            } else { control };
            if running {
                facts = facts.child(label("Switch Wi-Fi off and on. Wait for replies between switches. Stops after 5 minutes.")
                    .key("handoff-help").w_full().wrap_anywhere());
            } else if recorded {
                let target = profile.clone();
                let copy = &s.connection_details.report_copy;
                let caption = if copy.copied() { "Timings copied" } else if copy.failed() { "Retry copy" } else { "Copy timings" };
                facts = facts.child(crate::ui::primary_button("copy-handoff", caption, move |s, tx| {
                    crate::ui::controls::CopyState::write(s, tx, |s| &mut s.connection_details.report_copy,
                        handoff::export(&target), "Timings copied");
                }).h(44.).w_full());
                if servers::is_enabled(s, id) {
                    let name = servers::name(s, id).unwrap_or("this server");
                    let server = id.to_owned();
                    let receipt = handoff::receipt(&profile);
                    let caption = match receipt {
                        Some("Saved to server") => "Saved to server",
                        Some("Saving…") => "Saving…",
                        Some(_) => "Retry save",
                        None => "Save to server",
                    };
                    let help = match receipt {
                        Some("Saved to server") => format!("Timing report saved on {name}."),
                        Some("Saving…") => format!("Sending timings to {name}…"),
                        Some(_) => "Save unconfirmed. Use Copy timings or retry with an updated Collie Server.".into(),
                        None => format!("Save timings and network types on {name}. Replaces the previous report."),
                    };
                    facts = facts.child(crate::ui::primary_button("save-handoff", caption, move |s, tx| {
                        if matches!(handoff::receipt(&profile), Some("Saving…" | "Saved to server")) { return; }
                        handoff::save(&profile, s.server_worker.clone(), server.clone());
                        s.connection_details.next_sample = Some(std::time::Instant::now());
                        tx.wake_after(std::time::Duration::from_secs(1));
                    }).h(44.).w_full())
                    .child(label(help).key("handoff-save-help").w_full().wrap_anywhere());
                }
            }
            facts = facts.child(control);
        }
    }
    for (name, value) in fields(s, id) {
        let key = label(name);
        let value = text(value)
            .font(font(12.0, 450.0))
            .color(color(theme::TEXT))
            .min_w(0.0)
            .wrap_anywhere()
            .selectable(true);
        let field = if narrow {
            col().gap(3.).child(key).child(value.w_full())
        } else {
            row()
                .gap(10.)
                .items_start()
                .child(key.w(label_width).wrap())
                .child(value.grow(1.))
        };
        let field = if name == "Error" {
            field.padding(8.).radius(5.).fill(color(theme::ERROR_PANEL))
        } else {
            field
        };
        facts = facts.child(field.key(format!("connection-field/{name}")).w_full());
    }
    facts
}
