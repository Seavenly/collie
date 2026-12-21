//! One GitHub poll per host. Readers share an immutable snapshot while
//! provider requests, notification writes and cache replacement run.
use super::{
    alerts,
    cache::Cache,
    config::{self, Settings},
    github,
};
use crate::database;
use anyhow::{Context, Result};
use futures_util::{StreamExt, stream};
use jiff::{Timestamp, Zoned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const PERIOD: u64 = 300;
fn now() -> i64 {
    Timestamp::now().as_second()
}

fn resumes(settings: &Settings, time: Zoned) -> Result<Option<i64>> {
    let Some((first, last)) = settings.hours else {
        return Ok(None);
    };
    if settings.repositories.is_empty() {
        return Ok(None);
    }
    let mut date = time.date();
    for offset in 0..=7 {
        if settings
            .days
            .contains(&i64::from(date.weekday().to_monday_one_offset()))
        {
            if offset == 0 && (first..=last).contains(&time.hour()) {
                return Ok(None);
            }
            let candidate = date.at(first, 0, 0, 0).to_zoned(time.time_zone().clone())?;
            if candidate > time {
                return Ok(Some(candidate.timestamp().as_second()));
            }
        }
        date = date.tomorrow()?;
    }
    anyhow::bail!("Configure at least one working day.")
}

#[derive(Default, Clone)]
pub(crate) struct Snapshot {
    repositories: Vec<String>,
    cache: Cache,
    approvals: HashMap<String, github::Approvals>,
    closed: HashSet<String>,
    paused: Option<i64>,
}

impl Snapshot {
    fn delay(&self, remaining: u64) -> Duration {
        let seconds = self
            .paused
            .map_or(remaining, |p| remaining.min((p - now()).max(1) as u64));
        Duration::from_secs(seconds)
    }

    fn rows(&self) -> impl Iterator<Item = &Value> {
        self.repositories
            .iter()
            .filter_map(|r| self.cache.repositories.get(r))
            .flatten()
    }

    pub(crate) fn known(&self, key: &str) -> bool {
        self.rows().any(|r| r["key"] == key)
    }

    pub(crate) fn epic(&self) -> BTreeMap<String, Value> {
        self.rows()
            .filter_map(|row| {
                Some((
                    row["key"].as_str()?.to_owned(),
                    json!({
                        "key":row["key"], "number":row["number"], "title":row["title"],
                        "state":"OPEN", "decision":row["decision"], "draft":row["draft"],
                    }),
                ))
            })
            .collect()
    }

    fn pulls(&self) -> Vec<&Value> {
        let mut rows: Vec<_> = self.rows().collect();
        rows.sort_by(|a, b| b["updated"].as_str().cmp(&a["updated"].as_str()));
        rows
    }

    pub(crate) fn authoring(&self, key: &str) -> Option<Value> {
        self.pulls()
            .into_iter()
            .take(3000)
            .find(|row| row["key"] == key && row["lane"] == "mine")
            .and_then(|row| row.get("authoring_head"))
            .cloned()
    }

    pub(super) fn feed(&self, running: bool) -> Value {
        let mut rows = self.pulls();
        let omitted = rows.len().saturating_sub(3000);
        let listed: HashSet<_> = rows.iter().filter_map(|r| r["key"].as_str()).collect();
        let linked: Vec<_> = self
            .cache
            .linked
            .iter()
            .filter(|v| v["key"].as_str().is_some_and(|k| !listed.contains(k)))
            .collect();
        rows.truncate(3000);
        let coverage: Vec<_> = self
            .repositories
            .iter()
            .filter_map(|r| self.cache.search_limits.get(r))
            .flatten()
            .collect();
        let resumes = self
            .paused
            .and_then(|s| Timestamp::from_second(s).ok())
            .map(|t| {
                t.to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%a %H:%M")
                    .to_string()
            });
        json!({
            "repositories":self.repositories,"pulls":rows,"linked_pulls":linked,"omitted_pulls":omitted,
            "search_limits":coverage,"errors":self.cache.errors,"refreshing":running,
            "sources":{"github":{"errors":self.cache.errors,"refreshing":running}},
            "updated":self.cache.updated,"paused_until":self.paused,"resumes_at":resumes,
        })
    }

    async fn poll(&mut self, root: &Path, force: bool) -> Result<()> {
        let settings = match tokio::task::spawn_blocking(config::load).await? {
            Ok(settings) => settings,
            Err(error) => {
                self.cache.errors = vec![format!("GitHub · {error}")];
                self.paused = None;
                return Ok(());
            }
        };
        if self.cache.key != settings.feed_key {
            self.cache = Cache {
                version: 1,
                key: settings.feed_key.clone(),
                ..Default::default()
            };
            self.approvals.clear();
            self.closed.clear();
        }
        self.repositories = settings.repositories.clone();
        self.paused = resumes(&settings, Zoned::now())?;
        if self.repositories.is_empty() {
            self.cache.errors.clear();
            return Ok(());
        }
        if self.paused.is_some() && !force {
            return Ok(());
        }
        self.cache.attempted = now();
        self.cache.errors.clear();
        let mut observed = vec![];
        let mut login = None;
        match github::login().await {
            Err(error) => self.cache.errors.push(format!("GitHub · {error}")),
            Ok(name) => {
                self.collect(&settings, &name, &mut observed).await;
                if let Ok(keys) = linked_keys(root).await {
                    let previous = self.cache.linked_rows();
                    self.cache.linked = github::linked(
                        &settings,
                        &name,
                        keys,
                        &self.cache.repositories,
                        &previous,
                        &mut self.closed,
                    )
                    .await
                    .into_values()
                    .collect();
                }
                login = Some(name);
            }
        }
        if self.cache.errors.is_empty() {
            self.cache.updated = Some(now())
        }
        let root = root.to_owned();
        let mut cache = std::mem::take(&mut self.cache);
        self.cache = tokio::task::spawn_blocking(move || {
            if let Err(error) = alerts::record(
                &root,
                &cache.key,
                login.as_deref(),
                &observed,
                &cache.repositories,
                &cache.errors,
            ) {
                eprintln!("Could not record Review notifications: {error}");
            }
            if let Err(error) = cache.save(&root) {
                cache.errors.push(format!("Review cache · {error}"));
            }
            cache
        })
        .await?;
        Ok(())
    }

    async fn collect(&mut self, settings: &Settings, login: &str, observed: &mut Vec<String>) {
        let empty = github::Approvals::new();
        let mut jobs = Vec::new();
        for (i, repo) in settings.repositories.iter().enumerate() {
            let previous = self
                .cache
                .repositories
                .get(repo)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let approvals = self.approvals.get(repo).unwrap_or(&empty);
            jobs.push(async move {
                (
                    i,
                    repo,
                    github::read(repo, login, settings, previous, approvals).await,
                )
            });
        }
        let mut results = stream::iter(jobs)
            .buffer_unordered(4)
            .collect::<Vec<_>>()
            .await;
        results.sort_by_key(|(index, _, _)| *index);
        for (_, repo, result) in results {
            match result {
                Ok(group) => {
                    self.cache.repositories.insert(repo.clone(), group.rows);
                    self.cache
                        .search_limits
                        .insert(repo.clone(), group.coverage);
                    self.cache.errors.extend(group.warnings);
                    self.approvals.insert(repo.clone(), group.approvals);
                    observed.push(repo.clone());
                }
                Err(e) => self.cache.errors.push(format!("{repo} · {e}")),
            }
        }
    }
}

async fn linked_keys(root: &Path) -> Result<BTreeSet<String>> {
    database::with_connection(root, |db| {
        let mut stmt = db.prepare(
            "SELECT l.pr FROM review_links l JOIN agent_sessions a ON a.id=l.agent
            WHERE a.archived_at IS NULL UNION SELECT pr FROM waits WHERE pr IS NOT NULL",
        )?;
        Ok(stmt
            .query_map([], |r| Ok(r.get::<_, String>(0)?.to_ascii_lowercase()))?
            .collect::<rusqlite::Result<_>>()?)
    })
    .await
}

#[derive(Default)]
pub(crate) struct Poller(Mutex<State>);

#[derive(Default)]
struct State {
    snapshot: Arc<Snapshot>,
    next: Option<Instant>,
    generation: u64,
    running: bool,
}

impl Poller {
    pub(crate) fn restore(root: &Path) -> Self {
        let Ok(settings) = config::load() else {
            return Self::default();
        };
        let Some(cache) = Cache::load(root, &settings) else {
            return Self::default();
        };
        let age = now().saturating_sub(cache.attempted);
        let snapshot = Snapshot {
            cache,
            paused: resumes(&settings, Zoned::now()).unwrap_or_default(),
            repositories: settings.repositories,
            ..Default::default()
        };
        let next = (0..PERIOD as i64)
            .contains(&age)
            .then(|| Instant::now() + snapshot.delay(PERIOD - age as u64));
        Self(Mutex::new(State {
            snapshot: Arc::new(snapshot),
            next,
            ..Default::default()
        }))
    }

    pub(crate) fn revision(&self) -> (u64, bool) {
        let state = self.0.lock().unwrap();
        (state.generation, state.running)
    }

    pub(crate) fn snapshot(&self) -> (Arc<Snapshot>, bool) {
        let state = self.0.lock().unwrap();
        (state.snapshot.clone(), state.running)
    }

    pub(crate) fn schedule(self: &Arc<Self>, root: &Arc<PathBuf>, force: bool) {
        let mut state = self.0.lock().unwrap();
        if state.running || (!force && state.next.is_some_and(|next| next > Instant::now())) {
            return;
        }
        state.running = true;
        let snapshot = state.snapshot.clone();
        let root = root.clone();
        let poller = self.clone();
        tokio::spawn(async move {
            let update = tokio::spawn(async move {
                let mut data = tokio::task::spawn_blocking(move || (*snapshot).clone()).await?;
                data.poll(&root, force).await?;
                Ok::<_, anyhow::Error>(data)
            })
            .await
            .context("GitHub poll failed")
            .and_then(|r| r);
            let mut state = poller.0.lock().unwrap();
            match update {
                Ok(data) => state.snapshot = Arc::new(data),
                Err(error) => eprintln!("Review poll failed: {error}"),
            }
            state.next = Some(Instant::now() + state.snapshot.delay(PERIOD));
            state.generation += 1;
            state.running = false;
        });
    }
}
