//! One read-only SQLite observer per host. External hook processes write
//! independently, so the observer checks the commit counter on a persistent
//! connection. Readers receive the latest full state even after a missed wake.
use crate::{Service, workspace};
use anyhow::{Result, ensure};
use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use collie_protocol::{Event, Request, SUBPROTOCOL, Workspace};
use rusqlite::{Connection, OpenFlags};
use std::{path::PathBuf, sync::Arc, time::Duration};

use tokio::{
    sync::{mpsc, watch},
    time::{Instant, timeout},
};

#[derive(Clone)]
pub struct Feed {
    reference_host: Option<HeaderValue>,
    auth: HeaderValue,
    review: workspace::Observer,
    epic: workspace::Observer,
    today: workspace::Observer,
    engineering: watch::Sender<Option<String>>,
    state: watch::Sender<Option<Arc<Snapshot>>>,
    refresh: mpsc::Sender<()>,
}

struct Snapshot {
    revision: String,
    message: Message,
}

impl Snapshot {
    fn new(revision: String, snapshot: serde_json::Value) -> Result<Self> {
        let event = Event::Attention {
            revision: revision.clone(),
            snapshot,
        };
        Ok(Self {
            revision,
            message: Message::text(serde_json::to_string(&event)?),
        })
    }
}

impl Feed {
    pub fn refresh_workspace(&self, workspace: Workspace) {
        match workspace {
            Workspace::Review => self.review.refresh(),
            Workspace::Today => self.today.refresh(),
            Workspace::Epic => self.epic.refresh(),
            Workspace::Engineering => {
                self.engineering
                    .send_replace(Some(uuid::Uuid::new_v4().simple().to_string()));
            }
        }
    }

    pub fn wake(&self) {
        if self.state.receiver_count() > 0 {
            let _ = self.refresh.try_send(());
        }
    }

    pub fn start(service: Service, path: PathBuf) -> Self {
        let (state, _) = watch::channel::<Option<Arc<Snapshot>>>(None);
        let (refresh, mut requests) = mpsc::channel(1);
        let updates = state.clone();
        let auth = service.authorization.clone();
        let reference_host = service.reference_host.clone();
        let review = workspace::Observer::start(service.clone(), workspace::Observed::Review);
        let epic = workspace::Observer::start(service.clone(), workspace::Observed::Epic);
        let today = workspace::Observer::start(service.clone(), workspace::Observed::Today);
        tokio::spawn(async move {
            let mut db = None;
            let mut version = None;
            let mut last = None;
            loop {
                let explicit = tokio::select! {
                    _ = service.runtime.changed.notified(), if updates.receiver_count() > 0 => true,
                    request = requests.recv() => {
                        if request.is_none() { break; }
                        true
                    }
                    _ = tokio::time::sleep(Duration::from_millis(200)), if updates.receiver_count() > 0 => false,
                };
                if updates.receiver_count() == 0 {
                    continue;
                }
                let file = path.clone();
                let Ok((connection, current)) = tokio::task::spawn_blocking(move || {
                    let conn = db.or_else(|| {
                        Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
                    });
                    let current = conn.as_ref().and_then(|c| {
                        c.pragma_query_value(None, "data_version", |row| row.get::<_, i64>(0))
                            .ok()
                    });
                    (conn, current)
                })
                .await
                else {
                    break;
                };
                db = connection;
                // Reconcile time-based waits, archive retention, background
                // agents and review maintenance even without a SQLite commit.
                let due = last.is_none_or(|at: Instant| at.elapsed() >= Duration::from_secs(4));
                if !explicit && version == current && !due {
                    continue;
                }
                version = current;
                last = Some(Instant::now());
                let next = timeout(
                    Duration::from_secs(10),
                    crate::snapshot::read(&service, true),
                )
                .await
                .ok()
                .and_then(|r| {
                    r.map_err(|e| eprintln!("Attention read failed: {e:#}"))
                        .ok()
                })
                .and_then(|data| Snapshot::new(data.revision, data.value).ok())
                .map(Arc::new);
                updates.send_if_modified(|previous| {
                    let changed = previous.as_ref().map(|s| &s.revision)
                        != next.as_ref().map(|s| &s.revision);
                    if changed {
                        *previous = next;
                    }
                    changed || explicit
                });
            }
        });
        Self {
            reference_host,
            auth,
            epic,
            review,
            today,
            engineering: watch::channel(Some("initial".into())).0,
            state,
            refresh,
        }
    }
}

pub async fn upgrade(
    State(feed): State<Feed>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    if !crate::snapshot::authorized(&headers, &feed.auth) || headers.contains_key(header::ORIGIN) {
        return Err(StatusCode::NOT_FOUND);
    }
    let ws = ws
        .protocols([SUBPROTOCOL])
        .max_message_size(1024)
        .max_frame_size(1024);
    if ws.selected_protocol().is_none() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let reference_host = feed.reference_host.clone();
    let mut response = ws.on_upgrade(move |socket| async move {
        let _ = stream(socket, feed).await;
    });
    if let Some(host) = reference_host {
        response
            .headers_mut()
            .insert(collie_protocol::HOST_HEADER, host);
    }
    response.headers_mut().insert(
        collie_protocol::WORKSPACES_HEADER,
        HeaderValue::from_static(collie_protocol::WORKSPACES_VERSION),
    );
    response.headers_mut().insert(
        collie_protocol::ENGINEERING_HEADER,
        HeaderValue::from_static(collie_protocol::WORKSPACES_VERSION),
    );
    response.headers_mut().insert(
        collie_protocol::EPIC_HEADER,
        HeaderValue::from_static(collie_protocol::WORKSPACES_VERSION),
    );
    response.headers_mut().insert(
        collie_protocol::FLOCK_HEADER,
        HeaderValue::from_static("v1"),
    );
    response.headers_mut().insert(
        collie_protocol::TRAILS_HEADER,
        HeaderValue::from_static("v1"),
    );
    response.headers_mut().insert(
        collie_protocol::WORKFLOWS_HEADER,
        HeaderValue::from_static("v1"),
    );
    Ok(response)
}

async fn stream(mut socket: WebSocket, feed: Feed) -> Result<()> {
    let Some(Ok(Message::Text(text))) = timeout(Duration::from_secs(10), socket.recv()).await?
    else {
        return Ok(());
    };
    let Request::SubscribeAttention {
        revision: mut known,
    } = serde_json::from_str(&text)?
    else {
        return Ok(());
    };
    let mut updates = feed.state.subscribe();
    let mut pending = true;
    let _ = feed.refresh.try_send(());
    let mut heartbeat = tokio::time::interval_at(
        Instant::now() + Duration::from_secs(15),
        Duration::from_secs(15),
    );
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut awaiting_pong = false;
    let mut review = None;
    let mut today = None;
    let mut epic = None;
    let mut engineering = None;
    loop {
        let message = tokio::select! {
            message=workspace::changed(&mut review, Workspace::Review)=>message?,
            message=workspace::changed(&mut today, Workspace::Today)=>message?,
            message=workspace::changed(&mut epic, Workspace::Epic)=>message?,
            message=workspace::changed(&mut engineering, Workspace::Engineering)=>message?,
            result = updates.changed() => {
                result?;
                let update = updates.borrow_and_update().clone();
                let message = match update {
                    None => { known = None; Message::text(serde_json::to_string(&Event::<()>::Unavailable)?) }
                    Some(snapshot) if known.as_ref() == Some(&snapshot.revision) => {
                        if !pending { continue; }
                        Message::text(serde_json::to_string(&Event::<()>::Current { revision: snapshot.revision.clone() })?)
                    }
                    Some(snapshot) => {
                        known = Some(snapshot.revision.clone());
                        snapshot.message.clone()
                    }
                };
                pending = false;
                message
            }
            _ = heartbeat.tick() => {
                ensure!(!awaiting_pong, "Heartbeat expired");
                awaiting_pong = true;
                Message::Ping(Default::default())
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Pong(_))) => awaiting_pong = false,
                    Some(Ok(Message::Ping(_))) => (),
                    Some(Ok(Message::Text(text))) => match serde_json::from_str::<Request>(&text)? {
                        Request::RefreshAttention => {
                            if !pending {
                                pending = true;
                                let _ = feed.refresh.try_send(());
                            }
                        }
                        Request::Watch{workspace,enabled}=>{
                            let slot=match workspace {
                                Workspace::Review=>&mut review,
                                Workspace::Today=>&mut today,
                                Workspace::Engineering=>&mut engineering,
                                Workspace::Epic=>&mut epic,
                            };
                            if enabled != slot.is_some() {
                                *slot=enabled.then(||match workspace {
                                    Workspace::Review=>feed.review.subscribe(),
                                    Workspace::Today=>feed.today.subscribe(),
                                    Workspace::Epic=>feed.epic.subscribe(),
                                    Workspace::Engineering=>workspace::Subscription::direct(feed.engineering.subscribe()),
                                });
                            }
                        }
                        Request::SubscribeAttention{..}=>return Ok(()),
                    },
                    _ => return Ok(()),
                }
                continue;
            }
        };
        timeout(Duration::from_secs(10), socket.send(message)).await??;
    }
}
