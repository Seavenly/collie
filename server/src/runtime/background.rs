//! Observe existing Claude jobs without changing terminal ownership.
use super::Schedule;
use crate::{host, provider};
use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{process::Command, sync::Notify};

#[derive(Default, PartialEq)]
pub(super) struct Jobs(HashMap<String, (String, String)>);

impl Jobs {
    fn parse(rows: Vec<Value>) -> Self {
        let mut sessions = HashSet::new();
        let mut ids = HashSet::new();
        let mut ambiguous = HashSet::new();
        let mut repeated = HashSet::new();
        for row in &rows {
            if let Some(id) = row["id"].as_str()
                && !ids.insert(id)
            {
                repeated.insert(id);
            }
            if let Some(thread) = row["sessionId"].as_str()
                && !sessions.insert(thread)
            {
                ambiguous.insert(thread);
            }
        }
        let mut jobs = HashMap::new();
        for row in &rows {
            if let (Some(id), Some(thread), Some(cwd), Some(state)) = (
                row["id"].as_str(),
                row["sessionId"].as_str(),
                row["cwd"].as_str(),
                row["state"].as_str(),
            ) && row["kind"] == "background"
                && id.len() == 8
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && !thread.is_empty()
                && !repeated.contains(id)
                && !ambiguous.contains(thread)
                && Path::new(cwd).is_absolute()
                && !cwd.contains('\0')
                && matches!(state, "working" | "blocked" | "idle")
            {
                jobs.insert(thread.to_owned(), (cwd.to_owned(), state.to_owned()));
            }
        }
        Self(jobs)
    }

    async fn read() -> Result<Self> {
        let home = host::home()?;
        let config = host::variable("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude"));
        Ok(Self::parse(list(&config).await?))
    }

    pub fn phase(&self, row: &Value) -> Option<&str> {
        let (cwd, state) = self.0.get(row["conversation"].as_str()?)?;
        (row["background_viewer"] == 1 || Path::new(row["cwd"].as_str()?) == Path::new(cwd))
            .then_some(state)
    }
}

type CachedJobs = Option<(Instant, Arc<Jobs>)>;

#[derive(Default)]
pub(super) struct Inventory {
    refresh: Schedule,
    cache: Arc<Mutex<CachedJobs>>,
}
impl Inventory {
    pub fn current(&self, viewer: bool, changed: Arc<Notify>) -> Arc<Jobs> {
        let cache = self.cache.clone();
        self.refresh.run(if viewer { 4 } else { 12 }, async move {
            if let Ok(jobs) = Jobs::read().await {
                let mut state = cache.lock().unwrap();
                let previous = fresh(&state);
                if previous.as_ref() != &jobs {
                    changed.notify_one();
                }
                *state = Some((Instant::now(), Arc::new(jobs)));
            }
        });
        fresh(&self.cache.lock().unwrap())
    }
}
fn fresh(state: &CachedJobs) -> Arc<Jobs> {
    state
        .as_ref()
        .filter(|(t, _)| t.elapsed() <= Duration::from_secs(16))
        .map(|(_, jobs)| jobs.clone())
        .unwrap_or_default()
}

pub(crate) async fn list(config: &Path) -> Result<Vec<Value>> {
    let home = host::home()?;
    let mut cmd = Command::new(host::executable("claude").context("Missing Claude")?);
    cmd.current_dir(home).env_remove("CLAUDE_CONFIG_DIR");
    if let Some(config) = host::provider_config("CLAUDE_CONFIG_DIR", config)? {
        cmd.env("CLAUDE_CONFIG_DIR", config.canonicalize().unwrap_or(config));
    }
    cmd.args(["agents", "--json"]);
    let bytes = provider::output(cmd, 512 * 1024, 2, false).await?;
    Ok(serde_json::from_slice(&bytes)?)
}
