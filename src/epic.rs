//! The read-only Epic client keeps run discovery and detail off the UI thread.
use std::{
    collections::BTreeMap,
    sync::{Arc, mpsc},
};

use anyhow::{Context, Result};
use serde::{Deserialize, de::DeserializeOwned};

use crate::{
    backend::Target,
    server_api::{Client, Provider, SnapshotValidator, decode},
};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Index {
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub title: String,
    pub holder: Option<Holder>,
    pub updated: u64,
    pub total: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Holder {
    pub agent: Option<String>,
    #[serde(flatten)]
    pub target: Target,
    pub title: String,
    pub provider: Provider,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Done,
    Pr,
    Built,
    Building,
    Stuck,
    You,
    Jira,
    Ready,
    Blocked,
}

impl Status {
    pub const ALL: [Self; 9] = [
        Self::Done,
        Self::Pr,
        Self::Built,
        Self::Building,
        Self::Stuck,
        Self::You,
        Self::Jira,
        Self::Ready,
        Self::Blocked,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Done => "Done",
            Self::Pr => "PR open",
            Self::Built => "Built",
            Self::Building => "Building",
            Self::Stuck => "Stuck",
            Self::You => "Needs you",
            Self::Jira => "In progress",
            Self::Ready => "Ready",
            Self::Blocked => "Blocked",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Model {
    pub flock: Option<String>,
    #[serde(default, rename = "newStories")]
    pub new_stories: usize,
    #[serde(flatten)]
    pub entry: Entry,
    pub repo: Option<String>,
    pub stories: BTreeMap<String, Story>,
    #[serde(default)]
    pub actions: Vec<String>,
    pub waves: Vec<Vec<String>>,
    pub edges: Vec<Edge>,
    pub outside: Vec<Outside>,
    pub counts: BTreeMap<Status, usize>,
    pub cycle: bool,
    pub issues: Vec<String>,
    #[serde(default)]
    pub sources_pending: bool,
    pub tracker_origin: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Story {
    pub key: String,
    pub title: String,
    pub status: Status,
    pub words: String,
    pub evidence_problem: Option<bool>,
    pub label: Option<String>,
    pub tracker_status: String,
    pub blockers: Vec<String>,
    pub blocks: Vec<String>,
    pub stacked_on: Vec<String>,
    pub pr_key: Option<String>,
    pub pr: Option<Pull>,
    pub run: Option<Run>,
    #[serde(default)]
    pub trails: Vec<Option<String>>,
    pub current_trail: Option<usize>,
    pub review_slug: Option<String>,
    pub review: Option<LocalReview>,
    pub needs: String,
    #[serde(default)]
    pub follow_up: bool,
    #[serde(default)]
    pub stackable: bool,
    pub slack: Option<usize>,
    pub unblocks: Option<usize>,
    pub tracked: bool,
}

impl Story {
    pub fn local_review_target(&self) -> Option<(String, Option<crate::review::PinnedRange>)> {
        let review = self
            .review
            .as_ref()
            .filter(|review| review.health == "current")?;
        let slug = review.slug.as_deref().or(self.review_slug.as_deref())?;
        let hex = slug.strip_prefix("local:")?;
        (hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()))
        .then(|| (slug.to_owned(), review.pinned_range.clone()))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub decision: String,
    pub draft: bool,
    pub checks: Option<String>,
    pub mergeable: Option<String>,
    pub merge_state: Option<String>,
    pub base: Option<String>,
    pub added: Option<u64>,
    pub removed: Option<u64>,
    pub file_count: Option<usize>,
    pub unresolved: Option<usize>,
    pub unresolved_partial: Option<bool>,
    #[serde(default)]
    pub changed: Vec<ChangedFile>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub added: u64,
    pub removed: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Run {
    pub id: String,
    pub slices: usize,
    pub done: usize,
    pub failing: bool,
    pub finished: bool,
    #[serde(default)]
    pub unavailable: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct LocalReview {
    pub slug: Option<String>,
    pub status: String,
    pub health: String,
    pub pinned_range: Option<crate::review::PinnedRange>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Edge {
    pub source: String,
    pub target: String,
    pub stacked: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Outside {
    pub key: String,
    pub title: String,
    pub status: String,
    pub done: bool,
}

struct Read {
    source: Option<String>,
    request: u64,
    key: String,
    force: bool,
}

pub enum Update {
    Index(Result<Arc<Index>, String>),
    Detail {
        request: u64,
        key: String,
        result: Result<Arc<Model>, String>,
    },
}

pub struct Worker {
    client: Client,
    wake: Arc<dyn Fn() + Send + Sync>,
    watch: Option<crate::server_api::workspaces::Subscription>,
    list: mpsc::SyncSender<()>,
    detail: mpsc::Sender<Read>,
    updates: mpsc::Receiver<Update>,
}

impl Entry {
    fn qualify_holder(&mut self, client: &Client) {
        if let Some(holder) = &mut self.holder {
            holder.target = client.qualify_target(holder.target.clone());
            if let Some(agent) = &mut holder.agent {
                *agent = crate::server_id::qualify(&client.server, agent);
            }
        }
    }
}

impl Worker {
    pub fn server(&self)->&str { &self.client.server }
    pub(crate) fn start(client: Client, wake: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let (list, list_reads) = mpsc::sync_channel(1);
        let (detail, detail_reads) = mpsc::channel::<Read>();
        let (send, updates) = mpsc::channel();
        let index_client = client.clone();
        let index_send = send.clone();
        let wake = Arc::new(wake);
        let index_wake = wake.clone();
        let event_wake = wake.clone();
        let event_client = client.clone();
        std::thread::Builder::new()
            .name("epic-index-client".into())
            .spawn(move || {
                let mut cache = SnapshotCache::new();
                while list_reads.recv().is_ok() {
                    let result = cache
                        .read(
                            &index_client,
                            "/v1/epics",
                            None,
                            None,
                            false,
                            |index: &mut Index| {
                                for entry in &mut index.entries {
                                    entry.qualify_holder(&index_client);
                                }
                            },
                        )
                        .map_err(|error| error.to_string());
                    if index_send.send(Update::Index(result)).is_err() {
                        break;
                    }
                    index_wake();
                }
            })?;
        std::thread::Builder::new()
            .name("epic-detail-client".into())
            .spawn(move || {
                let mut cache = SnapshotCache::new();
                while let Ok(mut desired) = detail_reads.recv() {
                    for next in detail_reads.try_iter() {
                        desired = next;
                    }
                    let result = cache
                        .read(
                            &client,
                            "/v1/epics/detail",
                            Some(&desired.key),
                            desired.source.as_deref(),
                            desired.force,
                            |model: &mut Model| model.entry.qualify_holder(&client),
                        )
                        .and_then(|model| {
                            anyhow::ensure!(
                                model.entry.key == desired.key
                                    && (desired.source.is_none() || desired.source == model.flock),
                                "Requested Epic execution is unavailable"
                            );
                            Ok(model)
                        })
                        .map_err(|error| error.to_string());
                    if send
                        .send(Update::Detail {
                            request: desired.request,
                            key: desired.key,
                            result,
                        })
                        .is_err()
                    {
                        break;
                    }
                    wake();
                }
            })?;
        Ok(Self {
            client: event_client,
            wake: event_wake,
            watch: None,
            list,
            detail,
            updates,
        })
    }

    // Scope subscriptions to the visible graph. Preserve a notification
    // during an in-flight read so the next index refresh also fetches detail.
    pub fn watch(&mut self, active: bool, pending: bool) -> bool {
        if !active {
            self.watch = None;
            return false;
        }
        let watch = self.watch.get_or_insert_with(|| {
            let wake = self.wake.clone();
            self.client.watch_callback(collie_protocol::Workspace::Epic, move || wake())
        });
        !pending && watch.take_change()
    }

    pub fn delay(&self, cadence: std::time::Duration, healthy: bool) -> std::time::Duration {
        self.watch.as_ref().map_or(cadence, |watch| watch.delay(cadence, healthy))
    }

    pub fn list(&self) -> Result<()> {
        match self.list.try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(())) => Ok(()),
            Err(error) => Err(anyhow::anyhow!("Epic discovery stopped: {error}")),
        }
    }

    pub fn detail(&self, request: u64, key: String, force: bool) -> Result<()> {
        self.detail_at(request, key, None, force)
    }

    pub fn detail_at(
        &self,
        request: u64,
        key: String,
        source: Option<String>,
        force: bool,
    ) -> Result<()> {
        self.detail
            .send(Read {
                source,
                request,
                key,
                force,
            })
            .context("Epic detail reader stopped")
    }

    pub fn updates(&self) -> impl Iterator<Item = Update> + '_ {
        self.updates.try_iter()
    }
}

// A newer UI selection can discard an in-flight response. Keep the last
// decoded value with its validator so even a 304 can complete the next
// request with its own request id, without copying a potentially large graph.
struct SnapshotCache<T> {
    key: Option<String>,
    validator: SnapshotValidator,
    last: Option<Arc<T>>,
}

impl<T: DeserializeOwned> SnapshotCache<T> {
    fn new() -> Self {
        Self {
            key: None,
            validator: SnapshotValidator::default(),
            last: None,
        }
    }

    fn read(
        &mut self,
        client: &Client,
        path: &str,
        key: Option<&str>,
        source: Option<&str>,
        force: bool,
        qualify: impl FnOnce(&mut T),
    ) -> Result<Arc<T>> {
        let identity = key.map(|k| format!("{k}/{}", source.unwrap_or_default()));
        if force || identity != self.key {
            self.key = identity;
            self.validator.reset();
            self.last = None;
        }
        let mut request = client.workspace_request(path);
        if let Some(key) = key {
            request = request.query("key", key);
        }
        if let Some(id) = source {
            request = request.query("source", id);
        }
        if force {
            request = request.query("force", "1");
        }
        let result = self.validator.read(request, |response| {
            if response.status() == ureq::http::StatusCode::NOT_FOUND {
                anyhow::bail!("Epic view requires an updated Collie Server on the Rex host.");
            }
            decode(response, 8 * 1024 * 1024)
        })?;
        if let Some(mut value) = result {
            qualify(&mut value);
            self.last = Some(Arc::new(value));
        }
        self.last.clone().context("Missing Epic response")
    }
}
