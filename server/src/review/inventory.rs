//! Last successful saved and agent reviews. Provider reads run independently.
//! An agent action and a background read publish under the same writer lock.
use super::{comments, registry};
use crate::{commands, git, host};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Inventory {
    saved: Mutex<Source>,
    agents: Mutex<Source>,
    pub(super) writer: tokio::sync::Mutex<()>,
}

#[derive(Default, Clone)]
struct Source {
    rows: Arc<Vec<Value>>,
    error: Option<String>,
    generation: u64,
    finished: Option<Instant>,
    running: bool,
}

impl Source {
    fn begin(&mut self, force: bool) -> bool {
        if self.running
            || (!force
                && self
                    .finished
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(60)))
        {
            return false;
        }
        self.running = true;
        true
    }

    fn publish(&mut self, rows: Vec<Value>) {
        if *self.rows != rows || self.error.is_some() {
            self.generation += 1;
            self.rows = Arc::new(rows);
        }
        self.error = None;
    }

    fn finish(&mut self, result: Result<Option<Vec<Value>>>, label: &str) {
        match result {
            Ok(Some(rows)) => self.publish(rows),
            Ok(None) => (),
            Err(error) => {
                let message = format!("{label} · {error}");
                if self.error.as_ref() != Some(&message) {
                    self.error = Some(message);
                    self.generation += 1;
                }
            }
        }
        self.running = false;
        self.finished = Some(Instant::now());
    }

    fn revision(&self) -> (u64, bool) {
        (self.generation, self.running)
    }
}

impl Inventory {
    pub(crate) fn schedule(self: &Arc<Self>, force: bool) {
        if self.saved.lock().unwrap().begin(force) {
            let inventory = self.clone();
            tokio::spawn(async move {
                let result = registry::list(false, false)
                    .await
                    .map(|entries| Some(saved_rows(&entries)));
                inventory.saved.lock().unwrap().finish(result, "tuicr");
            });
        }
        if self.agents.lock().unwrap().begin(force) {
            let inventory = self.clone();
            tokio::spawn(async move {
                let _guard = inventory.writer.lock().await;
                let result = async {
                    if host::executable("tuicr-reviews").is_none() {
                        return Ok(None);
                    }
                    let entries = registry::list(true, false).await?;
                    local_rows(entries).await.map(Some)
                }
                .await;
                inventory
                    .agents
                    .lock()
                    .unwrap()
                    .finish(result, "Local reviews");
            });
        }
    }

    pub(super) async fn publish_local(&self, entries: Vec<Value>) -> Result<()> {
        let rows = local_rows(entries).await?;
        self.agents.lock().unwrap().publish(rows);
        Ok(())
    }

    pub(crate) fn local_revision(&self) -> (u64, bool) {
        self.agents.lock().unwrap().revision()
    }

    pub(super) fn revision(&self) -> [(u64, bool); 2] {
        [self.saved.lock().unwrap().revision(), self.local_revision()]
    }

    pub(super) fn decorate(&self, feed: &mut Value) -> Result<()> {
        let saved = self.saved.lock().unwrap().clone();
        let agents = self.agents.lock().unwrap().clone();
        let errors = feed["errors"]
            .as_array_mut()
            .context("Missing GitHub errors")?;
        errors.extend(
            saved
                .error
                .iter()
                .chain(&agents.error)
                .cloned()
                .map(Value::String),
        );
        feed["refreshing"] = json!(feed["refreshing"] == true || saved.running || agents.running);
        for (source, name, field) in [
            (saved, "saved", "registry"),
            (agents, "agents", "agent_reviews"),
        ] {
            let errors: Vec<_> = source.error.into_iter().collect();
            feed["sources"][name] = json!({"errors":errors, "refreshing":source.running});
            feed[field] = Value::Array(source.rows.as_ref().clone());
        }
        Ok(())
    }

    pub(crate) fn evidence(&self) -> BTreeMap<String, Value> {
        let rows = self.agents.lock().unwrap().rows.clone();
        evidence(&rows)
    }
}

fn saved_rows(entries: &[Value]) -> Vec<Value> {
    entries
        .iter()
        .filter_map(|entry| {
            if entry["kind"] != "pr" {
                return None;
            }
            let slug = entry["slug"].as_str()?;
            let key = registry::saved_key(slug)?;
            Some(json!({"slug":slug, "key":key, "active":entry["active"]==true}))
        })
        .collect()
}

async fn local_rows(entries: Vec<Value>) -> Result<Vec<Value>> {
    tokio::task::spawn_blocking(move || agent_rows(&entries)).await?
}

fn agent_rows(entries: &[Value]) -> Result<Vec<Value>> {
    let mut positions = HashMap::new();
    let mut rows = vec![];
    for entry in entries {
        let Some(slug) = registry::local_slug(entry) else {
            continue;
        };
        let branch = entry["branch"].as_str().unwrap();
        let folder = entry["worktree"].as_str().unwrap();
        let root = Path::new(folder).canonicalize().ok().filter(|p| p.is_dir());
        let token = match &entry["slug"] {
            Value::Null => branch,
            Value::String(s) if s.is_empty() => branch,
            Value::String(s) => s,
            _ => &slug,
        };
        let token = if token.chars().count() <= 200 && token.chars().all(comments::printable) {
            token
        } else {
            &slug
        };
        let pinned = entry["kind"] == "manifest"
            && ["base_sha", "head_sha"]
                .iter()
                .all(|key| entry[key].as_str().is_some_and(git::revision));
        let range = pinned.then(|| json!({"base":entry["base_sha"],"head":entry["head_sha"]}));
        let session = pinned
            .then(|| comments::session_id(&entry["session_slug"]))
            .flatten();
        let field = |name: &str| entry[name].as_str().filter(|s| !s.is_empty());
        let row = json!({
            "slug": slug, "revision": registry::revision(entry)?, "token": token,
            "kind": entry["kind"], "branch": branch, "worktree": folder,
            "checkout_root": root.as_deref().and_then(Path::to_str).unwrap_or_default(),
            "title": field("summary").unwrap_or(branch).chars().take(200).collect::<String>(),
            "status": field("lifecycle").unwrap_or("review_ready"),
            "health": field("health").unwrap_or("unknown"),
            "pinned_range": range, "session_slug": session,
        });
        if let Some(&index) = positions.get(&slug) {
            rows[index] = row;
        } else {
            positions.insert(slug, rows.len());
            rows.push(row);
        }
    }
    Ok(rows)
}

fn evidence(rows: &[Value]) -> BTreeMap<String, Value> {
    let mut reviews = BTreeMap::new();
    let mut aliases = HashMap::new();
    for row in rows {
        let (Some(slug), Some(token)) = (row["slug"].as_str(), row["token"].as_str()) else {
            continue;
        };
        let evidence = json!({
            "slug": slug, "status": row["status"], "health": row["health"],
            "pinned_range": row["pinned_range"],
        });
        reviews.insert(slug.into(), evidence.clone());
        if !token.strip_prefix("local:").is_some_and(commands::valid) {
            aliases
                .entry(token)
                .and_modify(|v| *v = None)
                .or_insert(Some(evidence));
        }
    }
    reviews.extend(
        aliases
            .into_iter()
            .filter_map(|(k, v)| Some((k.into(), v?))),
    );
    reviews
}
