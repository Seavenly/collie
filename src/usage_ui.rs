//! Agent usage: each provider's spend and limits from its account, and what
//! the sessions Collie started used, by day, model and task. "All hosts"
//! adds the hosts together and counts an account seen from several once.
use crate::ui::ActionAvailability;
use std::{
    collections::BTreeMap,
    sync::mpsc::{Receiver, TryRecvError},
    time::Duration,
};

use collie::server_api::usage::{
    Account, Amount, Kinds, ModelUse, Provider, Snapshot, Source, TaskUse, Window,
};
use rune::{Align, El, GridTrack, ScrollSpec, Tx, col, el, row, text};

use crate::{
    State, servers, theme,
    ui::{
        color,
        controls::{ActionIcon, Feedback, close_button, dialog_header, icon_button, toolbar_button},
        divider, font, form_overlay, label, relative_age, unix_time,
    },
};

const POLL: Duration = Duration::from_millis(150);
const CLOSE: &str = "usage-close";
const PROVIDERS: [Provider; 2] = [Provider::Codex, Provider::Claude];

#[derive(Clone, PartialEq, Eq, Debug)]
enum Scope {
    /// Every host with Collie Server, added together.
    All,
    /// One host. The only host is "".
    Host(String),
}

#[derive(Default)]
struct Host {
    id: String,
    source: Option<Source>,
    pending: Option<Receiver<Result<Snapshot, String>>>,
    snapshot: Option<Snapshot>,
    error: Option<String>,
}

impl Host {
    fn warning(&self, name: Option<&str>) -> Option<String> {
        // A connection failure supersedes any warning from the cached snapshot.
        let error = self.error.as_ref().or_else(|| self.snapshot.as_ref()?.message.as_ref())?;
        Some(match name {
            Some(name) => format!("{name}: {error}"),
            None => error.clone(),
        })
    }
}

pub(super) struct Dialog {
    return_focus: Option<String>,
    scope: Scope,
    /// The month shown, as "2026-12"; None is this month.
    month: Option<String>,
    hosts: Vec<Host>,
    message: Option<String>,
    next_tick: Option<u64>,
    next_read: Option<u64>,
    /// The provider shown when the window is too narrow for both.
    provider: Provider,
}

impl Default for Dialog {
    fn default() -> Self {
        Self {
            return_focus: None,
            scope: Scope::Host(String::new()),
            month: None,
            hosts: Vec::new(),
            message: None,
            next_tick: None,
            next_read: None,
            provider: Provider::Codex,
        }
    }
}

pub(crate) fn button(s: &State) -> El {
    let problem = s.usage_watch.problem;
    toolbar_button("show-agent-usage", "Usage", false, open)
        .label(if problem {
            "Agent usage. Some usage couldn’t be collected."
        } else {
            "Agent usage"
        })
        .h(44.0)
        .min_w(44.0)
        .press_on_return()
        // A quiet mark, not a count: the dialog explains what is missing.
        .children(problem.then(|| {
            el().key("show-agent-usage/problem")
                .size(6., 6.)
                .radius(3.)
                .fill(color(theme::WORKING))
                .pin(None, Some(7.), Some(5.), None)
                .a11y_hidden()
        }))
}

/// How often the hosts are asked whether collection failed.
const WATCH: u64 = 15 * 60;

/// Whether any host lately failed to collect usage, for the Usage button.
#[derive(Default)]
pub(super) struct Watch {
    next: u64,
    pending: Vec<Receiver<bool>>,
    found: bool,
    pub(crate) problem: bool,
}

pub(super) fn watch(s: &mut State, tx: &mut Tx) -> bool {
    let now = unix_time();
    if s.usage_watch.pending.is_empty() {
        if now < s.usage_watch.next {
            return false;
        }
        let Some(worker) = s.server_worker.clone() else {
            return false;
        };
        let hosts = scope_hosts(s, &Scope::All);
        let hosts = if hosts.is_empty() && !servers::multiple(s) { vec![String::new()] } else { hosts };
        let watch = &mut s.usage_watch;
        watch.next = now + WATCH;
        watch.found = false;
        watch.pending = hosts.iter().filter_map(|id| worker.usage_problems(id).ok()).collect();
        tx.wake_after(Duration::from_secs(WATCH));
        tx.wake_after(POLL);
        return false;
    }
    let watch = &mut s.usage_watch;
    watch.pending.retain(|pending| match pending.try_recv() {
        Ok(problem) => {
            watch.found |= problem;
            false
        }
        Err(TryRecvError::Empty) => true,
        Err(TryRecvError::Disconnected) => false,
    });
    if !watch.pending.is_empty() {
        tx.wake_after(POLL);
        return false;
    }
    let changed = watch.problem != watch.found;
    watch.problem = watch.found;
    tx.wake_after(Duration::from_secs(watch.next.saturating_sub(now).max(1)));
    changed
}

fn server_hosts(s: &State) -> Vec<servers::Server> {
    servers::list(s).into_iter().filter(|server| server.workspace_enabled).collect()
}

fn select_scope(s: &mut State, scope: Scope, tx: &mut Tx) {
    let Some(dialog) = &mut s.usage else { return };
    if !dialog.switch_scope(scope) {
        return;
    }
    tx.scroll_to_instant("usage-content", 0., 0.);
    load_usage(s, tx, false);
}

fn select_month(s: &mut State, month: String, tx: &mut Tx) {
    let Some(dialog) = &mut s.usage else { return };
    let month = (month != this_month()).then_some(month);
    if dialog.month == month {
        return;
    }
    dialog.month = month;
    // A month's history replaces the last one's; the live meters stay.
    for host in &mut dialog.hosts {
        host.pending = None;
        if let Some(snapshot) = &mut host.snapshot {
            snapshot.history = None;
        }
    }
    load_usage(s, tx, false);
}

pub(super) fn open(s: &mut State, tx: &mut Tx) {
    if s.usage.is_some() {
        return;
    }
    let scope = if servers::multiple(s) {
        Scope::All
    } else {
        Scope::Host(String::new())
    };
    let origin = tx.focused().map(str::to_owned);
    open_scope(s, tx, scope, origin);
}

// A detour through server settings can change the connection. Re-read
// account data for the same host, never reuse the previous worker's reply.
pub(super) fn open_for(s: &mut State, tx: &mut Tx, server: String, return_focus: Option<String>) {
    open_scope(s, tx, Scope::Host(server), return_focus);
}

fn open_scope(s: &mut State, tx: &mut Tx, scope: Scope, return_focus: Option<String>) {
    if servers::multiple(s) {
        tx.scroll_into_view_in("usage-servers", tab_key(&scope));
    }
    s.usage = Some(Dialog {
        scope,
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

fn tab_key(scope: &Scope) -> String {
    match scope {
        Scope::All => "usage-server-all".into(),
        Scope::Host(id) => format!("usage-server/{id}"),
    }
}

/// The hosts a scope reads: every connected Collie Server host, or the one chosen.
fn scope_hosts(s: &State, scope: &Scope) -> Vec<String> {
    match scope {
        Scope::Host(id) => vec![id.clone()],
        Scope::All => server_hosts(s)
            .into_iter()
            .filter(|server| {
                server.enabled
                    && s.server_worker
                        .as_ref()
                        .is_some_and(|worker| worker.has_server(&server.id))
            })
            .map(|server| server.id)
            .collect(),
    }
}

fn load_usage(s: &mut State, tx: &mut Tx, refresh: bool) {
    let Some(scope) = s.usage.as_ref().map(|dialog| dialog.scope.clone()) else {
        return;
    };
    let ids = scope_hosts(s, &scope);
    let enabled: Vec<bool> = ids.iter().map(|id| servers::is_enabled(s, id)).collect();
    let worker = s.server_worker.clone();
    let Some(dialog) = &mut s.usage else { return };
    dialog.message = None;
    dialog.next_read = Some(unix_time() + WATCH);
    tx.wake_after(Duration::from_secs(WATCH));
    if ids.is_empty() || (matches!(scope, Scope::Host(_)) && !enabled[0]) {
        tx.scroll_to_instant("usage-content", 0., 0.);
        dialog.message = Some(if matches!(scope, Scope::All) {
            "Connect a server with Collie Server to see account usage.".into()
        } else {
            "Connect this server to see its account limits.".into()
        });
        return;
    }
    let Some(worker) = worker else {
        dialog.message = Some("Connect to Collie Server to check usage.".into());
        return;
    };
    dialog.hosts.retain(|host| ids.contains(&host.id));
    let month = dialog.month.clone();
    for id in ids {
        let index = match dialog.hosts.iter().position(|host| host.id == id) {
            Some(index) => index,
            None => {
                dialog.hosts.push(Host {
                    id: id.clone(),
                    ..Default::default()
                });
                dialog.hosts.len() - 1
            }
        };
        let host = &mut dialog.hosts[index];
        if host.pending.is_some() {
            continue;
        }
        match worker.request_usage(&id, refresh, month.as_deref()) {
            Ok(pending) => {
                host.source = worker.usage_source(&id);
                host.pending = Some(pending);
                host.error = None;
            }
            Err(error) => host.error = Some(error.to_string()),
        }
    }
    tx.wake_after(POLL);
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
    // A provider account can appear on several hosts. Forget every reading
    // and drop the old receivers before reading another scope.
    fn switch_scope(&mut self, scope: Scope) -> bool {
        if self.scope == scope {
            return false;
        }
        self.scope = scope;
        self.hosts.clear();
        self.message = None;
        self.next_tick = None;
        true
    }

    fn snapshots(&self) -> impl Iterator<Item = (&str, &Snapshot)> {
        self.hosts
            .iter()
            .filter_map(|host| Some((host.id.as_str(), host.snapshot.as_ref()?)))
    }

    fn pending(&self) -> bool {
        self.hosts.iter().any(|host| host.pending.is_some())
    }

    fn schedule_tick(&mut self, now: u64, tx: &mut Tx) {
        let resets: Vec<u64> = self
            .snapshots()
            .flat_map(|(_, snapshot)| &snapshot.accounts)
            .flat_map(|account| &account.windows)
            .filter_map(|window| window.resets_at)
            .collect();
        if resets.is_empty() {
            self.next_tick = None;
            return;
        }
        let delay = seconds_to_tick(now, resets.into_iter());
        self.next_tick = Some(now + delay);
        tx.wake_after(Duration::from_secs(delay));
    }
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(dialog) = &mut s.usage else {
        return false;
    };
    let stale = dialog.hosts.iter().any(|host| {
        host.source
            .as_ref()
            .is_some_and(|source| s.server_worker.as_ref().is_none_or(|server_api| !source.current(server_api, &host.id)))
    });
    if stale {
        close(s, tx);
        return true;
    }
    let now = unix_time();
    if dialog.next_read.is_some_and(|at| now >= at) && !dialog.pending() {
        load_usage(s, tx, false);
        return true;
    }
    let tick = dialog
        .next_tick
        .is_some_and(|at| at <= now || at - now > 60);
    if tick {
        dialog.schedule_tick(now, tx);
    }
    let mut changed = false;
    for host in &mut dialog.hosts {
        let Some(pending) = &host.pending else { continue };
        let response = match pending.try_recv() {
            Ok(response) => response,
            Err(TryRecvError::Disconnected) => Err("Could not load account usage.".into()),
            Err(TryRecvError::Empty) => continue,
        };
        host.pending = None;
        changed = true;
        match response {
            Ok(snapshot) => {
                host.error = None;
                host.snapshot = Some(snapshot);
            }
            Err(error) => host.error = Some(error),
        }
    }
    if dialog.pending() {
        tx.wake_after(POLL);
    }
    if changed && !dialog.pending() && dialog.month.is_none() {
        s.usage_watch.problem = dialog.snapshots().any(|(_, snap)| {
            snap.history
                .as_ref()
                .is_some_and(|h| h.providers.iter().any(|p| p.problem.is_some()))
        });
    }
    let Some(dialog) = &mut s.usage else { return true };
    if changed {
        dialog.schedule_tick(now, tx);
        let reported = dialog.hosts.iter().any(|host| {
            host.error.is_some() || host.snapshot.as_ref().is_some_and(|snap| snap.message.is_some())
        });
        if reported {
            // A refresh can retain stale meters and the previous scroll offset.
            tx.scroll_to_instant("usage-content", 0., 0.);
        }
    }
    changed || tick
}

// ----- Time and numbers -----

fn local(at: u64) -> Option<time::OffsetDateTime> {
    let utc = time::OffsetDateTime::from_unix_timestamp(at.try_into().ok()?).ok()?;
    Some(match time::UtcOffset::local_offset_at(utc) {
        Ok(offset) => utc.checked_to_offset(offset)?,
        Err(_) => utc,
    })
}

fn this_month() -> String {
    local(unix_time()).map_or_else(String::new, |now| {
        format!("{:04}-{:02}", now.year(), u8::from(now.month()))
    })
}

/// "2026-12" as (year, month).
fn parse_month(month: &str) -> Option<(i32, time::Month)> {
    let (year, number) = month.split_once('-')?;
    Some((year.parse().ok()?, time::Month::try_from(number.parse::<u8>().ok()?).ok()?))
}

fn shift_month(month: &str, by: i32) -> Option<String> {
    let (year, number) = parse_month(month)?;
    let index = year * 12 + i32::from(u8::from(number)) - 1 + by;
    Some(format!("{:04}-{:02}", index.div_euclid(12), index.rem_euclid(12) + 1))
}

fn month_title(month: &str) -> String {
    parse_month(month).map_or_else(|| month.to_owned(), |(year, m)| format!("{m} {year}"))
}

fn month_short(month: &str) -> String {
    parse_month(month).map_or_else(String::new, |(_, m)| format!("{:.3}", m.to_string()))
}

fn days_in(month: &str) -> u8 {
    parse_month(month).map_or(30, |(year, m)| m.length(year))
}

fn day_name(month: &str, day: u8) -> String {
    format!("{} {day}", month_short(month))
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

/// "09:14" today, otherwise "Dec 22".
fn clock(at: u64, now: u64) -> Option<String> {
    let (at, today) = (local(at)?, local(now)?);
    Some(if at.date() == today.date() {
        format!("{:02}:{:02}", at.hour(), at.minute())
    } else {
        format!("{:.3} {}", at.month().to_string(), at.day())
    })
}

fn date(at: u64) -> Option<String> {
    let at = local(at)?;
    Some(format!("{:.3} {}", at.month().to_string(), at.day()))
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

/// Token counts the way the charts label them: 950, 21.4K, 6.5M, 1.2B.
fn tokens(value: u64) -> String {
    let value = value as f64;
    for (scale, unit) in [(1e9, "B"), (1e6, "M"), (1e3, "K")] {
        if value >= scale {
            let n = value / scale;
            return if n >= 100.0 {
                format!("{n:.0}{unit}")
            } else {
                format!("{n:.1}{unit}")
            };
        }
    }
    format!("{value:.0}")
}

/// An axis tick: 10M, 2.5M, 500K.
fn tick(value: f64) -> String {
    tokens(value as u64).replace(".0", "")
}

fn dollars(value: f64) -> String {
    if value >= 1000.0 {
        format!("${}", grouped(value, 0))
    } else {
        format!("${}", grouped(value, 2))
    }
}

fn share(part: f64, whole: f64) -> String {
    if whole <= 0.0 {
        return String::new();
    }
    match (100.0 * part / whole).round() {
        0.0 if part > 0.0 => "<1%".into(),
        n => format!("{n:.0}%"),
    }
}

/// A chart scale: the top of the axis and its two gridlines, at round steps.
fn scale(max: f64) -> (f64, [f64; 2]) {
    if !(max > 0.0) {
        return (1.0, [0.5, 1.0]);
    }
    let magnitude = 10f64.powf((max / 2.0).log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|n| n * magnitude)
        .find(|step| 2.0 * step >= max)
        .unwrap_or(10.0 * magnitude);
    (2.0 * step, [step, 2.0 * step])
}

/// Rolling windows read as their length.
fn window_name(label: &str) -> String {
    let (head, tail) = label.split_once(' ').unwrap_or((label, ""));
    let name = match head {
        "5h" => "5-hour",
        "7d" => "Weekly",
        "1d" => "Daily",
        "30d" => "Monthly",
        _ => return label.to_owned(),
    };
    if tail.is_empty() {
        name.to_owned()
    } else {
        format!("{name} {tail}")
    }
}

fn problem_text(problem: &str) -> &'static str {
    match problem {
        "format" => "Its session format changed, so newer sessions aren’t counted yet.",
        "unreadable" => "Collie couldn’t read its session logs.",
        "slow" => "Codex took too long to report session usage.",
        _ => "It didn’t report session usage.",
    }
}

// ----- What the hosts report, added together -----

struct Problem {
    host: String,
    reason: String,
    through: Option<u64>,
}

/// One month's spend: what was spent, of what, and its dollars if known.
#[derive(Clone, Copy, Default)]
struct Spend {
    usd: Option<f64>,
    captured_at: u64,
}

#[derive(Default)]
struct Overview {
    live: Option<Account>,
    /// Hosts that counted this provider's sessions this month.
    hosts: usize,
    since: Option<u64>,
    problem: Option<Problem>,
    days: BTreeMap<String, Kinds>,
    total: Kinds,
    models: Vec<ModelUse>,
    tasks: Vec<TaskUse>,
    /// The account's own total for the month, where the provider reports it.
    account_tokens: Option<u64>,
    account_days: BTreeMap<String, u64>,
    spend: BTreeMap<String, Spend>,
    /// The month's spend reading, for months the live meters no longer show.
    month_spend: Option<collie::server_api::usage::MonthSpend>,
    history: bool,
}

impl Overview {
    fn billed(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.windows.iter().any(|w| !w.amounts.is_empty()))
            || self.month_spend.is_some()
    }

    fn total_cost(&self) -> f64 {
        self.models.iter().map(|m| m.cost as f64).sum()
    }

    fn total_usd(&self) -> Option<f64> {
        self.models.iter().map(|m| m.usd).sum()
    }
}

fn gather(snapshots: &[(String, &Snapshot)], provider: Provider, month: &str) -> Overview {
    let mut o = Overview::default();
    // The freshest live reading of each account.
    let mut live: BTreeMap<String, Account> = BTreeMap::new();
    #[derive(Default)]
    struct CombinedAccount {
        tokens: Option<u64>,
        days: BTreeMap<String, (Option<u64>, u64)>,
        spend: BTreeMap<String, collie::server_api::usage::MonthSpend>,
    }
    let mut accounts: BTreeMap<String, CombinedAccount> = BTreeMap::new();
    let mut models: Vec<ModelUse> = Vec::new();
    let mut tasks: Vec<TaskUse> = Vec::new();
    for (host, snapshot) in snapshots {
        for account in snapshot.accounts.iter().filter(|a| a.provider == provider) {
            let key = if account.account.is_empty() {
                format!("host:{host}")
            } else {
                account.account.clone()
            };
            let newer = live
                .get(&key)
                .is_none_or(|known| account.captured_at > known.captured_at);
            if newer {
                live.insert(key, account.clone());
            }
        }
        let Some(history) = snapshot
            .history
            .as_ref()
            .filter(|h| h.month == month)
            .and_then(|h| h.providers.iter().find(|p| p.provider == provider))
        else {
            continue;
        };
        o.history = true;
        if history.since.is_some() {
            o.hosts += 1;
            o.since = o.since.min(history.since).or(history.since);
        }
        if let Some(reason) = &history.problem
            && o.problem.is_none()
        {
            o.problem = Some(Problem {
                host: host.clone(),
                reason: reason.clone(),
                through: history.collected_at.or(history.since),
            });
        }
        for day in &history.days {
            o.days.entry(day.day.clone()).or_default().add(&day.tokens);
            o.total.add(&day.tokens);
        }
        for model in &history.models {
            match models
                .iter_mut()
                .find(|m| m.model == model.model && m.effort == model.effort && m.fast == model.fast)
            {
                Some(known) => {
                    known.tokens.add(&model.tokens);
                    known.cost += model.cost;
                    known.usd = known.usd.zip(model.usd).map(|(a, b)| a + b);
                }
                None => models.push(model.clone()),
            }
        }
        for task in &history.tasks {
            match tasks
                .iter_mut()
                .find(|t| t.title == task.title && t.repo == task.repo)
            {
                Some(known) => {
                    known.sessions += task.sessions;
                    known.unpriced |= task.unpriced;
                    known.tokens += task.tokens;
                    known.cost += task.cost;
                    known.usd = known.usd.zip(task.usd).map(|(a, b)| a + b);
                }
                None => tasks.push(task.clone()),
            }
        }
        for account in &history.accounts {
            let entry = accounts.entry(account.account.clone()).or_default();
            entry.tokens = entry.tokens.max(account.tokens);
            // A shared account can have different history coverage on each host.
            for (day, count) in &account.days {
                let reading = entry.days.entry(day.clone()).or_default();
                *reading = (*reading).max((account.updated, *count));
            }
            for spend in &account.spend {
                let newer = entry
                    .spend
                    .get(&spend.month)
                    .is_none_or(|known| spend.captured_at > known.captured_at);
                if newer {
                    entry.spend.insert(spend.month.clone(), spend.clone());
                }
            }
        }
    }
    o.live = live.into_values().max_by_key(|account| account.captured_at);
    models.sort_by(|a, b| b.cost.cmp(&a.cost).then(b.tokens.total().cmp(&a.tokens.total())));
    tasks.sort_by(|a, b| b.cost.cmp(&a.cost).then(b.tokens.cmp(&a.tokens)));
    tasks.truncate(5);
    o.models = models;
    o.tasks = tasks;
    for CombinedAccount { tokens, days, spend } in accounts.into_values() {
        if !days.is_empty() {
            for (day, (_, count)) in days {
                *o.account_days.entry(day).or_default() += count;
                *o.account_tokens.get_or_insert(0) += count;
            }
        } else if let Some(tokens) = tokens {
            *o.account_tokens.get_or_insert(0) += tokens;
        }
        for (key, reading) in spend {
            if key == month {
                o.month_spend = Some(reading.clone());
            }
            let entry = o.spend.entry(key).or_default();
            entry.usd = match (entry.usd, reading.usd) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            };
            entry.captured_at = entry.captured_at.max(reading.captured_at);
        }
    }
    o
}

// ----- Drawing -----

fn ink(provider: Provider) -> theme::Role {
    match provider {
        Provider::Codex => theme::ACCENT,
        Provider::Claude => theme::IRIS,
    }
}

const KINDS: [(&str, theme::Role); 4] = [
    ("Input", theme::INFO),
    ("Cached input", theme::PINE),
    ("Cache write", theme::IRIS),
    ("Output", theme::HOST_PEACH),
];

fn kind_values(t: &Kinds) -> [u64; 4] {
    [t.input, t.cached, t.cache_write, t.output]
}

fn mono(content: impl Into<String>, size: f32) -> El {
    text(content)
        .font(font(size, 550.0).mono())
        .color(color(theme::TEXT))
        .nowrap()
}

fn quiet(content: impl Into<String>) -> El {
    text(content).font(font(11.0, 500.0)).color(color(theme::QUIET))
}

fn heading(title: &str, note: Option<&str>) -> El {
    row()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(8.)
        .child(text(title).font(font(13.0, 600.0)).color(color(theme::TEXT)))
        .children(note.map(|n| quiet(n).wrap().min_w(0.)))
}

fn track(fraction: f32, fill: theme::Role, height: f32) -> El {
    let fraction = fraction.clamp(0.0, 1.0) * 100.0;
    row()
        .w_full()
        .h(height)
        .radius(height / 2.)
        .clip_rounded(height / 2.)
        .fill(color(theme::BORDER))
        .a11y_hidden()
        .children((fraction > 0.0).then(|| el().w(0.0).h_full().grow(fraction).fill(color(fill))))
        .children((fraction < 100.0).then(|| el().w(0.0).h_full().grow(100.0 - fraction)))
}

fn meter(window: &Window, now: u64, provider: Provider, note: Option<El>) -> El {
    let used = window.used.clamp(0.0, 100.0);
    let fill = if used >= 95.0 { theme::WORKING } else { ink(provider) };
    let name = window_name(&window.label);
    if window.resets_at.is_some_and(|at| at <= now) {
        return label(format!("{name} · Reset passed. Refresh for new limits.")).wrap();
    }
    let reset = match window.resets_at {
        Some(at) if let Some(clock) = reset_time(at) => {
            format!("Resets in {} · {clock}", countdown(at - now))
        }
        _ => "Reset time unavailable".to_owned(),
    };
    let usage = usage_summary(used);
    let pace = pace(window, now);
    col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(4.0)
                .child(label(&name).grow(1.0).min_w(38.0).wrap())
                .child(mono(&usage, 12.0).wrap()),
        )
        .child(
            el().w_full()
                .h(11.0)
                .a11y_hidden()
                .child(track(used / 100.0, fill, 5.0).pin(Some(0.0), Some(3.0), Some(0.0), None))
                .children(pace.map(|point| {
                    row()
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .child(el().w(0.0).grow(point))
                        .child(el().w(2.0).h_full().radius(1.0).fill(color(theme::TEXT)))
                        .child(el().w(0.0).grow(100.0 - point))
                })),
        )
        .children((!window.amounts.is_empty()).then(|| {
            let spent: Vec<_> = window.amounts.iter().map(amount).collect();
            mono(spent.join(" · "), 12.0).wrap()
        }))
        .children(note)
        .child(label(&reset).wrap().label(pace.map_or_else(
            || reset.clone(),
            |point| format!("{reset}. Even usage pace: {point:.0}%"),
        )))
}

/// At this pace, where the month's spend ends up.
fn projection(window: &Window, now: u64) -> Option<El> {
    let elapsed = pace(window, now)? / 100.0;
    let spent = window.amounts.iter().find(|a| a.unit != "credits")?;
    if elapsed < 0.05 || spent.limit <= 0.0 {
        return None;
    }
    let projected = spent.used / f64::from(elapsed);
    let end = window.resets_at.and_then(date)?;
    let (tone, rest) = if projected <= spent.limit {
        (theme::GREEN, format!("{} to spare", quantity(spent.limit - projected, &spent.unit)))
    } else {
        (theme::WORKING, format!("{} over", quantity(projected - spent.limit, &spent.unit)))
    };
    Some(
        text(format!("Projected {} by {end} · {rest}", quantity(projected, &spent.unit)))
            .font(font(12.0, 500.0))
            .color(color(tone))
            .wrap(),
    )
}

struct Context {
    now: u64,
    month: String,
    current: bool,
    /// Several hosts are added together.
    all: bool,
    /// The view covers every host Collie knows, so the rest of an account's
    /// use happened outside Collie.
    every: bool,
    narrow: bool,
}

fn header(provider: Provider, o: &Overview, cx: &Context) -> El {
    let plan = o.live.as_ref().map(|a| a.label.as_str()).filter(|l| !l.is_empty());
    row()
        .w_full()
        .items_center()
        .gap(8.)
        .child(text(provider.name()).font(font(14.0, 700.0)).color(color(theme::TEXT)))
        .children(plan.map(|plan| {
            text(plan)
                .font(font(11.0, 550.0))
                .color(color(theme::MUTED))
                .px(5.)
                .py(1.)
                .radius(4.)
                .border(1., color(theme::BORDER))
        }))
        .child(el().grow(1.))
        .children(
            o.live
                .as_ref()
                .and_then(|a| a.captured_at)
                .filter(|_| cx.current)
                .and_then(|at| Some((clock(at, cx.now)?, relative_age(at, cx.now))))
                .map(|(at, age)| {
                    label(format!("Updated {at}"))
                        .label(match age.as_deref() {
                            Some("now") | None => "Read under a minute ago".into(),
                            Some(age) => format!("Read {age} ago"),
                        })
                }),
        )
}

fn spend_section(provider: Provider, o: &Overview, cx: &Context) -> El {
    let mut section = col().w_full().gap(10.);
    if cx.current
        && let Some(live) = &o.live
    {
        let (spend, limits): (Vec<&Window>, Vec<&Window>) =
            live.windows.iter().partition(|w| !w.amounts.is_empty());
        for window in spend {
            section = section.child(meter(window, cx.now, provider, projection(window, cx.now)));
        }
        if !limits.is_empty() {
            section = section.child(text("Limits").font(font(13.0, 600.0)).color(color(theme::TEXT))).child(
                // One window spans its column; several share it.
                el().w_full()
                    .auto_fit_columns(180.)
                    .gap(14.)
                    .children(limits.into_iter().map(|w| meter(w, cx.now, provider, None))),
            );
        }
        return section;
    }
    if let Some(spend) = &o.month_spend {
        let figure = match spend.unit.as_str() {
            "credits" => format!(
                "{}{}",
                spend.usd.map(|usd| format!("{} · ", dollars(usd))).unwrap_or_default(),
                amount(&Amount { used: spend.used, limit: spend.limit, unit: spend.unit.clone() })
            ),
            unit => amount(&Amount { used: spend.used, limit: spend.limit, unit: unit.into() }),
        };
        let used = if spend.limit > 0.0 { (spend.used / spend.limit) as f32 } else { 0.0 };
        section = section
            .child(
                row()
                    .w_full()
                    .child(label("Monthly spend").grow(1.))
                    .child(mono(format!("{:.1}% used", 100.0 * used), 12.)),
            )
            .child(track(used, ink(provider), 5.))
            .child(mono(figure, 12.).wrap())
            .children(date(spend.captured_at).map(|at| label(format!("Last read {at}"))));
    } else if !cx.current {
        section = section.child(label("No spend was recorded this month.").wrap());
    }
    section
}

fn coverage(provider: Provider, o: &Overview, cx: &Context) -> El {
    if let Some(total) = o.account_tokens {
        return row()
            .w_full()
            .items_center()
            .gap(8.)
            .child(text("Account tokens this month").font(font(13., 600.)).color(color(theme::TEXT)).grow(1.).wrap())
            .child(mono(tokens(total), 13.));
    }
    let hosts = match (cx.all, o.hosts) {
        (true, n) if n > 1 => format!("From Collie sessions on {n} hosts"),
        (true, _) => "From Collie sessions on 1 host".into(),
        (false, _) => "From Collie sessions on this host".into(),
    };
    let since = o
        .since
        .filter(|at| local(*at).is_some_and(|d| format!("{:04}-{:02}", d.year(), u8::from(d.month())) == cx.month))
        .and_then(date)
        .map(|at| format!(" · counting since {at}"));
    let through = o
        .problem
        .as_ref()
        .map(|p| format!(" · through {}", p.through.and_then(date).unwrap_or_else(|| "now".into())));
    let mut line = col()
        .w_full()
        .gap(2.)
        .px(10.)
        .py(7.)
        .radius(5.)
        .fill(color(theme::FIELD))
        .label(format!(
            "{} usage {hosts}{}{}",
            provider.name(),
            since.clone().unwrap_or_default(),
            through.clone().unwrap_or_default()
        ))
        .child(label(format!("{hosts}{}", since.unwrap_or_default())).w_full().wrap().a11y_hidden());
    if let Some(through) = through {
        line = line.child(
            text(through.trim_start_matches(" · ").to_owned())
                .font(type_control())
                .color(color(theme::WORKING))
                .w_full()
                .wrap()
                .a11y_hidden(),
        );
    }
    line
}

fn type_control() -> rune::TextStyle {
    font(12.0, 500.0)
}

fn day_chart(provider: Provider, o: &Overview, cx: &Context) -> El {
    let count = days_in(&cx.month);
    let today = local(cx.now).filter(|_| cx.current).map(|d| d.day());
    let account = !o.account_days.is_empty();
    let through = o.problem.as_ref().filter(|_| !account).and_then(|p| p.through).and_then(local).map(|d| d.day());
    let values: Vec<u64> = (1..=count)
        .map(|day| {
            let key = format!("{}-{day:02}", cx.month);
            if account {
                o.account_days.get(&key).copied().unwrap_or_default()
            } else {
                o.days.get(&key).map_or(0, Kinds::total)
            }
        })
        .collect();
    let elapsed = today.unwrap_or(count);
    let active = values.iter().take(elapsed as usize).filter(|v| **v > 0).count();
    let peak = values
        .iter()
        .enumerate()
        .max_by_key(|(_, v)| **v)
        .filter(|(_, v)| **v > 0);
    let note = match peak {
        Some((day, value)) => format!(
            "active {active} of {elapsed} days · peak {}, {}",
            day_name(&cx.month, day as u8 + 1),
            tokens(*value)
        ),
        None => "no tokens reported".into(),
    };
    let (top, lines) = scale(values.iter().copied().max().unwrap_or(0) as f64);
    const HEIGHT: f32 = 76.;
    let bars = row()
        .w_full()
        .h(HEIGHT)
        .items_end()
        .gap(if cx.narrow { 1. } else { 2. })
        .a11y_hidden()
        .children(values.iter().enumerate().map(|(index, value)| {
            let day = index as u8 + 1;
            let missing = through.is_some_and(|t| day > t) && today.is_none_or(|t| day <= t);
            let bar = el().w(0.).grow(1.);
            if missing {
                return bar
                    .h(HEIGHT * 0.35)
                    .radius(2.)
                    .border(1., color(theme::WORKING))
                    .border_dash(3., 2.);
            }
            let height = (*value as f64 / top * f64::from(HEIGHT)) as f32;
            bar.h(if *value > 0 { height.max(2.) } else { 0. })
                .corners([2., 2., 0., 0.])
                .fill(color(ink(provider)))
                .opacity(if Some(day) == today { 1.0 } else { 0.72 })
        }));
    let grid = el()
        .w_full()
        .h(HEIGHT)
        .children(lines.iter().map(|line| {
            let y = HEIGHT - (*line / top) as f32 * HEIGHT;
            el().pin(Some(0.), Some(y), Some(0.), None)
                .h(1.)
                .border_sides([0., 1., 0., 0.], color(theme::BORDER))
                .border_dash(2., 3.)
        }))
        .child(bars.pin(Some(0.), Some(0.), Some(0.), Some(0.)));
    let axis = col()
        .w(30.)
        .h(HEIGHT)
        .a11y_hidden()
        .children(lines.iter().map(|line| {
            let y = HEIGHT - (*line / top) as f32 * HEIGHT;
            quiet(tick(*line)).pin(Some(0.), Some((y - 13.).max(0.)), None, None)
        }));
    // Each end label sits under its own bar; Today under today's, unless it
    // would crowd an end.
    let ends = el()
        .w_full()
        .h(14.)
        .a11y_hidden()
        .child(quiet(day_name(&cx.month, 1)).pin(Some(30.), Some(0.), None, None))
        .child(quiet(day_name(&cx.month, count)).pin(None, Some(0.), Some(0.), None))
        .children(today.filter(|day| (4..=count.saturating_sub(4)).contains(day)).map(|day| {
            let at = (f32::from(day) - 0.5) / f32::from(count);
            row()
                .pin(Some(30.), Some(0.), Some(0.), None)
                .child(el().w(0.).grow(at))
                .child(quiet("Today").w(40.).ml(-20.).align(Align::Center))
                .child(el().w(0.).grow(1. - at))
        }));
    col()
        .w_full()
        .gap(6.)
        .child(heading(if account { "Tokens by day" } else { "Session tokens by day" }, Some(&note)))
        .child(
            row()
                .w_full()
                .role("img")
                .label(format!("{} tokens by day: {note}", provider.name()))
                .child(axis)
                .child(grid.grow(1.).min_w(0.)),
        )
        .child(ends)
}

fn month_tokens(provider: Provider, o: &Overview, cx: &Context) -> El {
    let values = kind_values(&o.total);
    let total = o.total.total();
    let bar = row()
        .w_full()
        .h(8.)
        .radius(4.)
        .clip_rounded(4.)
        .gap(1.)
        .fill(color(theme::BORDER))
        .a11y_hidden()
        .children(
            values
                .iter()
                .zip(KINDS)
                .filter(|(v, _)| **v > 0)
                .map(|(v, (_, tone))| el().w(0.).h_full().grow(*v as f32).fill(color(tone))),
        );
    let legend = row()
        .w_full()
        .flex_wrap()
        .gap(12.)
        .children(values.iter().zip(KINDS).filter(|(v, _)| **v > 0 || provider == Provider::Claude).map(
            |(v, (name, tone))| {
                row()
                    .items_center()
                    .gap(5.)
                    .label(format!("{name} {}", tokens(*v)))
                    .child(el().size(8., 8.).radius(2.).fill(color(tone)).a11y_hidden())
                    .child(label(name).a11y_hidden())
                    .child(mono(tokens(*v), 12.).a11y_hidden())
            },
        ));
    let outside = match o.account_tokens {
        Some(account) => {
            let name = if cx.every { "Outside Collie" } else { "Not from Collie on this host" };
            row()
                .w_full()
                .flex_wrap()
                .gap(6.)
                .child(label(name))
                .child(mono(tokens(account.saturating_sub(total)), 12.))
                .child(quiet(format!("from the account total of {}", tokens(account))).wrap())
        }
        None => row()
            .w_full()
            .flex_wrap()
            .gap(6.)
            .child(label("Outside Collie"))
            .child(quiet("not reported by this provider").wrap()),
    };
    col()
        .w_full()
        .gap(8.)
        .child(
            row()
                .w_full()
                .items_center()
                .child(text("Collie session tokens").font(font(13.0, 600.0)).color(color(theme::TEXT)).grow(1.))
                .child(mono(tokens(total), 13.)),
        )
        .child(bar)
        .child(legend)
        .child(outside)
}

/// A row of a ranked list: name, bar, tokens and its cost or share.
fn ranked(name: El, fraction: f32, tone: theme::Role, count: u64, figure: String, narrow: bool) -> El {
    row()
        .w_full()
        .items_center()
        .gap(10.)
        .child(name.grow(1.).min_w(0.))
        .children((!narrow).then(|| el().w(120.).child(track(fraction, tone, 4.))))
        .child(mono(tokens(count), 12.).w(56.).align(Align::End))
        .children((!figure.is_empty()).then(||
            text(figure)
                .font(font(12.0, 500.0).mono())
                .color(color(theme::QUIET))
                .nowrap()
                .w(58.)
                .align(Align::End)
        ))
}

/// Dollars on a billed account, otherwise the share of the month's cost.
fn figure(usd: Option<f64>, cost: u64, tokens: u64, o: &Overview) -> String {
    if o.billed()
        && let Some(usd) = usd
    {
        return dollars(usd);
    }
    let total = o.total_cost();
    if total > 0.0 {
        share(cost as f64, total)
    } else {
        share(tokens as f64, o.total.total() as f64)
    }
}

fn cost_note(o: &Overview) -> &'static str {
    if o.billed() && o.total_usd().is_some() {
        "tokens · est. cost"
    } else {
        "tokens · share of cost"
    }
}

fn models(provider: Provider, o: &Overview, cx: &Context) -> El {
    let most = o.models.iter().map(|m| m.tokens.total()).max().unwrap_or(1).max(1);
    col()
        .w_full()
        .gap(7.)
        .child(heading("By model and effort", Some(cost_note(o))))
        .children(o.models.iter().take(6).map(|m| {
            let mut name = m.label.clone();
            if !m.effort.is_empty() {
                name = format!("{name} · {}", m.effort);
            }
            if m.fast {
                name.push_str(" · fast");
            }
            ranked(
                text(name).font(type_control()).color(color(theme::PROSE)).truncate(),
                m.tokens.total() as f32 / most as f32,
                ink(provider),
                m.tokens.total(),
                figure(m.usd, m.cost, m.tokens.total(), o),
                cx.narrow,
            )
        }))
}

fn tasks(o: &Overview) -> El {
    let totals_only = o.tasks.iter().any(|t| t.unpriced);
    col()
        .w_full()
        .gap(8.)
        .child(
            heading("Top Collie tasks", Some(if totals_only { "tokens" } else { cost_note(o) }))
                .help("The tasks you started in Collie, by name. A task that ran as several sessions counts once."),
        )
        .children(o.tasks.iter().map(|t| {
            let title = if t.title.is_empty() { "Untitled session".into() } else { t.title.clone() };
            let sessions = if t.sessions == 1 { "1 session".into() } else { format!("{} sessions", t.sessions) };
            let place = if t.repo.is_empty() { sessions } else { format!("{} · {sessions}", t.repo) };
            ranked(
                col()
                    .gap(1.)
                    .child(text(title).font(type_control()).color(color(theme::PROSE)).truncate())
                    .child(quiet(place).truncate()),
                0.,
                theme::BORDER,
                t.tokens,
                if totals_only { String::new() } else { figure(t.usd, t.cost, t.tokens, o) },
                true,
            )
        }))
}

/// The sections of one provider's card, in order, so two cards line up.
fn sections(provider: Provider, o: Option<&Overview>, cx: &Context) -> Vec<El> {
    let Some(o) = o.filter(|o| o.live.is_some() || o.history) else {
        let missing = format!(
            "{} usage isn’t available {}.{}",
            provider.name(),
            if cx.all { "on these hosts" } else { "on this host" },
            if provider == Provider::Claude { " Sign in to Claude Code to see its limits." } else { "" }
        );
        return vec![header(provider, &Overview::default(), cx), label(missing).wrap()];
    };
    let mut parts = vec![header(provider, o, cx), spend_section(provider, o, cx)];
    if !o.history {
        parts.push(
            label("Update Collie Server on this host to see usage history.")
                .wrap(),
        );
        return parts;
    }
    parts.push(coverage(provider, o, cx));
    if !o.account_days.is_empty() || o.total.total() > 0 {
        parts.push(day_chart(provider, o, cx));
    }
    if o.total.total() == 0 {
        if !o.tasks.is_empty() {
            parts.push(tasks(o));
            return parts;
        }
        if o.account_tokens.is_some() {
            parts.push(quiet("No per-session breakdown is available for this month.").wrap());
            return parts;
        }
        parts.push(
            label(if o.since.is_some() {
                "Tokens appear here once Collie’s sessions run."
            } else {
                "Collie starts counting this provider’s sessions on its next check."
            })
            .wrap(),
        );
        return parts;
    }
    parts.push(month_tokens(provider, o, cx));
    parts.push(models(provider, o, cx));
    if !o.tasks.is_empty() {
        parts.push(tasks(o));
    }
    parts
}

const CARD: f32 = 14.;
const TIGHT_CARD: f32 = 10.;

/// Both providers side by side, each section starting level with its
/// counterpart. A card shorter than the other leaves the space at its end.
fn cards(views: &[(Provider, Option<&Overview>)], cx: &Context, tight: bool) -> El {
    let pad = if tight { TIGHT_CARD } else { CARD };
    let columns: Vec<Vec<El>> = views.iter().map(|(p, o)| sections(*p, *o, cx)).collect();
    let rows = columns.iter().map(Vec::len).max().unwrap_or(0);
    let mut tracks = Vec::new();
    for index in 0..columns.len() {
        if index > 0 {
            tracks.push(GridTrack::fixed(12.));
        }
        tracks.push(GridTrack::new(0., 1.));
    }
    let mut grid = el().key("usage-cards").w_full().grid_columns(&tracks);
    // Each card's panel spans all rows under its sections.
    for index in 0..columns.len() {
        grid = grid.child(
            el().grid_place(index * 2, 1, 0, rows.max(1))
                .radius(8.)
                .fill(color(theme::PANEL)),
        );
    }
    for (index, parts) in columns.into_iter().enumerate() {
        let last = parts.len().saturating_sub(1);
        for (row_index, part) in parts.into_iter().enumerate() {
            let top = if row_index == 0 { pad } else { 12. };
            let bottom = if row_index == last { pad } else { 12. };
            grid = grid.child(
                col()
                    .key(format!("usage-section/{}/{row_index}", views[index].0.name()))
                    .grid_place(index * 2, 1, row_index, 1)
                    .px(pad)
                    .pt(top)
                    .pb(bottom)
                    .children((row_index > 1).then(|| divider().mb(12.)))
                    .child(part),
            );
        }
    }
    grid
}

fn spend_chart(views: &[(Provider, Option<&Overview>)], cx: &Context) -> Option<El> {
    let months: Vec<String> = (0..6).rev().filter_map(|back| shift_month(&cx.month, -back)).collect();
    let values: Vec<(String, Vec<Option<f64>>)> = months
        .iter()
        .map(|month| {
            let values = views
                .iter()
                .map(|(_, o)| o.and_then(|o| o.spend.get(month)).and_then(|s| s.usd))
                .collect();
            (month.clone(), values)
        })
        .collect();
    let max = values.iter().flat_map(|(_, v)| v.iter().flatten()).copied().fold(0.0, f64::max);
    if max <= 0.0 {
        return None;
    }
    let (top, lines) = scale(max);
    const HEIGHT: f32 = 96.;
    let groups = row()
        .w_full()
        .h(HEIGHT + 16.)
        .items_end()
        .a11y_hidden()
        .children(values.iter().map(|(_, bars)| {
            row()
                .w(0.)
                .grow(1.)
                .h_full()
                .items_end()
                .justify_center()
                .gap(4.)
                .children(bars.iter().zip(views).map(|(value, (provider, _))| {
                    let height = value.map_or(0., |v| (v / top) as f32 * HEIGHT);
                    col()
                        .w(if cx.narrow { 18. } else { 28. })
                        .items_center()
                        .gap(2.)
                        .children(value.map(|v| quiet(format!("${}", grouped(v, 0))).nowrap()))
                        .child(
                            el().w_full()
                                .h(if value.is_some_and(|v| v > 0.) { height.max(2.) } else { 0. })
                                .corners([2., 2., 0., 0.])
                                .fill(color(ink(*provider))),
                        )
                }))
        }));
    let grid = el()
        .w_full()
        .h(HEIGHT + 16.)
        .children(lines.iter().map(|line| {
            let y = 16. + HEIGHT - (*line / top) as f32 * HEIGHT;
            el().pin(Some(0.), Some(y), Some(0.), None)
                .h(1.)
                .border_sides([0., 1., 0., 0.], color(theme::BORDER))
                .border_dash(2., 3.)
        }))
        .child(groups.pin(Some(0.), Some(0.), Some(0.), Some(0.)));
    let axis = col().w(36.).h(HEIGHT + 16.).a11y_hidden().children(lines.iter().map(|line| {
        let y = 16. + HEIGHT - (*line / top) as f32 * HEIGHT;
        quiet(format!("${}", grouped(*line, 0))).pin(Some(0.), Some((y - 13.).max(0.)), None, None)
    }));
    let names = row().w_full().pl(36.).a11y_hidden().children(values.iter().map(|(month, _)| {
        let name = if cx.current && *month == cx.month {
            format!("{} (so far)", month_short(month))
        } else {
            month_short(month)
        };
        quiet(name).w(0.).grow(1.).align(Align::Center)
    }));
    let summary: Vec<String> = values
        .iter()
        .filter(|(_, v)| v.iter().any(Option::is_some))
        .map(|(month, v)| {
            let parts: Vec<String> = v
                .iter()
                .zip(views)
                .filter_map(|(value, (p, _))| Some(format!("{} {}", p.name(), dollars((*value)?))))
                .collect();
            format!("{}: {}", month_short(month), parts.join(", "))
        })
        .collect();
    let legend = row().gap(10.).children(views.iter().map(|(provider, _)| {
        row()
            .items_center()
            .gap(5.)
            .child(el().size(8., 8.).radius(2.).fill(color(ink(*provider))).a11y_hidden())
            .child(label(provider.name()))
    }));
    Some(
        col()
            .key("usage-spend")
            .w_full()
            .gap(8.)
            .padding(CARD)
            .radius(8.)
            .fill(color(theme::PANEL))
            .child(
                row()
                    .w_full()
                    .items_center()
                    .flex_wrap()
                    .gap(8.)
                    .child(heading("Spend by month", Some("billed spend from each account")).grow(1.).w(0.).min_w(160.))
                    .child(legend),
            )
            .child(
                row()
                    .w_full()
                    .role("img")
                    .label(format!("Spend by month. {}", summary.join(". ")))
                    .child(axis)
                    .child(grid.grow(1.).min_w(0.)),
            )
            .child(names),
    )
}

fn warning(problem: &Problem, provider: Provider, all: bool, servers: &State) -> El {
    let through = problem.through.and_then(date).unwrap_or_else(|| "now".into());
    let host = if all {
        format!(" on {}", servers::name(servers, &problem.host).unwrap_or(&problem.host))
    } else {
        String::new()
    };
    let reason = problem_text(&problem.reason).replace("It didn’t", &format!("{} didn’t", provider.name()));
    Feedback::Warning
        .row(&format!(
            "{} session data{host} through {through}. {reason} Spend and limits are current.",
            provider.name()
        ))
        .key(format!("usage-warning/{}", provider.name()))
        .padding(4.)
}

fn toolbar(dialog: &Dialog, cx: &Context, touch: bool, paced: bool, tight: bool) -> El {
    let month = cx.month.clone();
    let months: Vec<String> = dialog
        .snapshots()
        .filter_map(|(_, snap)| snap.history.as_ref())
        .flat_map(|h| h.months.iter().cloned())
        .collect();
    let earliest = months.iter().min().cloned();
    let previous = shift_month(&month, -1).filter(|p| earliest.as_ref().is_some_and(|e| p >= e));
    let next = shift_month(&month, 1).filter(|n| *n <= this_month());
    let step = |key: &'static str, name: &str, icon, target: Option<String>| {
        let target_month = target.clone();
        icon_button(key, name, icon, touch, move |s, tx| {
            if let Some(month) = target_month.clone() {
                select_month(s, month, tx);
            }
        })
        .disable_action_if(target.is_none())
    };
    let nav = row()
        .items_center()
        .gap(2.)
        .child(step("usage-month-previous", "Previous month", ActionIcon::PreviousPage, previous))
        .child(
            text(if tight {
                format!("{} {}", month_short(&month), &month[..4.min(month.len())])
            } else {
                month_title(&month)
            })
            .font(font(14.0, 650.0))
            .color(color(theme::TEXT))
            .nowrap()
            .min_w(if cx.narrow { 0. } else { 128. })
            .align(Align::Center),
        )
        .child(step("usage-month-next", "Next month", ActionIcon::NextPage, next));
    let legend = paced.then(|| {
        row()
            .key("usage-pace")
            .items_center()
            .min_w(0.)
            .gap(6.)
            .child(
                row().size(20., 5.).radius(2.5).fill(color(theme::BORDER))
                    .center().a11y_hidden()
                    .child(el().size(2., 11.).radius(1.).fill(color(theme::TEXT))),
            )
            .child(label("Time elapsed in each window").grow(1.).min_w(0.).wrap())
    });
    if cx.narrow {
        return col()
            .key("usage-toolbar")
            .w_full()
            .gap(6.)
            .child(nav)
            .children(legend.map(|l| l.w_full()));
    }
    row()
        .key("usage-toolbar")
        .w_full()
        .items_center()
        .gap(8.)
        .child(nav)
        .child(el().grow(1.))
        .children(legend)
}

fn provider_tabs(dialog: &Dialog, height: f32) -> El {
    let keys: Vec<String> = PROVIDERS.iter().map(|p| format!("usage-provider/{}", p.name())).collect();
    let browse = keys.clone();
    row()
        .key("usage-providers")
        .role("tablist")
        .label("Provider")
        .focus_group()
        .on_key(move |_: &mut State, event, tx| {
            crate::ui::browse_tabs(&browse, event, tx, Some("usage-providers"))
        })
        .w_full()
        .h(height)
        .gap(4.)
        .children(PROVIDERS.iter().zip(keys).map(|(provider, key)| {
            let provider = *provider;
            crate::ui::controls::pane_tab(&key, provider.name(), dialog.provider == provider, move |s: &mut State, _tx| {
                if let Some(dialog) = &mut s.usage {
                    dialog.provider = provider;
                }
            })
            .h(height)
        }))
}

pub(super) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
    let dialog = s.usage.as_ref()?;
    let pending = dialog.pending();
    let loaded = dialog.snapshots().next().is_some();
    let loading = pending && !loaded;
    let narrow = width < 270.0;
    // Wide enough for both providers side by side.
    let panel_width = if width >= 760. {
        (width - 48.).min(1120.)
    } else {
        crate::ui::controls::search_width(width)
    };
    let side_by_side = panel_width >= 700.;
    // Dialog padding: 14-16 points once there is room for it (DESIGN.md).
    let inset = if narrow { 6.0 } else { 16.0 };
    let now = unix_time();
    let action_height = if touch { 44.0 } else { 28.0 };
    let all = dialog.scope == Scope::All;
    let month = dialog.month.clone().unwrap_or_else(this_month);
    let cx = Context {
        now,
        current: dialog.month.is_none(),
        month: month.clone(),
        all,
        every: all || !servers::multiple(s),
        narrow: !side_by_side,
    };
    let tabs = servers::multiple(s).then(|| {
        let hosts = server_hosts(s);
        let mut entries: Vec<(Scope, String)> = vec![(Scope::All, "All hosts".into())];
        entries.extend(hosts.into_iter().map(|server| (Scope::Host(server.id), server.name)));
        let keys: Vec<_> = entries.iter().map(|(scope, _)| tab_key(scope)).collect();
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
            .children(entries.into_iter().map(|(scope, name)| {
                let active = scope == dialog.scope;
                let key = tab_key(&scope);
                let target = scope.clone();
                let host = match &scope {
                    Scope::Host(id) => Some(crate::connection_ui::device_label(
                        &name, servers::style(s, Some(id)),
                    )),
                    Scope::All => None,
                };
                let title = if host.is_some() { "" } else { &name };
                crate::ui::controls::pane_tab(&key, title, active, move |s, tx| {
                    select_scope(s, target.clone(), tx)
                })
                .children(host)
                .label(if scope == Scope::All {
                    format!("Usage on all hosts{}", if active { ", selected" } else { "" })
                } else {
                    format!("Usage on {name}{}", if active { ", selected" } else { "" })
                })
                .help(&name)
                .h(action_height)
                .max_w((width - 55.).clamp(60., 152.))
            }))
    });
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
    let errors: Vec<String> = dialog
        .hosts
        .iter()
        .filter_map(|host| {
            host.warning(all.then(|| servers::name(s, &host.id).unwrap_or(&host.id)))
        })
        .chain(dialog.message.clone())
        .collect();
    for (index, message) in errors.iter().enumerate() {
        let feedback = if loaded { Feedback::Warning } else { Feedback::Empty };
        let key = if index == 0 { "usage-message".into() } else { format!("usage-message/{index}") };
        content = content.child(feedback.row(message).key(key).padding(4.));
    }
    let snapshots: Vec<(String, &Snapshot)> = dialog
        .snapshots()
        .map(|(id, snap)| (id.to_owned(), snap))
        .collect();
    let overviews: Vec<(Provider, Overview)> = PROVIDERS
        .iter()
        .map(|p| (*p, gather(&snapshots, *p, &month)))
        .collect();
    let paced = cx.current
        && overviews
            .iter()
            .filter_map(|(_, o)| o.live.as_ref())
            .flat_map(|a| &a.windows)
            .any(|w| pace(w, now).is_some());
    if loaded {
        content = content.child(toolbar(dialog, &cx, touch, paced, narrow));
    }
    for (provider, o) in &overviews {
        if let Some(problem) = &o.problem {
            content = content.child(warning(problem, *provider, all, s));
        }
    }
    if loading {
        // Reserve room so the centered dialog barely moves when the first
        // reading arrives.
        content = content.child(
            col()
                .w_full()
                .h(if narrow { 64. } else { (height * 0.5).clamp(64., 280.) })
                .center()
                .child(Feedback::Loading.row("Checking account usage…").max_w(196.)),
        );
    } else if loaded {
        let history_loading = dialog
            .snapshots()
            .any(|(_, snap)| snap.history.as_ref().is_none_or(|h| h.month != month))
            && pending;
        if history_loading && !cx.current {
            content = content.child(
                col().w_full().h(120.).center().child(Feedback::Loading.row("Loading the month…").max_w(196.)),
            );
        } else {
            let views: Vec<(Provider, Option<&Overview>)> = if side_by_side {
                overviews.iter().map(|(p, o)| (*p, Some(o))).collect()
            } else {
                overviews
                    .iter()
                    .filter(|(p, _)| *p == dialog.provider)
                    .map(|(p, o)| (*p, Some(o)))
                    .collect()
            };
            if !side_by_side {
                content = content.child(provider_tabs(dialog, action_height));
            }
            content = content.child(cards(&views, &cx, narrow));
            content = content.children(spend_chart(&views, &cx));
            content = content.child(
                text(
                    "Codex totals cover the whole account when available. Session details come from \
                     tasks Collie started. Input counts uncached input. Cached input and cache writes \
                     are listed separately. Costs per model and task are estimates.",
                )
                .font(font(11.0, 500.0))
                .color(color(theme::QUIET))
                .wrap(),
            );
        }
    }
    let connected = |id: &str| {
        servers::is_enabled(s, id)
            && s.server_worker.as_ref().is_some_and(|worker| worker.has_server(id))
    };
    let can_refresh = match &dialog.scope {
        Scope::All => !scope_hosts(s, &Scope::All).is_empty(),
        Scope::Host(id) => connected(id),
    };
    if !can_refresh {
        let id = match &dialog.scope {
            Scope::Host(id) => id.clone(),
            Scope::All => server_hosts(s).first().map(|server| server.id.clone()).unwrap_or_default(),
        };
        let name = servers::name(s, &id).unwrap_or_default().to_owned();
        content = content.child(
            crate::ui::controls::settings_link(
                "usage-connection",
                if narrow { "Settings" } else { "Server settings" },
                &name,
                action_height,
                move |s, tx| {
                    if let Some(dialog) = s.usage.take() {
                        crate::connection_ui::from_usage(s, &id, dialog.return_focus, tx);
                    }
                },
            )
            .label(format!("Server settings, {name}"))
            .help(name)
            .press_on_return(),
        );
    }
    let panel = crate::ui::controls::dialog("usage-dialog", "Agent usage", theme::CHROME)
        .modal_tx(true, close)
        .on_key(|_: &mut State, event, tx| {
            crate::ui::controls::scroll_key("usage-content", event, tx)
        })
        .w(panel_width)
        .max_h((height - if narrow { 8. } else { 24. }).max(action_height))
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
        form_overlay("usage-overlay", bounds).child(
            panel
                .child(
                    // Above a keyboard, give the height back to the meters.
                    dialog_header(
                        if narrow { "Usage" } else { "Agent usage" },
                        narrow || height < 360.,
                        touch,
                    )
                    .children(refresh)
                    .child(close_button(CLOSE, touch, close)),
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
    use collie::server_api::usage::{AccountHistory, Day, History, MonthSpend, ProviderHistory};

    fn account(key: &str, captured_at: u64) -> Account {
        Account {
            provider: Provider::Codex,
            label: String::new(),
            captured_at: Some(captured_at),
            windows: vec![],
            account: key.into(),
        }
    }

    fn history(days: &[(&str, u64)], tokens: Option<u64>, spend: f64) -> History {
        History {
            month: "2031-01".into(),
            months: vec!["2031-01".into()],
            providers: vec![ProviderHistory {
                provider: Provider::Codex,
                since: Some(1),
                collected_at: Some(2),
                problem: None,
                accounts: vec![AccountHistory {
                    account: "acct".into(),
                    spend: vec![MonthSpend {
                        month: "2031-01".into(),
                        used: spend,
                        limit: 100.,
                        unit: "credits".into(),
                        usd: Some(spend),
                        captured_at: spend as u64,
                    }],
                    tokens,
                    days: BTreeMap::new(),
                    updated: None,
                }],
                days: days
                    .iter()
                    .map(|(day, n)| Day { day: (*day).into(), tokens: Kinds { input: *n, ..Kinds::default() } })
                    .collect(),
                models: vec![ModelUse {
                    model: "m".into(),
                    label: "m".into(),
                    effort: "high".into(),
                    fast: false,
                    tokens: Kinds { input: days.iter().map(|(_, n)| n).sum(), ..Kinds::default() },
                    cost: 10,
                    usd: Some(1.0),
                }],
                tasks: vec![TaskUse {
                    title: "Search ranking".into(),
                    repo: "web-app".into(),
                    sessions: 1,
                    unpriced: false,
                    tokens: 5,
                    cost: 10,
                    usd: Some(1.0),
                }],
            }],
        }
    }

    #[test]
    fn account_days_merge_by_freshness_without_counting_sessions_twice() {
        let snapshot = |account: &str, updated, count| {
            let mut h = history(&[], Some(count), 0.);
            let a = &mut h.providers[0].accounts[0];
            a.account = account.into();
            a.updated = Some(updated);
            a.days.insert("2031-01-01".into(), count);
            Snapshot { history: Some(h), ..Snapshot::default() }
        };
        let a = snapshot("shared", 2, 60);
        let b = snapshot("shared", 1, 70);
        let c = snapshot("other", 1, 50);
        let o = gather(&[("a".into(), &a), ("b".into(), &b), ("c".into(), &c)], Provider::Codex, "2031-01");
        assert_eq!(o.account_days["2031-01-01"], 110);
        assert_eq!(o.account_tokens, Some(110));
        assert_eq!(o.total.total(), 0);
    }

    #[test]
    fn all_hosts_add_sessions_and_count_each_account_once() {
        let studio = Snapshot {
            accounts: vec![account("acct", 10)],
            message: None,
            history: Some(history(&[("2031-01-02", 100), ("2031-01-03", 50)], Some(1000), 20.)),
        };
        let laptop = Snapshot {
            accounts: vec![account("acct", 30)],
            message: None,
            history: Some(history(&[("2031-01-03", 25)], Some(1000), 25.)),
        };
        let o = gather(&[("studio".into(), &studio), ("laptop".into(), &laptop)], Provider::Codex, "2031-01");
        assert_eq!(o.live.as_ref().and_then(|a| a.captured_at), Some(30));
        assert_eq!(o.hosts, 2);
        assert_eq!(o.days["2031-01-03"].input, 75);
        assert_eq!(o.total.total(), 175);
        // The account's own total and spend come once, from the latest reading.
        assert_eq!(o.account_tokens, Some(1000));
        assert_eq!(o.spend["2031-01"].usd, Some(25.));
        assert_eq!(o.models.len(), 1);
        assert_eq!(o.models[0].usd, Some(2.0));
        assert_eq!(o.tasks[0].sessions, 2);
        // Another month's history isn't mixed in.
        assert!(!gather(&[("studio".into(), &studio)], Provider::Codex, "2031-02").history);
    }

    #[test]
    fn provider_warnings_identify_the_host_in_all_hosts() {
        let mut host = Host {
            snapshot: Some(Snapshot { message: Some("Sign in".into()), ..Snapshot::default() }),
            ..Host::default()
        };
        assert_eq!(host.warning(Some("studio")).as_deref(), Some("studio: Sign in"));
        assert_eq!(host.warning(None).as_deref(), Some("Sign in"));
        host.error = Some("Offline".into());
        assert_eq!(host.warning(Some("studio")).as_deref(), Some("studio: Offline"));
    }

    #[test]
    fn switching_scope_forgets_readings_and_drops_late_replies() {
        let (sender, pending) = std::sync::mpsc::channel();
        let mut dialog = Dialog {
            hosts: vec![Host {
                id: String::new(),
                pending: Some(pending),
                snapshot: Some(Snapshot { accounts: vec![account("", 1)], ..Snapshot::default() }),
                ..Host::default()
            }],
            next_tick: Some(24),
            ..Dialog::default()
        };
        assert!(!dialog.switch_scope(Scope::Host(String::new())));
        assert_eq!(dialog.snapshots().count(), 1);
        assert!(dialog.switch_scope(Scope::All));
        assert_eq!(dialog.snapshots().count(), 0);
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

    #[test]
    fn charts_use_round_scales_and_compact_numbers() {
        assert_eq!(scale(6.5e6), (1e7, [5e6, 1e7]));
        assert_eq!(scale(12.5e6), (2e7, [1e7, 2e7]));
        assert_eq!(scale(296.0), (400.0, [200.0, 400.0]));
        assert_eq!(scale(450.0), (500.0, [250.0, 500.0]));
        assert_eq!(scale(0.0), (1.0, [0.5, 1.0]));
        assert_eq!(tokens(950), "950");
        assert_eq!(tokens(21_400_000), "21.4M");
        assert_eq!(tokens(900_000), "900K");
        assert_eq!(tokens(61_800), "61.8K");
        assert_eq!(tokens(118_200_000), "118M");
        assert_eq!(share(0.2, 100.), "<1%");
        assert_eq!(share(60., 100.), "60%");
    }

    #[test]
    fn months_step_across_years() {
        assert_eq!(shift_month("2031-01", -1).as_deref(), Some("2030-12"));
        assert_eq!(shift_month("2030-12", 1).as_deref(), Some("2031-01"));
        assert_eq!(month_title("2026-12"), "December 2026");
        assert_eq!(days_in("2028-02"), 29);
        assert_eq!(window_name("7d"), "Weekly");
        assert_eq!(window_name("7d Sonnet"), "Weekly Sonnet");
        assert_eq!(window_name("Model A · 20m"), "Model A · 20m");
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
