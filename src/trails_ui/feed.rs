use super::*;
use collie::hq::Worker;
use std::sync::mpsc::TryRecvError;

#[derive(Default)]
pub(super) struct Read {
    pending: Option<Pending<V>>,
    next: Option<Instant>,
    pub error: Option<String>,
}
impl Read {
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
    fn tick(&mut self, w: &Worker, host: &str, delay: u64, query: impl FnOnce() -> V) -> Option<V> {
        let now = Instant::now();
        if self.pending.is_some() {
            return self.receive(delay);
        }
        if self.next.is_none_or(|next| now >= next) {
            match w.workflow(host, query()) {
                Ok(rx) => self.pending = Some(rx),
                Err(e) => {
                    self.next = Some(now + Duration::from_secs(6));
                    self.error = Some(e.to_string());
                    return Some(V::Null);
                }
            }
        }
        None
    }
    fn receive(&mut self, delay: u64) -> Option<V> {
        let now = Instant::now();
        let rx = self.pending.as_ref()?;
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("Host disconnected".to_owned()),
            Ok(result) => result,
        };
        self.pending = None;
        self.next = Some(now + Duration::from_secs(if result.is_err() { 6 } else { delay }));
        Some(match result {
            Ok(v) => {
                self.error = None;
                v
            }
            Err(e) => {
                self.error = Some(e);
                V::Null
            }
        })
    }
}
#[derive(Default)]
pub(super) struct Feed {
    pub read: Read,
    pub runs: Vec<Run>,
    pub pages: Vec<i64>,
    pub older: Option<i64>,
    stream: Option<String>,
}
fn hosts(s: &State, w: &Worker) -> Vec<String> {
    let mut hosts = crate::servers::list(s)
        .into_iter()
        .filter(|h| h.enabled && h.hq)
        .map(|h| h.id)
        .collect::<Vec<_>>();
    if hosts.is_empty() {
        hosts.push(w.primary_server().to_owned());
    }
    hosts.retain(|h| w.supports_workflows(h) || w.supports_trails(h) || w.supports_flock(h));
    hosts
}
pub(crate) fn available(s: &State) -> bool {
    s.hq_worker
        .as_ref()
        .is_some_and(|w| w.supports_workflows(w.primary_server()) || !hosts(s, w).is_empty())
}
impl Trails {
    pub(super) fn search(&mut self) {
        self.feeds.clear();
        self.search_at = None;
    }
    pub(super) fn sorted(&self) -> Vec<(&str, &Run)> {
        let mut rows = self
            .feeds
            .iter()
            .filter(|(h, _)| self.host.as_ref().is_none_or(|host| host == *h))
            .flat_map(|(host, f)| f.runs.iter().map(move |r| (host.as_str(), r)))
            .collect::<Vec<_>>();
        rows.sort_by_key(|(_, r)| (r.group(), std::cmp::Reverse(r.updated)));
        rows
    }
    fn lists(&mut self, w: &Worker, hosts: &[String]) -> bool {
        let mut changed = false;
        self.feeds.retain(|h, _| hosts.contains(h));
        for host in hosts {
            let f = self.feeds.entry(host.clone()).or_default();
            let modern = w.supports_trails(host);
            // Keep the host available in the picker without sending it another
            // host's repository, search text or profile.
            if self.host.as_ref().is_some_and(|selected| selected != host) {
                continue;
            }
            let response = f.read.tick(w, host, 4, || {
                let mut q = json!({
                    "action":if modern{"trails_list"}else{"search"},
                    "query":self.query.text.trim(),
                    "filter":self.state,
                    "before":f.pages.last()
                });
                if modern {
                    q["repo"] = json!(self.repo.text.trim());
                    q["profile"] = json!(self.profile.text.trim());
                    q["kind"] = json!(self.kind);
                } else {
                    q["flock"] = json!(w.supports_flock(host));
                    if self.state == "active" {
                        q["filter"] = json!("");
                    }
                }
                q
            });
            let Some(v) = response else { continue };
            changed = true;
            let Some(items) = v[if modern { "runs" } else { "matches" }].as_array() else {
                f.runs.clear();
                continue;
            };
            let stream = v["stream"].as_str().map(str::to_owned);
            if f.stream.is_some() && f.stream != stream {
                f.pages.clear();
                f.read = Default::default();
                if self
                    .location
                    .address
                    .as_ref()
                    .is_some_and(|a| &a.host == host)
                {
                    self.location.pages.clear();
                    self.location.node = None;
                    self.highlights.clear();
                    self.trace = None;
                    self.detail = Default::default();
                    self.evidence = Default::default();
                    self.body = None;
                }
            }
            f.stream = stream;
            f.older = v["next"].as_i64();
            f.runs = items
                .iter()
                .filter_map(Run::read)
                .filter(|r| {
                    modern
                        || ((self.kind.is_empty() || r.kind == self.kind)
                            && (self.state != "active" || r.group() == 1)
                            && (self.repo.text.trim().is_empty()
                                || r.repo == self.repo.text.trim())
                            && (self.profile.text.trim().is_empty()
                                || r.profile == self.profile.text.trim()))
                })
                .collect();
        }
        if self.location.address.is_none()
            && let Some((host, r)) = self.sorted().first()
        {
            self.location.address = Some(Address {
                host: host.to_string(),
                id: r.id.clone(),
            });
            changed = true;
        }
        changed
    }
    fn inspect(&mut self, w: &Worker, a: &Address, tx: &mut Tx) -> bool {
        let modern = w.supports_trails(&a.host);
        if self.trace.is_some()
            && !self.location.pages.is_empty()
            && self.detail.next.is_some()
            && self.detail.error.is_none()
        {
            return false;
        }
        let interval = if self.trace.as_ref().is_some_and(|t| t.run.group() == 2) {
            8
        } else {
            1
        };
        let response = self.detail.tick(w, &a.host, interval, || {
            if modern {
                json!({
                    "action":"trails_inspect",
                    "id":a.id,
                    "before":self.location.pages.last(),
                    "since":self.trace.as_ref().and_then(|t|t.cursor.as_ref())
                })
            } else {
                let action = if a.id.starts_with("feature-") {
                    "feature_inspect"
                } else if a.id.starts_with("epic-") {
                    "epic_inspect"
                } else {
                    "inspect"
                };
                json!({"action":action,"id":a.id})
            }
        });
        let Some(v) = response else { return false };
        if v["unchanged"] == true {
            return false;
        }
        let trace = if modern {
            Trace::read(&v)
        } else {
            Trace::snapshot(&v)
        };
        let Some(trace) = trace.filter(|t| t.run.id == a.id) else {
            self.trace = None;
            self.detail
                .error
                .get_or_insert_with(|| "This run is unavailable on this host.".into());
            self.body = None;
            self.highlights.clear();
            self.evidence = Default::default();
            return true;
        };
        if !self.paused
            && let Some(node) = trace.focus()
            && self.focus().is_none_or(|old| old.key != node.key)
        {
            tx.scroll_center_in_instant("trail-graph", format!("trail-node-{}", node.key));
        }
        self.trace = Some(trace);
        true
    }
}
pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !s.trails.open {
        return false;
    }
    let w = s.hq_worker.as_ref();
    let hosts = w.map(|w| hosts(s, w)).unwrap_or_default();
    let t = &mut s.trails;
    let mut changed = false;
    if t.location.panned.replace(false) && !t.paused && t.trace.is_some() {
        t.paused = true;
        changed = true;
    }
    if s.snapshot.connection_epoch != t.epoch {
        t.epoch = s.snapshot.connection_epoch;
        t.feeds.clear();
        let location = std::mem::take(&mut t.location);
        t.load(location);
        changed = true;
    }
    if t.search_at.is_some_and(|at| Instant::now() >= at) {
        t.search();
        changed = true;
    }
    if let Some(w) = w {
        changed |= t.lists(w, &hosts);
    } else {
        t.feeds.clear();
        t.waiting = 0;
    }
    if let Some(a) = t.location.address.clone() {
        if let Some(w) = w.filter(|_| hosts.contains(&a.host)) {
            if t.detail.error.as_deref() == Some("Host unavailable") {
                t.detail = Default::default();
            }
            changed |= t.inspect(w, &a, tx);
            if t.body.is_none()
                && t.evidence.pending.is_some()
                && let Some(v) = t.evidence.receive(0)
            {
                if v["id"] == a.id && t.location.node.as_deref() == v["key"].as_str() {
                    t.highlights = v["text"]
                        .as_str()
                        .map(inspector::highlights)
                        .unwrap_or_default();
                    t.body = v["text"].as_str().map(|text| {
                        if v["truncated"] == true {
                            format!("{text}\n… Evidence truncated")
                        } else {
                            text.into()
                        }
                    });
                }
                changed = true;
            }
            if let Some(trace) = &t.trace
                && (!t.compact.get() || t.location.pane != Pane::Runs)
            {
                s.flow_watch
                    .seen(&a.host, &json!({"id":a.id,"revision":trace.run.revision}));
            }
        } else if t.detail.error.as_deref() != Some("Host unavailable") {
            let location = std::mem::take(&mut t.location);
            t.load(location);
            t.detail.error = Some("Host unavailable".into());
            changed = true;
        }
    }
    let busy = t.detail.pending.is_some()
        || t.evidence.pending.is_some()
        || t.feeds.values().any(|f| f.read.pending.is_some());
    tx.wake_after(Duration::from_millis(if busy {
        80
    } else if t.search_at.is_some() {
        160
    } else {
        500
    }));
    changed
}
pub(super) fn evidence(s: &mut State, tx: &mut Tx) {
    let t = &mut s.trails;
    let Some(key) = t.focus().map(|n| n.key.clone()) else {
        return;
    };
    t.reset_node(Some(key.clone()));
    t.paused = true;
    if let (Some(w), Some(a)) = (&s.hq_worker, &t.location.address) {
        t.evidence.tick(
            w,
            &a.host,
            0,
            || json!({"action":"trails_evidence","id":a.id,"key":key}),
        );
        tx.wake_after(Duration::from_millis(80));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_ids_and_slow_responses_stay_on_their_hosts() {
        let mut t = Trails::default();
        let address = |host: &str| Address {
            host: host.into(),
            id: "same".into(),
        };
        for (h, status) in [("a", "complete"), ("b", "waiting")] {
            t.feeds.entry(h.into()).or_default().runs.push(Run {
                id: "same".into(),
                state: status.into(),
                ..Default::default()
            });
        }
        assert_eq!(t.sorted()[0].0, "b");
        t.select(address("a"), false);
        let (details, rx) = std::sync::mpsc::channel();
        t.detail.pending = Some(rx);
        let (evidence, rx) = std::sync::mpsc::channel();
        t.evidence.pending = Some(rx);
        t.select(address("b"), false);
        assert!(details.send(Ok(json!({"id":"same"}))).is_err());
        assert!(evidence.send(Ok(json!({"id":"same"}))).is_err());
        t.host = Some("a".into());
        assert_eq!(t.sorted().len(), 1);
        assert_eq!(t.sorted()[0].0, "a");
        assert_eq!(t.location.address, Some(address("b")));
    }

    #[test]
    fn parent_address_page_and_attempt_survive_resume_without_evidence() {
        let mut t = Trails::default();
        let parent = Address {
            host: "lab".into(),
            id: "epic-1".into(),
        };
        t.select(parent.clone(), false);
        t.location.pages.push(123);
        t.reset_node(Some("story-1".into()));
        t.body = Some("private output".into());
        t.select(
            Address {
                host: "lab".into(),
                id: "feature-1".into(),
            },
            true,
        );
        assert!(t.body.is_none());
        let saved = serde_json::to_string(&t.history).unwrap();
        assert!(!saved.contains("private"));
        let mut stack: Vec<Location> = serde_json::from_str(&saved).unwrap();
        t.load(stack.pop().unwrap());
        assert_eq!(t.location.address, Some(parent));
        assert_eq!(t.location.pages, [123]);
        assert_eq!(t.location.node.as_deref(), Some("story-1"));
        assert!(t.paused);
    }
}
