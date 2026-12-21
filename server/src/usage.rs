//! Project only the public quota fields. Never expose provider diagnostics,
//! request IDs or arbitrary data from a status-line payload.
mod claude;
mod codex;
use crate::{Service, host, snapshot};
use axum::{
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
pub use claude::{record, setup};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const MAX: u64 = 1024 * 1024;

fn seconds(n: &Value) -> Option<i64> {
    n.as_i64().filter(|n| *n > 0)
}

fn window(label: &str, used: &Value, reset: &Value, duration: Option<i64>) -> Option<Value> {
    if !(0.0..=100.0).contains(&used.as_f64()?) {
        return None;
    }
    Some(json!({"label":label,"used":used,"resets_at":seconds(reset),"duration_seconds":duration}))
}

fn account(provider: &str, windows: Vec<Value>, captured: Option<i64>) -> Option<Value> {
    (!windows.is_empty())
        .then(|| json!({"provider":provider,"label":"","windows":windows,"captured_at":captured}))
}

#[derive(Default)]
struct Cache {
    last: Option<Instant>,
    codex: Option<Value>,
    failed: bool,
}

#[derive(Default)]
pub(crate) struct Reader(Mutex<Cache>);

impl Reader {
    async fn current(&self, force: bool) -> (Option<Value>, bool) {
        let requested = Instant::now();
        let mut cache = self.0.lock().await;
        let ttl = Duration::from_secs(if cache.failed { 15 } else { 45 });
        if let Some(last) = cache.last
            && (requested <= last || (!force && requested.duration_since(last) < ttl))
        {
            return (cache.codex.clone(), cache.failed);
        }
        cache.failed = false;
        if let Some(program) = host::executable("codex") {
            match codex::read(program).await {
                Ok(meters) => {
                    cache.codex = account("codex", meters, Some(jiff::Timestamp::now().as_second()))
                }
                Err(_) => cache.failed = true,
            }
        } else {
            cache.codex = None;
        }
        cache.last = Some(Instant::now());
        (cache.codex.clone(), cache.failed)
    }
}

pub(crate) async fn get(service: &Service, headers: &HeaderMap) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let refresh = headers.get_all(header::CACHE_CONTROL).iter().any(|v| {
        v.to_str()
            .unwrap_or_default()
            .split(',')
            .any(|p| p.trim().eq_ignore_ascii_case("no-cache"))
    });
    let (codex, failed) = service.usage.current(refresh).await;
    let root = service.root.clone();
    let headers = headers.clone();
    tokio::task::spawn_blocking(move || {
        let accounts: Vec<_> = codex.into_iter().chain(claude::read(&root)).collect();
        let message = failed.then_some("Could not refresh Codex usage from this host.");
        snapshot::response(
            json!({"accounts":accounts,"message":message})
                .to_string()
                .into_bytes(),
            &headers,
            snapshot::Representation::Legacy,
        )
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
