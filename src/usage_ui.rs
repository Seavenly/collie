use crate::ui::ActionAvailability;
use std::{
    sync::mpsc::{Receiver, TryRecvError},
    time::Duration,
};

use collie::hq::usage::{Account, Amount, Provider, Snapshot, Source, Window};
use rune::{El, ScrollSpec, Tx, col, el, row, text};

use crate::{
    State, servers, theme,
    ui::{
        chrome_button, color,
        controls::{ActionIcon, Feedback, icon_button},
        divider, font, label, picker_overlay, relative_age, search_height, unix_time,
    },
};

const POLL: Duration = Duration::from_millis(150);
const CLOSE: &str = "usage-close";

#[derive(Default)]
pub(super) struct Dialog {
    return_focus: Option<String>,
    source: Option<Source>,
    server: String,
    pending: Option<Receiver<Result<Snapshot, String>>>,
    snapshot: Snapshot,
    next_tick: Option<u64>,
}

pub(crate) fn button() -> El {
    chrome_button("show-agent-usage", "Usage", false, open)
        .label("Agent usage")
        .h(44.0)
        .min_w(44.0)
        .press_on_return()
}

fn initial_server(s: &State) -> String {
    if !servers::multiple(s) {
        return String::new();
    }
    let selected = servers::active(s);
    servers::list(s)
        .into_iter()
        .filter(|server| server.hq)
        .max_by_key(|server| {
            (
                server.enabled,
                s.hq_worker
                    .as_ref()
                    .is_some_and(|worker| worker.has_server(&server.id)),
                selected == server.id,
                server.primary,
            )
        })
        .map(|server| server.id)
        .unwrap_or_default()
}

fn select_server(s: &mut State, id: &str, tx: &mut Tx) {
    let Some(dialog) = &mut s.usage else { return };
    if !dialog.switch_server(id) {
        return;
    }
    tx.scroll_to_instant("usage-content", 0., 0.);
    load_usage(s, tx, false);
}

pub(super) fn open(s: &mut State, tx: &mut Tx) {
    if s.usage.is_some() {
        return;
    }
    let server = initial_server(s);
    let origin = tx.focused().map(str::to_owned);
    open_for(s, tx, server, origin);
}

// A detour through server settings can change the connection. Re-read
// account data for the same host, never reuse the previous worker's reply.
pub(super) fn open_for(s: &mut State, tx: &mut Tx, server: String, return_focus: Option<String>) {
    if servers::multiple(s) {
        tx.scroll_into_view_in("usage-servers", format!("usage-server/{server}"));
    }
    s.usage = Some(Dialog {
        server,
        return_focus,
        ..Default::default()
    });
    load_usage(s, tx, false);
    tx.focus_when_shown(CLOSE, tx.by_keys());
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = s.usage.take() {
        tx.focus_when_shown(
            dialog.return_focus.as_deref().unwrap_or("show-finder"),
            tx.by_keys(),
        );
    }
}

fn load_usage(s: &mut State, tx: &mut Tx, refresh: bool) {
    let enabled = s
        .usage
        .as_ref()
        .is_some_and(|dialog| servers::is_enabled(s, &dialog.server));
    let Some(dialog) = &mut s.usage else { return };
    if dialog.pending.is_some() {
        return;
    }
    dialog.snapshot.message = None;
    if !enabled {
        tx.scroll_to_instant("usage-content", 0., 0.);
        dialog.snapshot.message = Some("Connect this server to see its account limits.".into());
        return;
    }
    match s
        .hq_worker
        .as_ref()
        .map(|worker| worker.request_usage(&dialog.server, refresh))
    {
        Some(Ok(pending)) => {
            dialog.source = s.hq_worker.as_ref().and_then(|hq| hq.usage_source(&dialog.server));
            dialog.pending = Some(pending);
            tx.wake_after(POLL);
        }
        Some(Err(error)) => {
            tx.scroll_to_instant("usage-content", 0., 0.);
            dialog.snapshot.message = Some(error.to_string());
        }
        None => {
            dialog.snapshot.message =
                Some("Connect to Collie Server to check usage.".into())
        }
    }
}

// Countdown labels round up to minutes relative to each provider's reset.
// Schedule only a local repaint, including the instant the limit expires.
fn seconds_to_tick(now: u64, resets: impl Iterator<Item = u64>) -> u64 {
    resets
        .filter(|&at| at > now)
        .map(|at| (at - now - 1) % 60 + 1)
        .min()
        .unwrap_or(60)
}

impl Dialog {
    // A provider account can appear on several hosts. Replace the entire
    // snapshot and drop the old receiver before requesting another host.
    fn switch_server(&mut self, id: &str) -> bool {
        if self.server == id {
            return false;
        }
        self.server = id.into();
        self.source = None;
        self.pending = None;
        self.snapshot = Snapshot::default();
        self.next_tick = None;
        true
    }

    fn schedule_tick(&mut self, now: u64, tx: &mut Tx) {
        if self.snapshot.accounts.is_empty() {
            self.next_tick = None;
            return;
        }
        let resets = self
            .snapshot
            .accounts
            .iter()
            .flat_map(|account| &account.windows)
            .filter_map(|window| window.resets_at);
        let delay = seconds_to_tick(now, resets);
        self.next_tick = Some(now + delay);
        tx.wake_after(Duration::from_secs(delay));
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(dialog) = &mut s.usage else {
        return false;
    };
    if let Some(source) = &dialog.source
        && s.hq_worker.as_ref().is_none_or(|hq| !source.current(hq, &dialog.server))
    {
        close(s, tx);
        return true;
    }
    let now = unix_time();
    let tick = dialog
        .next_tick
        .is_some_and(|at| at <= now || at - now > 60);
    if tick {
        dialog.schedule_tick(now, tx);
    }
    let Some(pending) = &dialog.pending else {
        return tick;
    };
    let response = match pending.try_recv() {
        Ok(response) => response,
        Err(TryRecvError::Disconnected) => Err("Could not load account usage.".into()),
        Err(TryRecvError::Empty) => {
            tx.wake_after(POLL);
            return tick;
        }
    };
    dialog.pending = None;
    match response {
        Ok(snapshot) => {
            dialog.snapshot = snapshot;
            dialog.schedule_tick(now, tx);
        }
        Err(error) => dialog.snapshot.message = Some(error),
    }
    if dialog.snapshot.message.is_some() {
        // A refresh can retain stale meters and the previous scroll offset.
        tx.scroll_to_instant("usage-content", 0., 0.);
    }
    true
}

fn pace(window: &Window, now: u64) -> Option<f32> {
    let remaining = window.resets_at?.checked_sub(now)?;
    let duration = window.duration_seconds.filter(|length| *length > 0)?;
    (remaining > 0 && remaining <= duration)
        .then(|| 100.0 * (duration - remaining) as f32 / duration as f32)
}

fn countdown(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    let hours = minutes / 60;
    let (major, minor, unit, subunit) = match hours {
        0 => return format!("{minutes}m"),
        1..24 => (hours, minutes % 60, "h", "m"),
        _ => (hours / 24, hours % 24, "d", "h"),
    };
    if minor == 0 {
        format!("{major}{unit}")
    } else {
        format!("{major}{unit} {minor}{subunit}")
    }
}

fn reset_time(at: u64) -> Option<String> {
    let utc = time::OffsetDateTime::from_unix_timestamp(at.try_into().ok()?).ok()?;
    let (date, suffix) = match time::UtcOffset::local_offset_at(utc) {
        Ok(offset) => (utc.checked_to_offset(offset)?, ""),
        Err(_) => (utc, " UTC"),
    };
    Some(format!(
        "{:.3} {} · {:02}:{:02}{suffix}",
        date.month().to_string(),
        date.day(),
        date.hour(),
        date.minute()
    ))
}

fn usage_summary(used: f32) -> String {
    // Round once so both halves agree. Reserve "0%" and "100%" for
    // actual endpoints even when a provider sends sub-tenth precision.
    let tenths = (used * 10.0).round() as u16;
    match tenths {
        0 if used > 0.0 => "<0.1% used · >99.9% left".into(),
        1000 if used < 100.0 => ">99.9% used · <0.1% left".into(),
        n if n % 10 == 0 => format!("{}% used · {}% left", n / 10, 100 - n / 10),
        n => format!("{}% used · {}% left", n as f32 / 10.0, (1000 - n) as f32 / 10.0),
    }
}

// Group thousands so large allowances stay readable: 12,345.67.
fn grouped(value: f64, decimals: usize) -> String {
    let fixed = format!("{:.*}", decimals, value.max(0.0));
    let (whole, fraction) = fixed.split_once('.').map_or((fixed.as_str(), None), |(w, f)| (w, Some(f)));
    let mut out = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    if let Some(fraction) = fraction {
        out.push('.');
        out.push_str(fraction);
    }
    out
}

fn quantity(value: f64, unit: &str) -> String {
    match unit {
        "USD" => format!("${}", grouped(value, 2)),
        "credits" => grouped(value, if value < 10.0 && value.fract() != 0.0 { 1 } else { 0 }),
        code => format!("{} {code}", grouped(value, 2)),
    }
}

fn amount(amount: &Amount) -> String {
    let suffix = if amount.unit == "credits" { " credits" } else { "" };
    format!(
        "{} of {}{suffix}",
        quantity(amount.used, &amount.unit),
        quantity(amount.limit, &amount.unit)
    )
}

fn meter(window: &Window, now: u64) -> El {
    let used = window.used.clamp(0.0, 100.0);
    let ink = if used >= 95.0 {
        theme::WORKING
    } else {
        theme::ACCENT
    };
    if window.resets_at.is_some_and(|at| at <= now) {
        return label(format!(
            "{} · Reset passed. Refresh for new limits.",
            window.label
        ))
        .wrap();
    }
    let reset = match window.resets_at {
        Some(at) if let Some(clock) = reset_time(at) => {
            format!("Resets in {} · {clock}", countdown(at - now))
        }
        _ => "Reset time unavailable".to_owned(),
    };
    let usage = usage_summary(used);
    let pace = pace(window, now);
    let track = row()
        .pin(Some(0.0), Some(3.0), Some(0.0), None)
        .h(5.0)
        .radius(2.5)
        .clip_rounded(2.5)
        .fill(color(theme::BORDER))
        .children((used > 0.0).then(|| el().w(0.0).h_full().grow(used).fill(color(ink))))
        .children((used < 100.0).then(|| el().w(0.0).h_full().grow(100.0 - used)));
    col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(4.0)
                .child(label(&window.label).grow(1.0).min_w(38.0).wrap())
                .child(
                    text(&usage)
                        .font(font(12.0, 550.0).mono())
                        .wrap()
                        .color(color(theme::TEXT)),
                ),
        )
        .child(
            el().w_full()
                .h(11.0)
                .a11y_hidden()
                .child(track)
                .children(pace.map(|point| {
                    row()
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .child(el().w(0.0).grow(point))
                        .child(
                            el()
                                .w(2.0)
                                .h_full()
                                .radius(1.0)
                                .fill(color(theme::TEXT)),
                        )
                        .child(el().w(0.0).grow(100.0 - point))
                })),
        )
        .children((!window.amounts.is_empty()).then(|| {
            let spent: Vec<_> = window.amounts.iter().map(amount).collect();
            text(spent.join(" · "))
                .font(font(12.0, 500.0).mono())
                .wrap()
                .color(color(theme::TEXT))
        }))
        .child(label(&reset).wrap().label(pace.map_or_else(
            || reset.clone(),
            |point| format!("{reset}. Even usage pace: {point:.0}%"),
        )))
}

fn account(account: &Account, show_label: bool, now: u64, roomy: bool) -> El {
    let title = if show_label && !account.label.is_empty() {
        format!("{} · {}", account.provider.name(), account.label)
    } else {
        account.provider.name().to_owned()
    };
    col()
        .w_full()
        .gap(if roomy { 12.0 } else { 9.0 })
        .padding(if roomy { 14.0 } else { 10.0 })
        .radius(6.0)
        .fill(color(theme::PANEL))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(4.0)
                .items_center()
                .child(
                    text(title)
                        .font(font(13.0, 650.0))
                        .color(color(theme::TEXT))
                        .grow(1.0)
                        .min_w(58.0)
                        .wrap(),
                )
                .children(
                    account
                        .captured_at
                        .and_then(|at| relative_age(at, now))
                        .map(|age| {
                            label(if age == "now" {
                                "Read <1m ago".into()
                            } else {
                                format!("Read {age} ago")
                            })
                        }),
                ),
        )
        .children(account.windows.iter().map(|window| meter(window, now)))
}

pub(super) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
    let dialog = s.usage.as_ref()?;
    let pending = dialog.pending.is_some();
    let loading = pending && dialog.snapshot.accounts.is_empty();
    let narrow = width < 270.0;
    // Dialog padding: 14-16 points once there is room for it (DESIGN.md).
    let inset = if narrow { 6.0 } else { 16.0 };
    let now = unix_time();
    let action_height = if touch { 44.0 } else { 28.0 };
    let tabs = if servers::multiple(s) {
        let mut hosts = servers::list(s).into_iter().filter(|server| server.hq).peekable();
        hosts.peek().is_some().then(|| {
            let tabs: Vec<_> = hosts.map(|server| (format!("usage-server/{}", server.id), server)).collect();
            let keys: Vec<_> = tabs.iter().map(|(key, _)| key.clone()).collect();
            row()
                .key("usage-servers")
                .role("tablist")
                .label("Usage by server")
                .focus_group()
                .on_key(move |_: &mut State, event, tx| {
                    crate::ui::browse_tabs(&keys, event, tx, Some("usage-servers"))
                })
                .w_full()
                .h(action_height)
                .gap(4.)
                .px(if narrow { 6. } else { 12. })
                .scroll_x()
                .scroll_edge_fade(6.)
                .children(tabs.into_iter().map(|(key, server)| {
                    let id = server.id;
                    let active = id == dialog.server;
                    crate::ui::controls::pane_tab(
                        &key,
                        &server.name,
                        active,
                        move |s, tx| select_server(s, &id, tx),
                    )
                    .label(format!(
                        "Usage on {}{}",
                        server.name,
                        if active { ", selected" } else { "" }
                    ))
                    .help(&server.name)
                    .h(action_height)
                    .max_w((width - 55.).clamp(60., 152.))
                }))
        })
    } else {
        None
    };
    let mut content = col()
        .key("usage-content")
        .w_full()
        .min_h(0.0)
        .shrink()
        .px(inset)
        .pt(if narrow { 8.0 } else { 14.0 })
        .pb(inset)
        .gap(if narrow { 8.0 } else { 12.0 })
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if let Some(message) = &dialog.snapshot.message {
        let feedback = if dialog.snapshot.accounts.is_empty() {
            Feedback::Empty
        } else {
            Feedback::Warning
        };
        content = content.child(feedback.row(message).key("usage-message").padding(4.));
    }
    if dialog
        .snapshot
        .accounts
        .iter()
        .flat_map(|account| &account.windows)
        .any(|window| pace(window, now).is_some())
    {
        content = content.child(
            row().key("usage-pace").w_full().items_center().gap(6.)
                .px(if narrow { 4. } else { 14. })
                .child(
                    row().size(20., 5.).radius(2.5).fill(color(theme::BORDER))
                        .center().a11y_hidden()
                        .child(el().size(2., 11.).radius(1.).fill(color(theme::TEXT))),
                )
                .child(label("Time elapsed in each window").min_w(0.).grow(1.).wrap()),
        );
    }
    if loading {
        content = content.grow(1.).center().child(
            Feedback::Loading.row("Checking account limits…").max_w(196.),
        );
    } else if (s.hq_worker.is_some() && dialog.snapshot.message.is_none())
        || !dialog.snapshot.accounts.is_empty()
    {
        for provider in [Provider::Codex, Provider::Claude] {
            let mut entries = dialog
                .snapshot
                .accounts
                .iter()
                .filter(|entry| entry.provider == provider)
                .peekable();
            if entries.peek().is_none() {
                content = content.child(
                    label(format!(
                        "{} usage isn’t available on this host.{}",
                        provider.name(),
                        if provider == Provider::Claude { " Sign in to Claude Code on this host to see its limits." } else { "" }
                    ))
                    .wrap()
                    .padding(6.0),
                );
            } else {
                let multiple = entries.clone().count() > 1;
                content = content.children(entries.map(|entry| account(entry, multiple, now, !narrow)));
            }
        }
    }
    let can_refresh = servers::is_enabled(s, &dialog.server)
        && s.hq_worker
            .as_ref()
            .is_some_and(|worker| worker.has_server(&dialog.server));
    if !can_refresh {
        let name = servers::name(s, &dialog.server).unwrap_or_default();
        content = content.child(
            crate::ui::controls::settings_link(
                "usage-connection",
                if narrow { "Settings" } else { "Server settings" },
                name,
                action_height,
                |s, tx| {
                    if let Some(dialog) = s.usage.take() {
                        crate::connection_ui::from_usage(s, &dialog.server, dialog.return_focus, tx);
                    }
                },
            )
            .label(format!("Server settings, {name}"))
            .help(name)
            .press_on_return(),
        );
    }
    // Size to the accounts on this host. The panel hangs from a fixed top
    // edge, like the pickers, so Refresh and Close stay put while a reading
    // arrives, a window expires or a provider is missing.
    let panel = crate::ui::controls::dialog("usage-dialog", "Agent usage", theme::CHROME)
        .modal_tx(true, close)
        .on_key(|_: &mut State, event, tx| {
            crate::ui::controls::scroll_key("usage-content", event, tx)
        })
        .w(crate::ui::controls::search_width(width))
        .max_h(if height <= 200. { height - 8. } else { search_height(height) })
        .shrink();
    let refresh = can_refresh.then(|| {
        // The first reading shows its own progress in the body.
        let (icon, name) = if pending && !loading {
            (ActionIcon::Refreshing, "Checking usage")
        } else {
            (ActionIcon::Refresh, "Refresh usage")
        };
        icon_button("usage-refresh", name, icon, touch, |s, tx| load_usage(s, tx, true))
            .disable_action_if(pending)
    });
    Some(
        picker_overlay("usage-overlay", bounds).child(
            panel
                .child(
                    row()
                        .w_full()
                        .shrink_by(0.0)
                        .pl(if narrow { 6.0 } else { inset })
                        .pr(if narrow { 2.0 } else { 10.0 })
                        .gap(if narrow { 0.0 } else { 2.0 })
                        .items_center()
                        // Above a keyboard, give the height back to the meters.
                        .h(action_height + if narrow || height < 360. { 0.0 } else { 16.0 })
                        .child(
                            text(if narrow { "Usage" } else { "Agent usage" })
                                .font(font(if narrow { 14.0 } else { 15.0 }, 650.0))
                                .color(color(theme::TEXT))
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .children(refresh)
                        .child(
                            icon_button(CLOSE, "Close", ActionIcon::Close, touch, close)
                                .press_on_return(),
                        ),
                )
                .children(tabs)
                .child(divider())
                .child(content),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_servers_forgets_accounts_and_drops_late_replies() {
        let (sender, pending) = std::sync::mpsc::channel();
        let mut dialog = Dialog {
            snapshot: Snapshot {
                accounts: vec![Account {
                    provider: Provider::Codex,
                    label: "shared".into(),
                    captured_at: None,
                    windows: vec![],
                }],
                message: None,
            },
            pending: Some(pending),
            next_tick: Some(24),
            ..Dialog::default()
        };
        assert!(!dialog.switch_server(""));
        assert_eq!(dialog.snapshot.accounts.len(), 1);
        assert!(dialog.switch_server("mac"));
        assert!(dialog.snapshot.accounts.is_empty());
        assert!(dialog.next_tick.is_none());
        assert!(sender.send(Ok(Snapshot::default())).is_err());
    }

    #[test]
    fn countdown_repaints_at_the_next_window_boundary() {
        assert_eq!(seconds_to_tick(600, [555, 602, 720].into_iter()), 2);
        assert_eq!(seconds_to_tick(602, [555, 602, 720].into_iter()), 58);
        assert_eq!(seconds_to_tick(660, [720].into_iter()), 60);
        assert_eq!(seconds_to_tick(720, [720].into_iter()), 60);
    }

    #[test]
    fn reset_countdown_keeps_useful_precision_and_handles_rollover() {
        for (seconds, expected) in [
            (1, "1m"),
            (61, "2m"),
            (3599, "1h"),
            (3600, "1h"),
            (5 * 3600 - 61, "4h 59m"),
            (86400, "1d"),
            (7 * 86400 - 3600, "6d 23h"),
        ] {
            assert_eq!(countdown(seconds), expected);
        }
        assert!(reset_time(u64::MAX).is_none());
    }
}

#[test]
fn spend_amounts_read_like_the_providers_own_pages() {
    let row = |used, limit, unit: &str| amount(&Amount { used, limit, unit: unit.into() });
    assert_eq!(row(1234.5, 20000.0, "USD"), "$1,234.50 of $20,000.00");
    assert_eq!(row(0.004, 5.0, "USD"), "$0.00 of $5.00");
    assert_eq!(row(98765.4, 1_000_000.0, "credits"), "98,765 of 1,000,000 credits");
    assert_eq!(row(2.5, 40.0, "credits"), "2.5 of 40 credits");
    assert_eq!(row(12.0, 300.0, "EUR"), "12.00 EUR of 300.00 EUR");
}

#[test]
fn usage_reserves_exhaustion_for_the_true_limit() {
    for (used, expected) in [
        (0.0, "0% used · 100% left"),
        (0.001, "<0.1% used · >99.9% left"),
        (42.75, "42.8% used · 57.2% left"),
        (99.99, ">99.9% used · <0.1% left"),
        (100.0, "100% used · 0% left"),
    ] {
        assert_eq!(usage_summary(used), expected);
    }
}
