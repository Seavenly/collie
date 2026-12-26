//! Update discovery never runs on a render thread. A host action is bound
//! to the saved profile and version the user reviewed, even across edits.
mod catalog;
#[cfg(not(target_os = "android"))]
mod desktop;
mod host;
pub(crate) use host::SSH_COMMAND;

use crate::{
    State, servers,
    ui::{chrome_button, color, controls, divider, font, label, primary_button},
    worker::Connection,
};
use catalog::Release;
use rune::{El, Tx, col, row};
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
    preview: bool,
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
    Done(String),
}
type SendEvent = mpsc::Sender<Event>;

fn state(s: &mut State) -> &mut Updates {
    &mut s.connection_details.updates
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let u = state(s);
    let Some(rx) = &u.pending else { return false };
    let mut changed = false;
    loop {
        match rx.try_recv() {
            Ok(Event::Catalog(result)) => match result {
                Ok(releases) => {
                    u.note = if releases.is_empty() {
                        "No signed releases on this channel.".into()
                    } else {
                        String::new()
                    };
                    u.releases = releases;
                }
                Err(e) => u.note = format!("Couldn’t check GitHub Releases. {e}"),
            },
            Ok(Event::Rex(version)) => u.rex = version,
            Ok(Event::Host(id, config, result)) => {
                u.hosts.insert(id, (config, result));
            }
            Ok(Event::Done(text)) => u.note = text,
            Err(mpsc::TryRecvError::Empty) => {
                tx.wake_after(Duration::from_millis(150));
                return changed;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                u.pending = None;
                return true;
            }
        }
        changed = true;
    }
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
    let previews = state(s).preview;
    let (sender, rx) = mpsc::channel();
    *state(s) = Updates {
        preview: previews,
        pending: Some(rx),
        note: "Checking GitHub Releases…".into(),
        ..Default::default()
    };
    if s.demo {
        state(s).pending = None;
        state(s).note = "Demo · No downloads or changes".into();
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
        state(s).rex = Some("1.0.1".into());
        return;
    }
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

fn perform(s: &mut State, id: &str, rollback: bool, tx: &mut Tx) {
    let u = &s.connection_details.updates;
    let Some((cfg, Ok(status))) = u.hosts.get(id) else {
        return;
    };
    if s.demo
        || u.pending.is_some()
        || !servers::is_enabled(s, id)
        || servers::config(s, id).as_ref().ok() != Some(cfg)
        || status.busy
    {
        state(s).note = "Server changed. Check again.".into();
        return;
    }
    let request = if rollback {
        if status.recovery.is_none() {
            return;
        }
        json!({"action":"rollback","current":status.running,"recovery":status.recovery})
    } else {
        let Some(release) = u.server_release(status) else {
            return;
        };
        json!({"action":"install","tag":release.tag,"commit":release.commit,"asset":release.asset(&status.target),"current":status.running})
    };
    let (sender, rx) = mpsc::channel();
    spawn_host(s, id.to_string(), cfg.clone(), request, sender);
    let u = state(s);
    u.pending = Some(rx);
    u.confirm = None;
    u.hosts.remove(id);
    tx.wake_after(Duration::from_millis(100));
}

fn device(s: &mut State, release: &Release, tx: &mut Tx) {
    if s.demo || state(s).pending.is_some() || !release.newer(crate::CLIENT_VERSION) {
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
        state(s).pending = Some(rx);
        state(s).note = "Downloading and verifying Collie…".into();
        std::thread::spawn(move || {
            let result = desktop::install(&release)
                .unwrap_or_else(|e| format!("Desktop update failed. {e}"));
            let _ = sender.send(Event::Done(result));
        });
        tx.wake_after(Duration::from_millis(150));
    }
}

impl Updates {
    fn server_release(&self, status: &host::Status) -> Option<&Release> {
        let current = status.running.as_deref()?;
        self.releases.iter().find(|r| {
            r.tag.starts_with("server-") && r.newer(current) && r.asset(&status.target).is_some()
        })
    }
}

pub(crate) fn panel(s: &State, filter: Option<&str>, touch: bool) -> El {
    let u = &s.connection_details.updates;
    let height = if touch { 44. } else { 32. };
    let mut body = col().w_full().gap(8.);
    let mut buttons = row().w_full().gap(4.);
    for (preview, name) in [(false, "Stable"), (true, "Preview")] {
        let selected = preview == u.preview;
        let id = filter.map(str::to_owned);
        buttons = buttons.child(
            chrome_button(&format!("updates-{name}"), name, selected, move |s, tx| {
                if state(s).pending.is_none() {
                    state(s).preview = preview;
                    check(s, id.as_deref(), tx)
                }
            })
            .grow(1.)
            .h(height),
        );
    }
    let scope = filter.map(str::to_owned);
    let icon = if u.pending.is_some() {
        controls::ActionIcon::Refreshing
    } else {
        controls::ActionIcon::Refresh
    };
    body = body.child(buttons.items_center().child(controls::icon_button(
        "updates-refresh",
        "Check again",
        icon,
        touch,
        move |s, tx| {
            if state(s).pending.is_none() {
                check(s, scope.as_deref(), tx)
            }
        },
    )));
    let heading = |title: String| {
        rune::text(title)
            .font(font(14., 600.))
            .color(color(crate::theme::TEXT))
            .w_full()
            .wrap_anywhere()
    };
    if !u.note.is_empty() {
        body = body.child(label(&u.note).w_full().wrap_anywhere());
    }
    if filter.is_none() {
        body = body
            .child(divider())
            .child(heading("This device".to_owned()))
            .child(label(format!(
                "Collie {}",
                crate::connection_ui::display_version(s)
            )));
        if let Some(r) = u
            .releases
            .iter()
            .find(|r| !r.tag.starts_with("server-") && r.asset(target()).is_some())
        {
            let release = r.clone();
            if r.newer(crate::CLIENT_VERSION) && u.pending.is_none() {
                body = body
                    .child(label(format!(
                        "{:.1} MB",
                        r.asset(target()).unwrap().bytes as f64 / 1_000_000.
                    )))
                    .child(
                        primary_button(
                            "update-device",
                            &format!("Update to {}", r.version()),
                            move |s, tx| device(s, &release, tx),
                        )
                        .h(height),
                    );
            } else {
                let detail = if r.version() == crate::CLIENT_VERSION {
                    "Up to date".into()
                } else {
                    format!("Channel version · {}", r.version())
                };
                body = body.child(label(detail));
            }
        }
    }
    for host in servers::list(s)
        .into_iter()
        .filter(|h| filter.is_none_or(|id| id == h.id))
    {
        let id = host.id.clone();
        body = body.child(divider()).child(heading(host.name));
        if !host.enabled {
            body = body.child(label("Disconnected"));
            continue;
        }
        let running = s
            .worker
            .as_ref()
            .and_then(|w| w.server_status(&id))
            .and_then(|st| match st.connection {
                Connection::Online(v) => Some(v),
                _ => None,
            });
        let rex = match (running, u.rex.as_deref()) {
            (Some(v), Some(latest))
                if catalog::numeric(&v)
                    .zip(catalog::numeric(latest))
                    .is_some_and(|(a, b)| a < b) =>
            {
                format!("Rex {v} · {latest} available")
            }
            (Some(v), Some(latest)) => format!("Rex {v} · Stable {latest}"),
            (Some(v), None) => format!("Rex {v} · Latest unavailable"),
            _ if s.demo => "Rex 1.0.0 · 1.0.1 available".to_string(),
            _ => "Rex · Offline".to_string(),
        };
        body = body.child(label(rex).w_full().wrap_anywhere());
        if !host.hq {
            body = body.child(label("Terminal only"));
            continue;
        }
        let Some((_, result)) = u
            .hosts
            .get(&id)
            .filter(|(cfg, _)| servers::config(s, &id).as_ref().ok() == Some(cfg))
        else {
            body = body.child(label(if s.demo {
                "Collie Server 0.1.10"
            } else if u.pending.is_some() {
                "Checking Collie Server…"
            } else {
                "Check again for server status"
            }));
            continue;
        };
        let status = match result {
            Ok(st) => st,
            Err(e) => {
                body = body.child(label(e).w_full().wrap_anywhere());
                continue;
            }
        };
        body = body.child(label(format!(
            "Collie Server · {}",
            status.running.as_deref().unwrap_or("Unavailable")
        )));
        if !status.message.is_empty() {
            body = body.child(label(&status.message).w_full().wrap_anywhere());
        }
        if u.pending.is_some() || status.busy {
            continue;
        }
        if let Some((_, rollback)) = u.confirm.as_ref().filter(|(key, _)| key == &id) {
            let rollback = *rollback;
            let action = if rollback {
                "Restore previous server".to_owned()
            } else {
                format!("Install {}", u.server_release(status).unwrap().version())
            };
            body = body
                .child(
                    label("Collie Server will restart. Rex sessions stay open.")
                        .w_full()
                        .wrap_anywhere(),
                )
                .child(
                    primary_button("updates-confirm", &action, move |s, tx| {
                        perform(s, &id, rollback, tx)
                    })
                    .h(height),
                )
                .child(
                    chrome_button("updates-cancel", "Cancel", false, |s, _| {
                        state(s).confirm = None
                    })
                    .h(height),
                );
            continue;
        }
        if let Some(r) = u.server_release(status) {
            let key = id.clone();
            body = body.child(
                primary_button(
                    &format!("updates-install/{id}"),
                    &format!("Update server to {}", r.version()),
                    move |s, _| state(s).confirm = Some((key.clone(), false)),
                )
                .h(height),
            );
        }
        if status.recovery.is_some() {
            body = body.child(
                chrome_button(
                    &format!("updates-rollback/{id}"),
                    "Roll back server",
                    false,
                    move |s, _| state(s).confirm = Some((id.clone(), true)),
                )
                .h(height),
            );
        }
    }
    body
}
