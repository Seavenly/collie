//! One sampler per host. No terminal subscription or attention revision changes.
mod collect;
mod history;
mod incident;
#[cfg(test)]
mod tests;

use crate::{Service, snapshot};
use anyhow::{Context, Result};
use axum::{
    http::{HeaderMap, StatusCode},
    response::Response,
};
use collie_protocol::health::*;
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
pub(crate) struct Monitor {
    data: Mutex<Data>,
    processes: Mutex<collect::Ranking>,
    permits: Arc<tokio::sync::Mutex<()>>,
}
#[derive(Default)]
struct Data {
    store: Option<history::Store>,
    sample: Option<Sample>,
    state: incident::State,
    saved: String,
    retry: i64,
}
impl Data {
    fn tick(&mut self, root: &Path, s: Sample, mut events: Vec<Kind>) -> Result<Vec<Kind>> {
        let now = s.at;
        if self.store.is_none() && now >= self.retry {
            self.retry = now + 60;
            if let Ok(store) = history::Store::open(root) {
                if self.sample.is_none()
                    && let Ok(Some(json)) = store.state()
                {
                    self.state = serde_json::from_str(&json).unwrap_or_default();
                }
                self.store = Some(store);
            }
        }
        self.state.observe(&s, &mut events);
        self.sample = Some(s);
        if let Some(store) = &mut self.store {
            let json = serde_json::to_string(&self.state)?;
            let changed = json != self.saved;
            if store
                .record(
                    self.sample.as_ref().unwrap(),
                    &events,
                    changed.then_some(json.as_str()),
                )
                .is_err()
            {
                self.store = None;
                self.retry = now + 60;
                self.saved.clear();
                // Low disk can prevent recording the very incident we need to send.
                eprintln!("Health history temporarily unavailable");
            } else if changed {
                self.saved = json
            }
        }
        Ok(events)
    }
}

pub fn start(
    root: Arc<std::path::PathBuf>,
    monitor: &Arc<Monitor>,
    push: Arc<std::sync::OnceLock<Arc<crate::push::Push>>>,
) {
    let weak = Arc::downgrade(monitor);
    tokio::spawn(async move {
        let mut prev = collect::Counters::default();
        let mut timer = tokio::time::interval(Duration::from_secs(5));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            let Some(m) = weak.upgrade() else { break };
            let dir = root.clone();
            let push = push.clone();
            let Ok(next) = tokio::task::spawn_blocking(move || {
                let at = jiff::Timestamp::now().as_second();
                let (s, events) = collect::sample(&dir, at, &mut prev);
                if let Ok(mut data) = m.data.lock() {
                    match data.tick(&dir, s, events) {
                        Ok(events) => {
                            if let Some(push) = push.get() {
                                push.health_events(&events, at)
                            }
                        }
                        Err(_) => eprintln!("Health history temporarily unavailable"),
                    }
                }
                prev
            })
            .await
            else {
                break;
            };
            prev = next;
        }
    });
}

fn query(query: &str) -> Option<(Option<usize>, bool)> {
    let mut range = None;
    let mut processes = false;
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        match k.as_ref() {
            "range" if range.is_none() => {
                range = Some(RANGES.iter().position(|s| s.to_string() == v)?)
            }
            "processes" if !processes && v == "1" => processes = true,
            _ => return None,
        }
    }
    Some((range, processes))
}
pub async fn get(
    service: &Service,
    headers: &HeaderMap,
    params: &str,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let (range, processes) = query(params).ok_or(StatusCode::BAD_REQUEST)?;
    let monitor = service.health.clone();
    let headers = headers.clone();
    let read = async move {
        let permit = monitor.permits.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || -> Result<_> {
            let _guard = permit;
            let mut response = {
                let data = monitor
                    .data
                    .lock()
                    .map_err(|_| anyhow::anyhow!("sampler unavailable"))?;
                let sample = data.sample.clone().context("warming up")?;
                let history = if let (Some(db), Some(i)) = (&data.store, range) {
                    Some(db.range(sample.at, i)?)
                } else {
                    None
                };
                Snapshot {
                    sample,
                    history,
                    processes: None,
                    warnings: data.state.active().into_iter().map(|v| v.0).collect(),
                    recording: data.store.is_some(),
                }
            };
            if processes {
                response.processes = monitor.processes.lock().ok().map(|mut r| r.get());
            }
            snapshot::response(
                serde_json::to_vec(&response)?,
                &headers,
                snapshot::Representation::Legacy,
            )
        })
        .await
    };
    tokio::time::timeout(Duration::from_secs(3), read)
        .await
        .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
