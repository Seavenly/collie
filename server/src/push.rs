//! Optional host-side Android alerts. Neither the registry nor the network
//! client is opened unless the direct account or personal relay is configured.
mod devices;
mod envelope;
mod events;
mod fcm;
mod relay;
#[cfg(test)]
mod tests;

use crate::{Service, commands, host, snapshot};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{sync::Mutex, task::spawn_blocking};
use zeroize::Zeroizing;

const LEASE: i64 = 30 * 86400;
const TTL: i64 = 600;

struct Device {
    binding: String,
    token: String,
    secret: Zeroizing<[u8; 32]>,
    registered: i64,
    health: bool,
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Accepted,
    Unregistered,
}

#[async_trait::async_trait]
trait Sender: Send + Sync {
    async fn send(&self, message: Value) -> Result<Outcome>;
}

enum Mode {
    Direct,
    Home(Box<relay::Home>),
    Secondary,
}

pub struct Push {
    registry: PathBuf,
    project: String,
    mode: Mode,
    sender: Box<dyn Sender>,
    // Serialize changes to the same registry without holding SQLite locks
    // during Firebase validation.
    registrations: Mutex<()>,
    health: std::sync::Mutex<Vec<(collie_protocol::health::Kind, i64)>>,
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

impl Push {
    fn open(
        root: &Path,
        project: String,
        sender: impl Sender + 'static,
    ) -> Result<(Self, events::Watch)> {
        Self::open_mode(root, project, sender, Mode::Direct)
    }

    fn open_mode(
        root: &Path,
        project: String,
        sender: impl Sender + 'static,
        mode: Mode,
    ) -> Result<(Self, events::Watch)> {
        let registry = root.join(if matches!(mode, Mode::Secondary) {
            "relay.sqlite3"
        } else {
            "push.sqlite3"
        });
        devices::init(&registry)?;
        let watcher = events::Watch::new(root, registry.clone(), now())?;
        Ok((
            Self {
                registry,
                mode,
                project,
                sender: Box::new(sender),
                registrations: Mutex::new(()),
                health: Default::default(),
            },
            watcher,
        ))
    }

    pub(crate) fn health_events(&self, changes: &[collie_protocol::health::Kind], at: i64) {
        if let Ok(mut queue) = self.health.lock() {
            let room = 32usize.saturating_sub(queue.len());
            queue.extend(changes.iter().take(room).map(|kind| (kind.clone(), at)));
        }
    }

    async fn deliver(&self, payload: Value) -> Result<Outcome> {
        tokio::time::timeout(Duration::from_secs(16), self.sender.send(payload)).await?
    }

    async fn register(&self, data: Value) -> Result<()> {
        let binding = data["binding"]
            .as_str()
            .filter(|b| commands::valid(b))
            .context("Invalid binding")?
            .to_owned();
        let path = self.registry.clone();
        let _guard = self.registrations.lock().await;
        if data["remove"] == true {
            if let Mode::Home(home) = &self.mode {
                let db = path.clone();
                let id = binding.clone();
                if spawn_blocking(move || devices::destination(&db, &id, now()))
                    .await??
                    .is_some()
                {
                    home.remove(&binding).await?;
                }
            }
            return spawn_blocking(move || devices::remove(&path, &binding, None)).await?;
        }
        let device = Device::parse(&data, &binding, &self.project, now())?;
        if let Mode::Home(home) = &self.mode {
            home.register(&device).await?;
            return spawn_blocking(move || devices::save(&path, &device)).await?;
        }
        if matches!(self.mode, Mode::Secondary) {
            ensure!(
                data["op"] == "activate",
                "Explicit relay registration required"
            );
            return spawn_blocking(move || devices::save(&path, &device)).await?;
        }
        let mut test = envelope::message(&device, &"0".repeat(32), json!({"title":""}), now())?;
        test["validate_only"] = true.into();
        ensure!(
            self.deliver(test).await? == Outcome::Accepted,
            "FCM validation failed"
        );
        spawn_blocking(move || devices::save(&path, &device)).await?
    }

    async fn flush(&self, watch: &mut events::Watch, batch: Vec<events::Delivery>) {
        for delivery in batch {
            let events::Delivery {
                pair,
                fields,
                at,
                attempt,
            } = delivery;
            // A registration may have been removed or rotated while another
            // delivery was in flight. Resolve the destination at send time.
            let _guard = self.registrations.lock().await;
            let path = self.registry.clone();
            let binding = pair.0.clone();
            let device = spawn_blocking(move || devices::destination(&path, &binding, now())).await;
            let device = match device {
                Ok(Ok(Some(device))) if device.registered <= at => device,
                Ok(Ok(_)) => {
                    watch.finish(&pair);
                    continue;
                }
                _ => {
                    watch.retry(&pair, now());
                    continue;
                }
            };
            if now().saturating_sub(at) >= TTL || (pair.1.starts_with("health-") && !device.health)
            {
                watch.finish(&pair);
                continue;
            }
            let result = match envelope::message(&device, &pair.1, fields, at) {
                Ok(message) if !matches!(self.mode, Mode::Direct) => {
                    let event =
                        relay::event(&pair.0, &pair.1, at, &message["message"]["data"]["sealed"]);
                    match (&self.mode, self.deliver(event.clone()).await) {
                        // Existing phones may predate the switch from direct delivery.
                        // A relay refusal must never erase Home's phone registration.
                        (Mode::Home(home), Ok(Outcome::Unregistered)) => {
                            match home.register(&device).await {
                                Ok(()) => self.deliver(event).await,
                                Err(e) => Err(e),
                            }
                        }
                        (_, result) => result,
                    }
                }
                Ok(message) => self.deliver(message).await,
                Err(error) => Err(error),
            };
            match result {
                Ok(Outcome::Accepted) => {
                    let kind = if pair.1.starts_with("done-") {
                        "completion"
                    } else {
                        "activity"
                    };
                    eprintln!(
                        "{} accepted {kind} on attempt {attempt}",
                        if matches!(self.mode, Mode::Direct) {
                            "FCM"
                        } else {
                            "Relay"
                        }
                    );
                    watch.finish(&pair);
                }
                Ok(Outcome::Unregistered) if matches!(self.mode, Mode::Home(_)) => {
                    eprintln!("Home relay refused delivery, will retry");
                    watch.retry(&pair, now());
                }
                Ok(Outcome::Unregistered) => {
                    let path = self.registry.clone();
                    if matches!(
                        spawn_blocking(move || devices::remove(
                            &path,
                            &device.binding,
                            Some(&device.token)
                        ))
                        .await,
                        Ok(Ok(()))
                    ) {
                        eprintln!("Push retired an unregistered device");
                        watch.finish(&pair);
                    } else {
                        watch.retry(&pair, now());
                    }
                }
                Err(_) => {
                    eprintln!("Push delivery failed, will retry");
                    watch.retry(&pair, now());
                }
            }
        }
    }
}

pub fn start(root: &Path) -> Option<Arc<Push>> {
    let loaded = if let Some(project) = host::setting("COLLIE_PUSH_HOME_PROJECT") {
        relay::Relay::home().and_then(|registrar| {
            let (home, sender) = relay::Home::connect(root, registrar)?;
            Push::open_mode(root, project, sender, Mode::Home(Box::new(home)))
        })
    } else if let Some(credentials) = host::variable("COLLIE_FCM_CREDENTIALS") {
        fcm::Firebase::load(&credentials)
            .and_then(|(project, sender)| Push::open(root, project, sender))
    } else if root.join("relay.json").is_file() {
        relay::Relay::load(root)
            .and_then(|(project, sender)| Push::open_mode(root, project, sender, Mode::Secondary))
    } else {
        return None;
    };
    let Ok((push, mut watch)) = loaded else {
        eprintln!("Push unavailable. Check service credentials and local storage.");
        return None;
    };
    let push = Arc::new(push);
    let weak = Arc::downgrade(&push);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let Some(push) = weak.upgrade() else {
                break;
            };
            let health = push
                .health
                .lock()
                .map(|mut v| std::mem::take(&mut *v))
                .unwrap_or_default();
            let Ok((observer, result)) = spawn_blocking(move || {
                watch.health.extend(health);
                let batch = watch.scan(now());
                (watch, batch)
            })
            .await
            else {
                break;
            };
            watch = observer;
            match result {
                Ok(batch) => push.flush(&mut watch, batch).await,
                Err(_) => eprintln!("Push storage unavailable, retrying"),
            }
        }
    });
    Some(push)
}

pub async fn handle(service: &Service, request: Request) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }

    if request.headers().contains_key(header::TRANSFER_ENCODING) {
        return Err(StatusCode::LENGTH_REQUIRED);
    }
    if let Ok(data) = commands::read_object(request).await {
        if service.push.get().is_none()
            && !matches!(data["op"].as_str(), Some("prepare" | "activate"))
        {
            return Err(StatusCode::NOT_FOUND);
        }
        if let Ok(reply) = registration(service, data).await {
            return Ok(([(header::CACHE_CONTROL, "no-store")], Json(reply)).into_response());
        }
    }
    Ok(snapshot::error(
        StatusCode::BAD_REQUEST,
        "Invalid push registration",
    ))
}

async fn registration(service: &Service, data: Value) -> Result<Value> {
    let op = data["op"].as_str().unwrap_or("direct");
    if matches!(op, "prepare" | "activate") {
        ensure!(
            host::variable("COLLIE_FCM_CREDENTIALS").is_none()
                && host::variable("COLLIE_PUSH_HOME_PROJECT").is_none(),
            "Direct delivery configured"
        );
        let root = service.root.clone();
        if op == "prepare" {
            let key = spawn_blocking(move || relay::prepare(&root)).await??;
            return Ok(json!({"key":key}));
        }
        let binding = data["binding"]
            .as_str()
            .filter(|b| commands::valid(b))
            .context("Invalid binding")?;
        ensure!(data["token"] == binding, "Invalid relay destination");
        Device::parse(
            &data,
            binding,
            data["project"].as_str().context("Missing project")?,
            now(),
        )?;
        let cfg = data.clone();
        let (sender, pinned) =
            spawn_blocking(move || relay::Relay::candidate(&root, &cfg)).await??;
        sender.check().await?;
        let root = service.root.clone();
        spawn_blocking(move || relay::Relay::pin(&root, pinned)).await??;
        if service.push.get().is_none() {
            let push = start(&service.root).context("Relay unavailable")?;
            let _ = service.push.set(push);
        }
    }
    let push = service.push.get().context("Missing sender")?;
    if op == "enroll" {
        ensure!(
            !matches!(push.mode, Mode::Secondary),
            "Home requires a phone registry"
        );
        let registrar = relay::Relay::home()?;
        if data["remove"] == true {
            return registrar.enroll(&data, "").await;
        }
        let home = data["home"]
            .as_str()
            .filter(|v| commands::valid(v))
            .context("Missing home registration")?
            .to_owned();
        let path = push.registry.clone();
        let device = spawn_blocking(move || devices::destination(&path, &home, now()))
            .await??
            .context("Unknown home device")?;
        return registrar.enroll(&data, &device.token).await;
    }
    ensure!(
        matches!(op, "direct" | "activate")
            && (op != "activate" || matches!(push.mode, Mode::Secondary)),
        "Invalid transport"
    );
    push.register(data).await?;
    Ok(
        json!({"registered":true,"mode":if !matches!(push.mode,Mode::Direct) {"relay"}else{"direct"},"registrar":!matches!(push.mode,Mode::Secondary)&&relay::Relay::home().is_ok()}),
    )
}
