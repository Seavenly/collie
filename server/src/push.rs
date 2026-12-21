//! Optional host-side Android alerts. Neither the registry nor the network
//! client is opened unless the service account is configured.
mod devices;
mod envelope;
mod events;
mod fcm;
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

pub struct Push {
    registry: PathBuf,
    project: String,
    sender: Box<dyn Sender>,
    // Serialize changes to the same registry without holding SQLite locks
    // during Firebase validation.
    registrations: Mutex<()>,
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
        let registry = root.join("push.sqlite3");
        devices::init(&registry)?;
        let watcher = events::Watch::new(root, registry.clone(), now())?;
        Ok((
            Self {
                registry,
                project,
                sender: Box::new(sender),
                registrations: Mutex::new(()),
            },
            watcher,
        ))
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
            return spawn_blocking(move || devices::remove(&path, &binding, None)).await?;
        }
        let device = Device::parse(&data, &binding, &self.project, now())?;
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
            if now().saturating_sub(at) >= TTL {
                watch.finish(&pair);
                continue;
            }
            let result = match envelope::message(&device, &pair.1, fields, at) {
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
                    eprintln!("FCM accepted {kind} on attempt {attempt}");
                    watch.finish(&pair);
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
                        eprintln!("FCM retired an unregistered device");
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
    let credentials = host::variable("COLLIE_FCM_CREDENTIALS")?;
    let loaded = fcm::Firebase::load(&credentials)
        .and_then(|(project, sender)| Push::open(root, project, sender));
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
            let Ok((observer, result)) = spawn_blocking(move || {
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
    let push = service.push.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    if request.headers().contains_key(header::TRANSFER_ENCODING) {
        return Err(StatusCode::LENGTH_REQUIRED);
    }
    if let Ok(data) = commands::read_object(request).await
        && push.register(data).await.is_ok()
    {
        return Ok((
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"registered":true})),
        )
            .into_response());
    }
    Ok(snapshot::error(
        StatusCode::BAD_REQUEST,
        "Invalid push registration",
    ))
}
