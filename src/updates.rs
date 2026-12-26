//! Update discovery never runs on a render thread. A host action is bound
//! to the saved profile and version the user reviewed, even across edits.
mod catalog;
#[cfg(not(target_os = "android"))]
mod desktop;
mod host;
mod panel;
pub(crate) use host::SSH_COMMAND;
pub(crate) use panel::panel;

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
    desktop_staged: bool,
    releases: Vec<Release>,
    rex: Option<String>,
    hosts: BTreeMap<String, (servers::Config, Result<host::Status, String>)>,
    note: String,
    pending: Option<Receiver<Event>>,
    confirm: Option<(String, bool)>,
}
enum Event {
    Catalog(Result<Vec<Release>, String>),
    Rex(Option<String>),
    Host(String, servers::Config, Result<host::Status, String>),
    #[cfg(not(target_os = "android"))]
    Done(Result<String, String>),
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
        if s.command
            .client_versions()
            .first()
            .is_none_or(|(_, v)| v != crate::CLIENT_VERSION)
        {
            crate::command_ui::CommandView::record_client_version(s);
        }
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
                        "No signed releases on this channel.".into()
                    } else {
                        String::new()
                    };
                    s.updates.releases = releases;
                }
                Err(e) => s.updates.note = format!("Couldn’t check GitHub Releases. {e}"),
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
    changed |= poll_operation(s, start_next);
    if s.updates.pending.is_some() || s.updates.operation.is_some() {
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
                s.updates.hosts.insert(id, (cfg, result));
                if !busy {
                    let name = s.updates.active.take().unwrap().name;
                    s.updates.operation = None;
                    if verified {
                        if s.updates.queue.is_empty() {
                            s.updates.result = format!("Verified {name} · Update complete");
                        } else {
                            next(s);
                        }
                    } else {
                        s.updates.queue.clear();
                        s.updates.result =
                            format!("Stopped at {name}. Check server status before retrying.");
                    }
                }
            }
            #[cfg(not(target_os = "android"))]
            Ok(Event::Done(result)) => {
                s.updates.desktop_staged = result.is_ok();
                s.updates.result = result.unwrap_or_else(|e| format!("Desktop update failed. {e}"));
                s.updates.operation = None;
            }
            Ok(_) => unreachable!(),
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                s.updates.operation = None;
                s.updates.active = None;
                s.updates.queue.clear();
                s.updates.result = "Lost contact. Refresh to check the outcome.".into();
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

pub(crate) fn check(s: &mut State, filter: Option<&str>, tx: &mut Tx) {
    s.updates.dismiss();
    if s.updates.operation.is_some() {
        return;
    }
    let previews = s.command.update_preview();
    let (sender, rx) = mpsc::channel();
    let u = &mut s.updates;
    u.pending = Some(rx);
    u.releases.clear();
    if let Some(id) = filter {
        u.hosts.remove(id);
    } else {
        u.hosts.clear();
    }
    u.note = "Checking GitHub Releases…".into();
    if !u.desktop_staged {
        u.result.clear();
    }
    if s.demo {
        u.pending = None;
        u.note = "Demo · No downloads or changes".into();
        for server in servers::list(s) {
            if let Ok(config) = servers::config(s, &server.id) {
                state(s).hosts.insert(
                    server.id,
                    (
                        config,
                        Ok(host::Status {
                            target: TARGETS[0].into(),
                            running: Some("0.1.10".into()),
                            recovery: Some("demo".into()),
                            history: vec![host::Entry {
                                at: 1798243200,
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
        state(s).releases[0].notes = "• Improved server recovery and workspace checks.".into();
        state(s).rex = Some("1.0.1".into());
        return;
    }
    s.updates.next_check = Some(std::time::Instant::now() + INTERVAL);
    tx.wake_after(INTERVAL);
    for server in servers::list(s) {
        if server.hq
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
        .filter(|h| h.enabled && h.hq)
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
        s.updates.result = format!("{} changed. Check again.", item.name);
        s.updates.queue.clear();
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
    s.updates.result = format!(
        "Updating {} · {} remaining",
        item.name,
        s.updates.queue.len()
    );
    s.updates.operation = Some(rx);
    s.updates.active = Some(item);
}

fn begin(s: &mut State, plans: Vec<Plan>, tx: &mut Tx) {
    if s.demo || s.updates.operation.is_some() || plans.is_empty() {
        return;
    }
    s.updates.dismiss();
    s.updates.queue = plans.into();
    start_next(s);
    tx.wake_after(Duration::from_millis(100));
}

fn perform(s: &mut State, id: &str, rollback: bool, tx: &mut Tx) {
    if let Some(item) = plan(s, id, rollback) {
        begin(s, vec![item], tx)
    } else {
        s.updates.result = "Server changed. Check again.".into();
    }
}

fn device(s: &mut State, release: &Release, tx: &mut Tx) {
    if s.demo || state(s).operation.is_some() || !release.newer(crate::CLIENT_VERSION) {
        return;
    }
    #[cfg(target_os = "android")]
    {
        let asset = release.asset("android").unwrap();
        let data = json!({"version":release.version(),"versionCode":release.code,"sha256":asset.sha256,"bytes":asset.bytes,"tag":release.tag});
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

impl Updates {
    pub(crate) fn dismiss(&mut self) {
        self.confirm = None;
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
