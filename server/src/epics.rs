//! Local evidence for epic ownership. Stale legacy runs count only with a unique live holder.
mod cache;
mod github;
pub(crate) mod jira;
mod junction;
mod model;
mod runs;
use crate::host;
use anyhow::{Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap, fs, io::Read, os::unix::fs::OpenOptionsExt, path::Path, time::SystemTime,
};

fn evidence(root: &Path, path: &Path, limit: u64) -> Result<(Value, SystemTime)> {
    let path = path.canonicalize()?;
    ensure!(
        path.starts_with(root),
        "Evidence outside configured directory"
    );
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit,
        "Invalid evidence file"
    );
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Evidence too large");
    Ok((serde_json::from_slice(&bytes)?, meta.modified()?))
}

fn holder<'a>(data: &Value, agents: &'a [Value]) -> Option<&'a str> {
    let recorded: String = data["holder"]["session"]
        .as_str()?
        .trim()
        .chars()
        .take(128)
        .collect();
    let recorded = recorded.strip_prefix("bg-job-").unwrap_or(&recorded);
    let recorded = recorded
        .strip_prefix("session:")
        .unwrap_or(recorded)
        .to_lowercase();
    if recorded.len() < 8 {
        return None;
    }
    let mut matching = agents.iter().filter(|row| {
        let session = row["session"].as_str().unwrap_or_default();
        [
            row["agent_id"].as_str().unwrap_or_default(),
            session.strip_prefix("session:").unwrap_or(session),
        ]
        .into_iter()
        .any(|id| {
            let id = id.to_lowercase();
            id.len() >= 8 && (id.starts_with(&recorded) || recorded.starts_with(&id))
        })
    });
    let id = matching.next()?["id"].as_str()?;
    matching.next().is_none().then_some(id)
}

pub(crate) fn root() -> Result<std::path::PathBuf> {
    let home = host::home()?;
    let path = host::variable("COLLIE_EPIC_ROOT").unwrap_or_else(|| home.join(".agent-teams/runs"));
    let path = path.strip_prefix("~").map(|s| home.join(s)).unwrap_or(path);
    Ok(path.canonicalize().unwrap_or(path))
}

pub(crate) fn issue(key: &str) -> Option<String> {
    static ISSUE: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"^[A-Z][A-Z0-9_]{0,31}-[1-9][0-9]{0,11}$").unwrap()
    });
    let key = key.trim().to_uppercase();
    ISSUE.is_match(&key).then_some(key)
}

/// Project the controller's normalized story evidence through the same
/// dependency model that drives the Epic workspace.
pub(crate) fn flock_graph(run: &Value) -> Result<Value> {
    let raw = model::recorded(run);
    let ranked: Rows = raw
        .iter()
        .map(|(key, story)| {
            (
                key.clone(),
                json!({
                    "rank":story["rank"], "blocks":story["blocks"],
                }),
            )
        })
        .collect();
    Model {
        epic: run["epic"].as_str().context("Missing epic")?.to_owned(),
        repo: None,
        raw,
        pulls: Rows::new(),
        runs: Rows::new(),
        reviews: Rows::new(),
        jira: json!({"stories":ranked,"outside":run["outside"]}),
    }
    .derive()
}

fn natural(key: &str) -> (&str, u64) {
    let (project, number) = key.rsplit_once('-').unwrap_or((key, "0"));
    (project, number.parse().unwrap_or_default())
}
fn strings(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .chain(
            v.as_object()
                .into_iter()
                .flat_map(|m| m.keys().map(String::as_str)),
        )
}
fn label(v: &Value, limit: usize) -> String {
    v.as_str()
        .unwrap_or_default()
        .trim()
        .chars()
        .take(limit)
        .collect()
}

pub(crate) fn held(root: &Path, agents: &[Value], agent: &str) -> Result<Vec<Value>> {
    let records = runs::records(&self::root()?, agents);
    let cache = evidence(root, &root.join("epic-titles.json"), 16 * 1024 * 1024).ok();
    let titles = cache
        .as_ref()
        .and_then(|(v, _)| v.as_array()?.iter().find(|item| item["key"] == "epics"))
        .map(|item| &item["evidence"]);
    Ok(records
        .into_iter()
        .filter(|(_, record)| record.summary["holder"]["agent"] == agent)
        .map(|(key, record)| {
            let title = titles
                .and_then(|t| t[&key].as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| record.summary["title"].as_str().unwrap_or(&key));
            json!({"key":key,"title":title})
        })
        .collect())
}

use crate::{Service, database, projection, snapshot, waits};
use anyhow::Context;
use axum::{extract::Request, http::StatusCode, response::Response};
use cache::{Cache, Source};
use model::{Model, Rows};
use rusqlite::OpenFlags;
use std::sync::Arc;

fn repository(name: &str) -> bool {
    static REPO: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(r"^[A-Za-z0-9][A-Za-z0-9-]{0,99}/[A-Za-z0-9_.-]{1,100}$").unwrap()
    });
    REPO.is_match(name)
}

pub(crate) struct Workspace {
    github: Arc<Cache>,
    tracker: Option<Arc<Cache>>,
    titles: Option<Arc<Cache>>,
    origin: Option<String>,
    config_error: bool,
}

impl Workspace {
    async fn new(state: &Path) -> Self {
        let configured = jira::Jira::configured(state).await;
        let config_error = configured.is_err();
        let jira = configured.ok().flatten().map(Arc::new);
        Self {
            github: Cache::new(state, Source::Github),
            tracker: jira
                .as_ref()
                .map(|j| Cache::new(state, Source::Tracker(j.clone()))),
            titles: jira
                .as_ref()
                .map(|j| Cache::new(state, Source::Titles(j.clone()))),
            origin: jira.map(|j| j.origin.clone()),
            config_error,
        }
    }
    fn list(&self, records: BTreeMap<String, runs::Record>) -> Value {
        let mut keys = records.keys().collect::<Vec<_>>();
        keys.sort_by(|a, b| natural(a).cmp(&natural(b)));
        let titles = if !keys.is_empty()
            && let Some(source) = &self.titles
        {
            source.current(json!("epics"), json!(keys), false).0
        } else {
            Value::Null
        };
        let mut entries = Vec::new();
        for (key, record) in records {
            let mut summary = record.summary;
            if summary["title"] == key {
                let detail = self
                    .tracker
                    .as_ref()
                    .map(|t| t.peek(&key))
                    .unwrap_or_default();
                let title = label(&detail, 512);
                let title = if title.is_empty() {
                    label(&titles[&key], 512)
                } else {
                    title
                };
                if !title.is_empty() {
                    summary["title"] = title.into();
                }
            }
            entries.push(summary);
        }
        entries.sort_by(|a, b| {
            b["updated"]
                .as_i64()
                .cmp(&a["updated"].as_i64())
                .then_with(|| {
                    natural(a["key"].as_str().unwrap()).cmp(&natural(b["key"].as_str().unwrap()))
                })
        });
        json!({"entries":entries})
    }

    async fn detail(
        &self,
        service: &Service,
        root: &Path,
        record: runs::Record,
        force: bool,
    ) -> Result<Value> {
        let mut result = record.summary;
        let key = result["key"].as_str().context("Missing epic")?.to_owned();
        let raw = model::recorded(&record.data);
        let flock = record.data["flock"]
            .as_str()
            .is_some_and(|id| id.starts_with("epic-"));
        if flock { result["flock"]=record.data["flock"].clone(); }
        ensure!(raw.len() <= 500, "An epic can show up to 500 stories.");
        let directory = label(&record.data["repo"], 4096);
        let path = Path::new(&directory);
        let repo = if repository(&directory) {
            Some(directory)
        } else if path.is_absolute() && path.is_dir() {
            waits::reference::origin(path)
                .await
                .filter(|r| repository(r))
        } else {
            None
        };
        let mut pending = false;
        let mut issues = Vec::new();
        if self.config_error {
            issues.push("Use the HTTPS URL of the Jira Cloud site.".into());
        }
        let mut jira = Value::Null;
        if let Some(source) = &self.tracker {
            let (data, warning, running) = source.current(
                json!(key),
                json!([key, raw.keys().collect::<Vec<_>>()]),
                force,
            );
            pending |= running;
            issues.extend(warning);
            jira = data;
        }
        let stories = model::all(&raw, &jira["stories"])?;
        service.registry.schedule(false);
        service.github.schedule(&service.root, false);
        let mut pulls = service.github.snapshot().0.epic();
        let reviews = service.registry.evidence();
        if let Some(repo) = &repo
            && !stories.is_empty()
        {
            let numbers = stories
                .iter()
                .map(|story| {
                    let number = raw
                        .get(story)
                        .and_then(|v| v["pr"]["number"].as_u64())
                        .filter(|n| (1..1 << 31).contains(n));
                    json!([story, number])
                })
                .collect::<Vec<_>>();
            let (data, warning, running) = self.github.current(
                json!([key, repo.to_ascii_lowercase()]),
                json!([repo, numbers]),
                force,
            );
            issues.extend(warning);
            pending |= running;
            for pair in numbers {
                let id = pair[0].as_str().unwrap();
                if data[id].get("requested") == Some(&pair[1]) && data[id].get("pull").is_some() {
                    pulls.insert(id.into(), data[id]["pull"].clone());
                }
            }
        }
        let root = root.to_owned();
        let origin = self.origin.clone();
        tokio::task::spawn_blocking(move || {
            let mut runs = Rows::new();
            for (id, story) in &raw {
                let progress = &story["flockProgress"];
                if flock
                    && let Some(child) = runs::run_id(story)
                    && progress["id"] == child
                {
                    runs.insert(
                        id.to_owned(),
                        json!({
                            "id":child,
                            "slices":progress["slices"].as_u64().unwrap_or_default(),
                            "done":progress["done"].as_u64().unwrap_or_default(),
                            "finished":progress["finished"]==true,
                            "failing":progress["failing"]==true
                        }),
                    );
                } else if let Some(value) = runs::progress(&root, story) {
                    if value["unavailable"] == true {
                        issues.push(format!("{id} run evidence is unavailable"));
                    }
                    runs.insert(id.to_owned(), value);
                }
            }
            let title = label(&jira["title"], 512);
            if !title.is_empty() {
                result["title"] = title.into();
            }

            result["issues"] = json!(issues);
            result["repo"] = json!(repo);
            result["sources_pending"] = pending.into();
            result["tracker_origin"] = json!(origin);
            let model = Model {
                epic: key,
                repo,
                raw,
                runs,
                pulls,
                reviews,
                jira,
            }
            .derive()?;
            result
                .as_object_mut()
                .unwrap()
                .extend(model.as_object().unwrap().clone());
            Ok(result)
        })
        .await?
    }
}

async fn read(
    service: &Service,
    key: Option<String>,
    force: bool,
    source: Option<String>,
) -> Result<Value> {
    if let (Some(key), Some(source)) = (&key, source) {
        let root = service.root.clone();
        let key = issue(key).context("Invalid Epic key")?;
        return tokio::task::spawn_blocking(move || junction::resolve(&root, &key, &source, None))
            .await?;
    }
    let state = service.root.clone();
    let (root,mut records)=tokio::task::spawn_blocking(move||{
        let db=database::open(&state,OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        database::check(&db)?;
        let agents=projection::rows(&db,"SELECT id,agent_id,session,block,title,provider FROM agent_sessions WHERE archived_at IS NULL",[])?;
        let root=root()?;
        let records=runs::records(&root,&agents);
        Ok::<_,anyhow::Error>((root,records))
    }).await??;
    let workspace = service
        .epics
        .get_or_init(|| Workspace::new(&service.root))
        .await;
    if let Some(raw) = key {
        let id = issue(&raw).context("Select a valid epic key.")?;
        let record = records
            .remove(&id)
            .with_context(|| format!("{id} is no longer in the current runs list."))?;
        let model = workspace.detail(service, &root, record, force).await?;
        if let Some(source) = model["flock"].as_str().map(str::to_owned) {
            let root = service.root.clone();
            let original = model.clone();
            return Ok(tokio::task::spawn_blocking(move || {
                junction::resolve(&root, &id, &source, Some(model))
            })
            .await?
            .unwrap_or(original));
        }
        Ok(model)
    } else {
        Ok(workspace.list(records))
    }
}

pub(crate) async fn get(service: &Service, request: Request) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let uri = request.uri().clone();
    let arg = |name: &str| {
        url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .find(|(k, v)| k == name && !v.is_empty())
            .map(|(_, v)| v.into_owned())
    };
    let force = arg("force").as_deref() == Some("1");
    let key = request
        .uri()
        .path()
        .ends_with("/detail")
        .then(|| arg("key").unwrap_or_default());
    let value = match read(service, key, force, arg("source")).await {
        Ok(data) => data,
        Err(error) => return Ok(snapshot::error(StatusCode::CONFLICT, &error.to_string())),
    };
    let headers = request.headers().clone();
    tokio::task::spawn_blocking(move || {
        let representation = if force {
            snapshot::Representation::Legacy
        } else {
            snapshot::Representation::Conditional
        };
        snapshot::response(serde_json::to_vec(&value)?, &headers, representation)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

// Observe only when an Epic workspace is open. Never start a tracker
// request to probe for changes. A completed cache write invalidates views.
pub(crate) async fn revision(service: &Service, reader: Arc<database::Reader>) -> Result<String> {
    use sha2::{Digest, Sha256};
    let marker = (service.github.revision(), service.registry.local_revision());
    let state = service.root.clone();
    tokio::task::spawn_blocking(move||{
        let agents=reader.with(&state,|db|{
            database::check(db)?;
            projection::rows(db,"SELECT id,agent_id,session,block,title,provider FROM agent_sessions WHERE archived_at IS NULL ORDER BY id",[])
        })?;
        let mut hash=Sha256::new();
        hash.update(serde_json::to_vec(&marker)?);
        let directory=root()?;
        for record in runs::records(&directory,&agents).into_values(){
            hash.update(serde_json::to_vec(&record.summary)?);
            hash.update(serde_json::to_vec(&record.data.as_ref())?);
            for story in record.data["stories"].as_object().into_iter().flat_map(|v|v.values()).take(500){
                if let Some(id)=runs::run_id(story){
                    for relative in ["gate/ledger.json","out/plan.md","out/report.md"]{
                        let path=directory.join(id).join(relative);
                        if let Ok(actual)=path.canonicalize()&&actual.starts_with(&directory){
                            crate::workspace::stamp(&mut hash,&actual)?;
                        }else{hash.update([0]);}
                    }
                }
            }
        }
        for name in ["epic-jira.json","epic-titles.json","epic-github.json"]{
            crate::workspace::stamp(&mut hash,&state.join(name))?;
        }
        Ok(format!("{:x}",hash.finalize()))
    }).await?
}

pub(crate) fn inspect(db: &rusqlite::Connection, key: &str) -> Result<Value> {
    let agents = projection::rows(
        db,
        "SELECT id,agent_id,session,block,title,provider FROM agent_sessions WHERE archived_at IS NULL",
        [],
    )?;
    let record = runs::records(&root()?, &agents)
        .remove(key)
        .context("Unknown epic")?;
    Ok(
        json!({"summary":record.summary,"stories":model::recorded(&record.data),"trail":record.data["flock"]}),
    )
}
