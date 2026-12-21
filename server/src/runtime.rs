//! Live facts outside SQLite. A snapshot starts due work without waiting
//! for the Rex catalog, GitHub or Claude's job list.
pub(crate) mod background;
mod reconcile;
use crate::{Service, git, launch::settings};
use anyhow::Result;
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Notify;

#[derive(Default)]
struct Schedule(Arc<tokio::sync::Mutex<Option<Instant>>>);
impl Schedule {
    fn run(&self, seconds: u64, task: impl Future<Output = ()> + Send + 'static) {
        if let Ok(mut last) = self.0.clone().try_lock_owned()
            && last.is_none_or(|t| t.elapsed() >= Duration::from_secs(seconds))
        {
            *last = Some(Instant::now());
            tokio::spawn(async move {
                task.await;
                drop(last);
            });
        }
    }
}

#[derive(Default)]
pub(crate) struct Runtime {
    catalog: Schedule,
    cleanup: Schedule,
    stalled: Schedule,
    jobs: background::Inventory,
    roots: Mutex<VecDeque<(String, String)>>,
    stamps: HashMap<String, String>,
    pub changed: Arc<Notify>,
}

impl Runtime {
    pub fn new(root: &Path) -> Result<Self> {
        let mut state = Self::default();
        for provider in ["claude", "codex"] {
            state
                .stamps
                .insert(provider.to_owned(), settings::arguments(provider, root)?.1);
        }
        Ok(state)
    }

    pub fn tick(&self, service: &Service) {
        service.registry.schedule(false);
        let state = service.clone();
        self.catalog.run(4, async move {
            // A partial catalog is inconclusive. Keep the last confirmed addresses.
            let _ = reconcile::run(&state.root).await;
        });
        let state = service.clone();
        self.cleanup.run(4, async move {
            let _ =
                tokio::task::spawn_blocking(move || crate::cleanup::maintenance(&state.root)).await;
        });
        let state = service.clone();
        self.stalled.run(4, async move {
            let _ = tokio::task::spawn_blocking(move || {
                crate::terminal::hooks::stalled::recover(&state.root)
            })
            .await;
        });
        service.github.schedule(&service.root, false);
    }

    // Only older records lack a checkout root. Never hold the cache mutex
    // or an SQLite transaction while running Git.
    fn legacy_root(&self, cwd: &str, deadline: Instant) -> String {
        {
            let mut cache = self.roots.lock().unwrap();
            if let Some(index) = cache.iter().position(|(path, _)| path == cwd) {
                let entry = cache.remove(index).unwrap();
                let root = entry.1.clone();
                cache.push_back(entry);
                return root;
            }
        }
        let path = Path::new(cwd);
        let root = if !path.is_absolute() || !path.is_dir() {
            String::new()
        } else {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return String::new();
            };
            let found = tokio::runtime::Handle::current()
                .block_on(async { tokio::time::timeout(left, git::paths(path)).await });
            let Ok(Ok(paths)) = found else {
                return String::new();
            };
            paths
                .and_then(|[root, _, _]| root.canonicalize().ok())
                .and_then(|p| p.into_os_string().into_string().ok())
                .unwrap_or_default()
        };
        let mut cache = self.roots.lock().unwrap();
        if cache.len() >= 256 {
            cache.pop_front();
        }
        cache.push_back((cwd.into(), root.clone()));
        root
    }

    pub fn enrich(&self, rows: &mut [Value]) {
        let mut claude = rows
            .iter()
            .filter(|r| r["provider"] == "claude" && r["archived_at"].is_null())
            .peekable();
        let jobs = if claude.peek().is_some() {
            self.jobs.current(
                claude.any(|r| r["background_viewer"] == 1),
                self.changed.clone(),
            )
        } else {
            Default::default()
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        for row in rows.iter_mut().filter(|r| r["archived_at"].is_null()) {
            let Some(provider) = row["provider"].as_str() else {
                continue;
            };
            let outdated = row["background_viewer"] != 1
                && row["launch_stamp"].as_str() != self.stamps.get(provider).map(String::as_str);
            if provider == "claude"
                && let Some(phase) = jobs.phase(row)
            {
                row["background_phase"] = phase.into();
            }
            row["outdated"] = outdated.into();
            if row["checkout_root"].is_null() {
                row["checkout_root"] = self
                    .legacy_root(row["cwd"].as_str().unwrap_or_default(), deadline)
                    .into();
            }
        }
    }
}
