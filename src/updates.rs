//! Update discovery never runs on a render thread. A host action is bound
//! to the saved profile and version the user reviewed, even across edits.
mod catalog;
#[cfg(not(target_os = "android"))]
mod desktop;
mod host;
mod panel;
pub(crate) use host::SSH_COMMAND;
pub(crate) use panel::{cancel_review, panel};

use crate::{State, servers};
use catalog::Release;
use rune::Tx;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::mpsc::{self, Receiver},
    time::Duration,
};

const TARGETS: [&str; 3] = [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "aarch64-apple-darwin",
];
fn target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => TARGETS[0],
        ("linux", "aarch64") => TARGETS[1],
        ("macos", "aarch64") => TARGETS[2],
        _ => "unsupported",
    }
}

#[derive(Default)]
pub(crate) struct Updates {
    next_check: Option<std::time::Instant>,
    operation: Option<Receiver<Event>>,
    queue: std::collections::VecDeque<Plan>,
    active: Option<Plan>,
    review: Vec<Plan>,
    expanded: Option<String>,
    result: String,
    outcomes: Vec<(String, String)>,
    checked: Option<time::OffsetDateTime>,
    retries: BTreeMap<String, Receiver<Event>>,
    desktop_staged: bool,
    /// A verified macOS update that waits for drafts to save before Collie restarts into it.
    #[cfg(target_os = "macos")]
    restart: Option<desktop::Staged>,
    /// Set once the update is verified, so the next poll restarts into it without a click.
    #[cfg(target_os = "macos")]
    restart_due: bool,
    releases: Vec<Release>,
    rex: Option<String>,
    hosts: BTreeMap<String, (servers::Config, Result<host::Status, String>)>,
    note: String,
    catalog_error: Option<String>,
    pending: Option<Receiver<Event>>,
}
enum Event {
    Catalog(Result<Vec<Release>, String>),
    Rex(Option<String>),
    Host(String, servers::Config, Result<host::Status, String>),
    #[cfg(not(target_os = "android"))]
    Done(Result<desktop::Installed, String>),
}
type SendEvent = mpsc::Sender<Event>;

fn state(s: &mut State) -> &mut Updates {
    &mut s.updates
}

#[derive(Clone)]
struct Plan {
    id: String,
    name: String,
    config: servers::Config,
    request: Value,
    expected: Option<String>,
}

impl Plan {
    fn verified(&self, st: &host::Status) -> bool {
        st.verified
            && self.request["operation"]
                .as_str()
                .is_some_and(|id| st.operation.as_deref() == Some(id))
            && !st.busy
            && st.running.is_some()
            && self
                .expected
                .as_ref()
                .is_none_or(|v| Some(v) == st.running.as_ref())
    }
}

const INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

pub(crate) fn setup(s: &mut State) {
    if !s.demo {
        s.updates.next_check = Some(std::time::Instant::now() + Duration::from_secs(15));
    }
}

fn automatic(s: &mut State, tx: &mut Tx) {
    let Some(next) = s.updates.next_check else {
        return;
    };
    let remaining = next.saturating_duration_since(std::time::Instant::now());
    if !remaining.is_zero() {
        tx.wake_after(remaining);
        return;
    }
    #[cfg(target_os = "android")]
    if !crate::android_host::interest().visible {
        return;
    }
    if crate::polling::current().saver
        || s.connection_details.open
        || s.updates.operation.is_some()
        || s.updates.pending.is_some()
        || !s.updates.retries.is_empty()
    {
        tx.wake_after(Duration::from_secs(60));
        return;
    }
    check(s, None, tx);
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    automatic(s, tx);
    let mut changed = false;
    while let Some(rx) = &s.updates.pending {
        match rx.try_recv() {
            Ok(Event::Catalog(result)) => match result {
                Ok(releases) => {
                    s.updates.note = if releases.is_empty() {
                        "No signed releases".into()
                    } else {
                        String::new()
                    };
                    s.updates.releases = releases;
                    s.updates.checked = Some(time::OffsetDateTime::now_utc());
                }
                Err(e) => {
                    s.updates.note = "Release check failed".into();
                    s.updates.catalog_error = Some(e);
                }
            },
            Ok(Event::Rex(version)) => s.updates.rex = version,
            Ok(Event::Host(id, config, result)) => {
                s.updates.hosts.insert(id, (config, result));
            }
            #[cfg(not(target_os = "android"))]
            Ok(Event::Done(_)) => unreachable!(),
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => s.updates.pending = None,
        }
        changed = true;
    }
    let u = &mut s.updates;
    u.retries.retain(|id, rx| match rx.try_recv() {
        Ok(Event::Host(_, cfg, result)) => {
            let busy = result.as_ref().is_ok_and(|st| st.busy);
            u.hosts.insert(id.clone(), (cfg, result));
            changed = true;
            busy
        }
        Err(mpsc::TryRecvError::Empty) => true,
        Err(mpsc::TryRecvError::Disconnected) => {
            changed = true;
            false
        }
        _ => unreachable!(),
    });
    changed |= poll_operation(s, start_next);
    #[cfg(target_os = "macos")]
    if std::mem::take(&mut s.updates.restart_due) {
        restart(s, tx);
    }
    if s.updates.pending.is_some() || !s.updates.retries.is_empty() || s.updates.operation.is_some()
    {
        tx.wake_after(Duration::from_millis(150));
    }
    changed
}

fn poll_operation(s: &mut State, next: fn(&mut State)) -> bool {
    let mut changed = false;
    while let Some(rx) = &s.updates.operation {
        match rx.try_recv() {
            Ok(Event::Host(id, cfg, result)) => {
                let busy = result.as_ref().is_ok_and(|st| st.busy);
                let verified = result
                    .as_ref()
                    .is_ok_and(|st| s.updates.active.as_ref().is_some_and(|p| p.verified(st)));
                let version = result.as_ref().ok().and_then(|st| st.running.clone());
                s.updates.hosts.insert(id, (cfg, result));
                if !busy {
                    let item = s.updates.active.take().unwrap();
                    s.updates.operation = None;
                    if verified {
                        let verb = if item.expected.is_none() {
                            "Restored"
                        } else {
                            "Updated"
                        };
                        s.updates
                            .outcomes
                            .push((item.name, format!("{verb} to {}", version.unwrap())));
                        if !s.updates.queue.is_empty() {
                            next(s);
                        }
                    } else {
                        s.updates.stop(item.name, "Couldn’t verify · Check again");
                    }
                }
            }
            #[cfg(not(target_os = "android"))]
            Ok(Event::Done(result)) => {
                s.updates.desktop_staged = result.is_ok();
                s.updates.operation = None;
                match result {
                    #[allow(unused_mut)]
                    Ok(mut installed) => {
                        #[cfg(target_os = "macos")]
                        {
                            s.updates.restart = installed.staged();
                            s.updates.restart_due = s.updates.restart.is_some();
                        }
                        s.updates.result = installed.note;
                    }
                    Err(e) => s.updates.result = format!("Desktop update failed. {e}"),
                }
            }
            Ok(_) => unreachable!(),
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                s.updates.operation = None;
                if let Some(item) = s.updates.active.take() {
                    s.updates.stop(item.name, "Lost contact · Check again");
                } else {
                    s.updates.result = "Lost contact. Refresh to check the outcome.".into();
                }
            }
        }
        changed = true;
    }
    changed
}

fn spawn_host(s: &State, id: String, cfg: servers::Config, request: Value, tx: SendEvent) {
    let host = host::Host::from_config(s, &cfg);
    std::thread::spawn(move || {
        let mut request = request;
        for _ in 0..180 {
            let result = match &host {
                Ok(host) => host.send(&request).map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let busy = result.as_ref().is_ok_and(|r| r.busy);
            if tx
                .send(Event::Host(id.clone(), cfg.clone(), result))
                .is_err()
                || !busy
            {
                break;
            }
            std::thread::sleep(Duration::from_secs(2));
            request = json!({"action":"check"});
        }
    });
}

// A retry must not discard sibling results or interrupt discovery on slower hosts.
fn retry(s: &mut State, id: &str, tx: &mut Tx) {
    if s.updates.operation.is_some()
        || s.updates.retries.contains_key(id)
        || !servers::is_enabled(s, id)
    {
        return;
    }
    let Ok(cfg) = servers::config(s, id) else {
        return;
    };
    s.updates.expanded = None;
    if s.demo {
        s.updates.hosts.insert(
            id.into(),
            (
                cfg,
                Ok(host::Status {
                    target: TARGETS[0].into(),
                    running: Some("0.1.11".into()),
                    ..Default::default()
                }),
            ),
        );
        return;
    }
    let (sender, rx) = mpsc::channel();
    s.updates.hosts.remove(id);
    s.updates.retries.insert(id.into(), rx);
    spawn_host(s, id.into(), cfg, json!({"action":"check"}), sender);
    tx.wake_after(Duration::from_millis(100));
}

pub(crate) fn check(s: &mut State, filter: Option<&str>, tx: &mut Tx) {
    s.updates.dismiss();
    if s.updates.operation.is_some() {
        return;
    }
    let previews = s.command.update_preview();
    let (sender, rx) = mpsc::channel();
    let u = &mut s.updates;
    u.pending = Some(rx);
    u.retries.clear();
    u.checked = None;
    u.rex = None;
    u.releases.clear();
    if let Some(id) = filter {
        u.hosts.remove(id);
    } else {
        u.hosts.clear();
    }
    u.catalog_error = None;
    u.note = "Checking releases…".into();
    if !u.desktop_staged {
        u.result.clear();
    }
    if s.demo {
        u.pending = None;
        u.note = "Demo · No downloads or changes".into();
        for server in servers::list(s).into_iter().filter(|h| h.enabled && h.workspace_enabled) {
            if let Ok(config) = servers::config(s, &server.id) {
                state(s).hosts.insert(
                    server.id,
                    (
                        config,
                        Ok(host::Status {
                            target: TARGETS[0].into(),
                            running: Some("0.1.10".into()),
                            recovery: Some("demo".into()),
                            verified: true,
                            history: vec![host::Entry {
                                previous: Some("0.1.9".into()),
                                version: "0.1.10".into(),
                                rollback: false,
                            }],
                            ..Default::default()
                        }),
                    ),
                );
            }
        }
        state(s).releases.push(serde_json::from_value(json!({
            "schema":1, "tag":"server-v0.1.11","commit":"a".repeat(40),
            "assets":[{"name":"collie-server-aaaaaaaaaaaa-x86_64-unknown-linux-gnu.tar.gz","sha256":"b".repeat(64),"bytes":13000000}]
        })).expect("demo release"));
        state(s).releases.push(serde_json::from_value(json!({
            "schema":1, "tag":"desktop-v0.508.4","commit":"a".repeat(40),
            "assets":[{"name":format!("collie-desktop-aaaaaaaaaaaa-{}.tar.gz",target()),"sha256":"b".repeat(64),"bytes":13000000}]
        })).expect("demo client release"));
        state(s).rex = Some("1.0.1".into());
        return;
    }
    s.updates.next_check = Some(std::time::Instant::now() + INTERVAL);
    tx.wake_after(INTERVAL);
    for server in servers::list(s) {
        if server.workspace_enabled
            && server.enabled
            && filter.is_none_or(|id| id == server.id)
            && let Ok(cfg) = servers::config(s, &server.id)
        {
            spawn_host(s, server.id, cfg, json!({"action":"check"}), sender.clone());
        }
    }
    let rex = sender.clone();
    std::thread::spawn(move || {
        let _ = rex.send(Event::Rex(catalog::rex(&catalog::http()).ok()));
    });
    std::thread::spawn(move || {
        let _ = sender.send(Event::Catalog(
            catalog::catalog(&catalog::http(), previews).map_err(|e| e.to_string()),
        ));
    });
    tx.wake_after(Duration::from_millis(100));
}

fn plan(s: &State, id: &str, rollback: bool) -> Option<Plan> {
    let u = &s.updates;
    let (cfg, result) = u.hosts.get(id)?;
    let status = result.as_ref().ok()?;
    if !servers::is_enabled(s, id)
        || servers::config(s, id).as_ref().ok() != Some(cfg)
        || status.busy
    {
        return None;
    }
    let (request, expected) = if rollback {
        (
            json!({"action":"rollback","current":status.running,"recovery":status.recovery.as_ref()?}),
            None,
        )
    } else {
        let r = u.server_release(status)?;
        (
            json!({"action":"install","tag":r.tag,"commit":r.commit,"asset":r.asset(&status.target)?,"current":status.running}),
            Some(r.version().to_owned()),
        )
    };
    Some(Plan {
        id: id.into(),
        name: servers::name(s, id).unwrap_or("Server").to_owned(),
        config: cfg.clone(),
        request,
        expected,
    })
}

fn eligible(s: &State) -> Vec<Plan> {
    servers::list(s)
        .into_iter()
        .filter(|h| h.enabled && h.workspace_enabled)
        .filter_map(|h| plan(s, &h.id, false))
        .collect()
}

fn start_next(s: &mut State) {
    let Some(mut item) = s.updates.queue.pop_front() else {
        return;
    };
    // Recheck profile identity, channel target and current version immediately
    // before each restart, even if the dialog has since been closed.
    if plan(s, &item.id, item.expected.is_none())
        .is_none_or(|p| p.config != item.config || p.request != item.request)
    {
        s.updates.stop(item.name, "Selection changed · Check again");
        return;
    }
    item.request["operation"] = json!(uuid::Uuid::new_v4().to_string());
    let (sender, rx) = mpsc::channel();
    spawn_host(
        s,
        item.id.clone(),
        item.config.clone(),
        item.request.clone(),
        sender,
    );
    s.updates.hosts.remove(&item.id);
    s.updates.operation = Some(rx);
    s.updates.active = Some(item);
}

fn begin(s: &mut State, plans: Vec<Plan>, tx: &mut Tx) {
    if s.demo || s.updates.operation.is_some() || plans.is_empty() {
        return;
    }
    s.updates.dismiss();
    s.updates.outcomes.clear();
    s.updates.queue = plans.into();
    tx.scroll_to_instant("updates-scroll", 0., 0.);
    start_next(s);
    tx.wake_after(Duration::from_millis(100));
}

fn device(s: &mut State, release: &Release, tx: &mut Tx) {
    if s.demo || state(s).operation.is_some() || !release.newer(crate::CLIENT_VERSION) {
        return;
    }
    #[cfg(target_os = "android")]
    {
        let asset = release.asset("android").unwrap();
        let data = json!({
            "version": release.version(), "versionCode": release.code, "tag": release.tag,
            "sha256": asset.sha256, "bytes": asset.bytes,
            "gzipBytes": release.compressed_apk().map(|a| a.bytes),
        });
        if !matches!(
            crate::android_host::dispatch("checkCollieUpdates", &data.to_string()),
            Ok(true)
        ) {
            state(s).note = "Android is not ready. Try again.".into();
        }
        let _ = tx;
    }
    #[cfg(not(target_os = "android"))]
    {
        let release = release.clone();
        let (sender, rx) = mpsc::channel();
        state(s).operation = Some(rx);
        state(s).result = "Downloading and verifying Collie…".into();
        std::thread::spawn(move || {
            let result = desktop::install(&release).map_err(|e| e.to_string());
            let _ = sender.send(Event::Done(result));
        });
        tx.wake_after(Duration::from_millis(150));
    }
}

/// Puts a verified update in place and starts Collie again from it, as Quit and reopen would.
/// Drafts still saving keep Collie open; Restart in Updates tries again once they save.
#[cfg(target_os = "macos")]
pub(super) fn restart(s: &mut State, tx: &mut Tx) {
    if crate::command_ui::CommandView::wait_for_drafts_before_close(s, tx) {
        state(s).result = "Update ready. Restart once drafts save.".into();
        return;
    }
    let Some(staged) = state(s).restart.take() else {
        return;
    };
    match staged.switch() {
        Ok(previous) => {
            state(s).result = format!("Restarting… Previous version saved at {}", previous.display());
            tx.relaunch();
        }
        Err(e) => {
            state(s).desktop_staged = false;
            state(s).result = format!("Desktop update failed. {e:#}");
        }
    }
}

/// Whether a verified update waits for Restart.
#[cfg(target_os = "macos")]
pub(super) fn restart_ready(s: &State) -> bool {
    s.updates.restart.is_some()
}

impl Updates {
    fn stop(&mut self, name: String, reason: &str) {
        self.outcomes.push((name, reason.into()));
        self.outcomes
            .extend(self.queue.drain(..).map(|p| (p.name, "Skipped".into())));
    }

    pub(crate) fn reviewing(&self) -> bool {
        !self.review.is_empty()
    }

    pub(crate) fn dismiss(&mut self) {
        self.review.clear();
        self.expanded = None;
    }
    pub(crate) fn available(&self, s: &State) -> bool {
        self.releases.iter().any(|r| {
            !r.tag.starts_with("server-")
                && r.newer(crate::CLIENT_VERSION)
                && r.asset(target()).is_some()
                && !self.desktop_staged
        }) || self.hosts.iter().any(|(id, (cfg, status))| {
            status
                .as_ref()
                .is_ok_and(|st| !st.busy && self.server_release(st).is_some())
                && servers::is_enabled(s, id)
                && servers::config(s, id).as_ref().ok() == Some(cfg)
        })
    }

    fn server_release(&self, status: &host::Status) -> Option<&Release> {
        let current = status.running.as_deref()?;
        self.releases.iter().find(|r| {
            r.tag.starts_with("server-") && r.newer(current) && r.asset(&status.target).is_some()
        })
    }
}

#[cfg(feature = "desktop")]
pub(crate) mod proof;

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;

    #[test]
    fn only_the_confirmed_healthy_operation_can_advance_the_queue() {
        let p = Plan {
            id: "one".into(),
            name: "VM".into(),
            config: Default::default(),
            request: json!({"operation":"abc"}),
            expected: Some("1.2.3".into()),
        };
        let mut st = host::Status {
            running: Some("1.2.3".into()),
            verified: true,
            operation: Some("abc".into()),
            ..Default::default()
        };
        assert!(p.verified(&st));
        st.busy = true;
        assert!(!p.verified(&st));
        st.busy = false;
        st.operation = Some("other".into());
        assert!(!p.verified(&st));
        st.operation = Some("abc".into());
        st.verified = false;
        assert!(!p.verified(&st));
        st.verified = true;
        st.running = Some("1.2.2".into());
        assert!(!p.verified(&st));
    }

    #[test]
    fn batch_waits_for_health_and_stops_on_failure_or_disconnect() {
        for outcome in ["success", "wrong-version", "lost", "failed"] {
            let mut s = crate::init();
            let cfg = servers::Config::default();
            let mut first = Plan {
                id: "one".into(),
                name: "one".into(),
                config: cfg.clone(),
                request: json!({"operation":"abc"}),
                expected: Some("2.0.0".into()),
            };
            s.updates.active = Some(first.clone());
            first.id = "two".into();
            first.name = "two".into();
            s.updates.queue.push_back(first);
            let (sender, rx) = mpsc::channel();
            s.updates.operation = Some(rx);
            let report = |status| Event::Host("one".into(), cfg.clone(), Ok(status));
            sender
                .send(report(host::Status {
                    busy: true,
                    ..Default::default()
                }))
                .unwrap();
            poll_operation(&mut s, |_| panic!("advanced while busy"));
            assert_eq!(s.updates.queue.len(), 1);
            s.updates.dismiss();
            if outcome != "lost" {
                sender
                    .send(report(host::Status {
                        running: Some(
                            if outcome == "wrong-version" {
                                "1.0.0"
                            } else {
                                "2.0.0"
                            }
                            .into(),
                        ),
                        verified: outcome != "failed",
                        operation: Some("abc".into()),
                        ..Default::default()
                    }))
                    .unwrap();
            }
            drop(sender);
            poll_operation(&mut s, |s| s.updates.active = s.updates.queue.pop_front());
            assert!(s.updates.queue.is_empty());
            assert_eq!(s.updates.outcomes[0].0, "one");
            if outcome == "success" {
                assert_eq!(s.updates.outcomes[0].1, "Updated to 2.0.0");
            } else {
                assert_eq!(s.updates.outcomes[1], ("two".into(), "Skipped".into()));
            }
            assert_eq!(
                s.updates.active.as_ref().map(|p| p.id.as_str()),
                (outcome == "success").then_some("two")
            );
        }
    }

    #[test]
    fn pending_or_failed_peer_does_not_gate_a_ready_server() {
        let mut s = crate::init();
        s.demo = true;
        servers::demo(&mut s);
        let (_waiting, rx) = mpsc::channel();
        s.updates.pending = Some(rx);
        let release: Release=serde_json::from_value(json!({"schema":1,"tag":"server-v2.0.0","commit":"a".repeat(40),
           "assets":[{"name":"collie-server-aaaaaaaaaaaa-x86_64-unknown-linux-gnu.tar.gz","bytes":1,"sha256":"b".repeat(64)}]})).unwrap();
        s.updates.releases.push(release);
        let st = host::Status {
            running: Some("1.0.0".into()),
            target: TARGETS[0].into(),
            ..Default::default()
        };
        let cfg = servers::config(&s, "").unwrap();
        s.updates.hosts.insert("".into(), (cfg, Ok(st.clone())));
        assert_eq!(eligible(&s).len(), 1);
        assert!(s.updates.available(&s));
        let mac = servers::config(&s, "mac").unwrap();
        s.updates
            .hosts
            .insert("mac".into(), (mac.clone(), Err("offline".into())));
        assert_eq!(eligible(&s).len(), 1);
        s.updates.hosts.insert("mac".into(), (mac, Ok(st)));
        let plans = eligible(&s);
        assert_eq!(plans.len(), 2);
        s.updates.hosts.get_mut("mac").unwrap().0.host = "changed".into();
        assert!(plan(&s, "mac", false).is_none());
        assert_eq!(eligible(&s).len(), 1);
    }
}
