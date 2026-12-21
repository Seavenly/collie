//! One serial worker per source with a bounded queue. A refresh returns
//! previous evidence immediately, even when the next read is slow.
use super::{evidence, github, jira::Jira};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

pub(super) enum Source {
    Github,
    Tracker(Arc<Jira>),
    Titles(Arc<Jira>),
}
impl Source {
    fn info(&self) -> (&'static str, &'static str, u64) {
        match self {
            Self::Github => ("GitHub", "epic-github.json", 90),
            Self::Tracker(_) => ("Jira", "epic-jira.json", 120),
            Self::Titles(_) => ("Jira titles", "epic-titles.json", 3600),
        }
    }
    async fn read(&self, signature: &Value, prior: &Value) -> Result<(Value, Option<String>)> {
        Ok(match self {
            Self::Github => github::read(signature, prior).await?,
            Self::Tracker(jira) => (jira.tracker(signature).await?, None),
            Self::Titles(jira) => (jira.titles(signature).await?, None),
        })
    }
}

fn now() -> f64 {
    jiff::Timestamp::now().as_nanosecond() as f64 / 1e9
}

pub(super) fn save(path: &Path, rows: &Value) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    serde_json::to_writer(&mut file, rows)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

struct Record {
    row: Value,
    loaded: Instant,
    age: f64,
}
#[derive(Default)]
struct State {
    records: VecDeque<Record>,
    pending: VecDeque<(Value, Value)>,
    running: Option<Value>,
}
pub(super) struct Cache {
    source: Source,
    path: PathBuf,
    state: Mutex<State>,
}

impl Cache {
    pub fn new(root: &Path, source: Source) -> Arc<Self> {
        let path = root.join(source.info().1);
        let mut state = State::default();
        if let Ok((Value::Array(rows), _)) = evidence(root, &path, 64 * 1024 * 1024) {
            for row in rows.into_iter().rev().take(16) {
                if let Some(at) = row["at"].as_f64()
                    && !row["evidence"].is_null()
                {
                    state.records.push_front(Record {
                        row,
                        loaded: Instant::now(),
                        age: (now() - at).max(0.),
                    });
                }
            }
        }
        Arc::new(Self {
            source,
            path,
            state: Mutex::new(state),
        })
    }
    pub fn peek(&self, key: &str) -> Value {
        self.state
            .lock()
            .unwrap()
            .records
            .iter()
            .find(|r| r.row["key"] == key)
            .map(|r| r.row["evidence"]["title"].clone())
            .unwrap_or_default()
    }
    pub fn current(
        self: &Arc<Self>,
        key: Value,
        signature: Value,
        force: bool,
    ) -> (Value, Option<String>, bool) {
        let mut state = self.state.lock().unwrap();
        let mut stale = true;
        let mut prior = Value::Null;
        let mut warning = None;
        if let Some(index) = state.records.iter().position(|r| r.row["key"] == key) {
            let record = state.records.remove(index).unwrap();
            warning = record.row["issue"].as_str().map(String::from);
            let ttl = if warning.is_some() {
                30
            } else {
                self.source.info().2
            };
            stale = record.row["signature"] != signature
                || record.loaded.elapsed().as_secs_f64() + record.age >= ttl as f64;
            prior = record.row["evidence"].clone();
            state.records.push_back(record);
        }
        if state.running.as_ref() != Some(&key) && (force || stale) {
            let start = state.running.is_none() && state.pending.is_empty();
            state.pending.retain(|(k, _)| k != &key);
            state.pending.push_back((key.clone(), signature));
            if state.pending.len() > 8 {
                state.pending.pop_front();
            }
            if start {
                tokio::spawn(self.clone().work());
            }
        }
        let pending =
            state.running.as_ref() == Some(&key) || state.pending.iter().any(|(k, _)| k == &key);
        (prior, warning, pending)
    }

    async fn work(self: Arc<Self>) {
        loop {
            let (key, signature, prior) = {
                let mut state = self.state.lock().unwrap();
                let Some((key, signature)) = state.pending.pop_back() else {
                    state.running = None;
                    return;
                };
                state.running = Some(key.clone());
                let prior = state
                    .records
                    .iter()
                    .find(|r| r.row["key"] == key)
                    .map(|r| r.row["evidence"].clone())
                    .unwrap_or_default();
                (key, signature, prior)
            };
            let (data, warning) =
                self.source
                    .read(&signature, &prior)
                    .await
                    .unwrap_or_else(|error| {
                        let extra = error
                            .downcast_ref::<super::jira::HttpError>()
                            .map(|e| format!(" (HTTP {})", e.0))
                            .unwrap_or_default();
                        (
                            prior,
                            Some(format!(
                                "{} evidence is unavailable{extra}",
                                self.source.info().0
                            )),
                        )
                    });
            let rows = {
                let mut state = self.state.lock().unwrap();
                state.records.retain(|r| r.row["key"] != key);
                state.records.push_back(Record{row:json!({"key":key,"signature":signature,"at":now(),"issue":warning,"evidence":data}),loaded:Instant::now(),age:0.});
                if state.records.len() > 16 {
                    state.records.pop_front();
                }
                Value::Array(
                    state
                        .records
                        .iter()
                        .filter(|r| !r.row["evidence"].is_null())
                        .map(|r| r.row.clone())
                        .collect(),
                )
            };
            let path = self.path.clone();
            let _ = tokio::task::spawn_blocking(move || save(&path, &rows)).await;
        }
    }
}
