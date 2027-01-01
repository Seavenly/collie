use super::*;
use collie::server_api::Worker;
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
    pub(super) fn initial_load(&self) -> bool {
        self.loading() && self.next.is_none()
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
// Never keep a disconnected host's run data or response channels. Retain
// only the information needed to validate its cursors before resuming.
pub(super) struct Suspended {
    stream: String,
    pages: Vec<i64>,
    pub probe: Read,
    changed: bool,
    source: Option<collie::server_api::usage::Source>,
}

#[derive(Default)]
pub(super) struct Feed {
    source: Option<collie::server_api::usage::Source>,
    pub read: Read,
    pub runs: Vec<Run>,
    pub pages: Vec<i64>,
    pub older: Option<i64>,
    focus_page: bool,
    pub(super) stream: Option<String>,
    pub(super) changed: bool,
}
impl Feed {
    fn replace_page(&mut self, runs: Vec<Run>, older: Option<i64>) -> bool {
        if self.older == older && self.runs == runs {
            return false;
        }
        self.older = older;
        self.runs = runs;
        true
    }

    pub(super) fn page(&mut self, older: bool, keyboard: bool) -> bool {
        if older {
            let Some(next) = self.older.take() else {
                return false;
            };
            self.pages.push(next);
        } else if self.pages.pop().is_none() {
            return false;
        }
        self.older = None;
        self.runs.clear();
        self.read = Read::default();
        self.focus_page = keyboard;
        true
    }
}
fn hosts(s: &State, w: &Worker) -> Vec<String> {
    let mut hosts = crate::servers::list(s)
        .into_iter()
        .filter(|h| h.enabled && h.workspace_enabled)
        .map(|h| h.id)
        .collect::<Vec<_>>();
    if hosts.is_empty() {
        hosts.push(w.primary_server().to_owned());
    }
    hosts.retain(|h| w.supports_workflows(h) || w.supports_trails(h) || w.supports_flock(h));
    hosts
}
pub(crate) fn available(s: &State) -> bool {
    s.server_worker
        .as_ref()
        .is_some_and(|w| w.supports_workflows(w.primary_server()) || !hosts(s, w).is_empty())
}
impl Trails {
    pub(super) fn clear_search(&mut self) {
        self.query = Default::default();
        self.clear_filters();
    }

    pub(super) fn clear_filters(&mut self) {
        self.repo = Default::default();
        self.profile = Default::default();
        self.state.clear();
        self.kind.clear();
        self.filters = false;
        self.search();
    }

    pub(super) fn search(&mut self) {
        for saved in self.suspended.values_mut() {
            saved.pages.clear();
        }
        for feed in self.feeds.values_mut() {
            feed.runs.clear();
            feed.read = Read::default();
            feed.older = None;
            feed.pages.clear();
            feed.focus_page = false;
        }
        self.search_at = None;
    }
    pub(super) fn flat(&self) -> bool {
        !self.query.text.is_empty()
            || !self.kind.is_empty()
            || !self.state.is_empty()
            || !self.repo.text.is_empty()
            || !self.profile.text.is_empty()
    }

    // Keep decisions and failures independently reachable. Completed work can
    // fold into an active owner even when its natural group would be Recent.
    pub(super) fn ancestors<'a>(&'a self, host: &str, run: &'a Run) -> Vec<&'a Run> {
        let mut chain = vec![run];
        if self.flat() {
            return chain;
        }
        let Some(feed) = self.feeds.get(host) else {
            return chain;
        };
        let mut current = run;
        while chain.len() < 8 && !current.parent.is_empty() {
            let Some(owner) = feed.runs.iter().find(|r| r.id == current.parent) else {
                break;
            };
            if chain.iter().any(|r| r.id == owner.id)
                || (owner.group() != current.group() && current.state != "complete")
            {
                break;
            }
            chain.push(owner);
            current = owner;
        }
        chain
    }
    pub(super) fn sorted(&self) -> Vec<(&str, &Run)> {
        let mut rows = self
            .feeds
            .iter()
            .filter(|(h, _)| self.scope.includes(h))
            .flat_map(|(host, f)| f.runs.iter().map(move |r| (host.as_str(), r)))
            .collect::<Vec<_>>();
        rows.sort_by_key(|(_, r)| (r.group(), std::cmp::Reverse(r.updated)));
        // Search and filtered results always expose matches individually.
        if self.flat() {
            return rows;
        }
        let index: BTreeMap<_, _> = rows
            .iter()
            .enumerate()
            .map(|(i, (h, r))| ((*h, r.id.as_str()), i))
            .collect();
        let path = |host: &str, run: &Run| {
            self.ancestors(host, run)
                .iter()
                .rev()
                .map(|r| index[&(host, r.id.as_str())])
                .collect::<Vec<_>>()
        };
        let mut ordered = rows
            .iter()
            .map(|&(h, r)| (path(h, r), h, r))
            .collect::<Vec<_>>();
        // A focused grandchild keeps its owning path visible even when
        // intermediate completed runs would normally fold.
        let selected = self.location.address.as_ref().and_then(|a| {
            ordered
                .iter()
                .find(|(_, h, r)| *h == a.host && r.id == a.id)
                .map(|(path, _, _)| path.clone())
        });
        ordered.retain(|(order, h, r)| {
            r.state != "complete"
                || r.needs_review
                || order.len() == 1
                || selected
                    .as_ref()
                    .is_some_and(|path| path.starts_with(order))
                || order[..order.len() - 1].iter().all(|&i| {
                    self.expanded_runs
                        .contains(&(h.to_string(), rows[i].1.id.clone()))
                })
        });
        ordered.sort_by(|a, b| a.0.cmp(&b.0));
        ordered.into_iter().map(|(_, h, r)| (h, r)).collect()
    }
    fn forget_history(&mut self, host: &str) {
        self.expanded_runs.retain(|(h, _)| h != host);
        for frame in &mut self.visits {
            if let Some(v) = frame {
                if v.epic.host == host {
                    *frame = None;
                    continue;
                }
                if v.location.address.as_ref().is_some_and(|a| a.host == host) {
                    v.location = Location::default();
                }
                if v.scope.host() == Some(host) {
                    v.scope = Scope::Initial;
                }
                v.pages.remove(host);
                v.expanded_runs.retain(|(h, _)| h != host);
                v.history
                    .retain(|loc| loc.address.as_ref().is_none_or(|a| a.host != host));
            }
        }
        self.history
            .retain(|location| location.address.as_ref().is_none_or(|a| a.host != host));
        if self
            .location
            .address
            .as_ref()
            .is_some_and(|a| a.host == host)
        {
            self.load(Location {
                pane: self.location.pane,
                ..Location::default()
            });
            self.technical = false;
        }
    }

    pub(crate) fn history_stream(&self, host: &str) -> Option<&str> {
        self.feeds.get(host).and_then(|f| f.stream.as_deref())
    }

    fn history_changed(&mut self, host: &str) {
        if self
            .location
            .address
            .as_ref()
            .is_some_and(|a| a.host == host)
        {
            self.choose_run = true;
            self.hide_runs = false;
            self.location.pane = Pane::Runs;
        }
        self.forget_history(host);
    }

    pub(super) fn resume_search(&mut self, worker: &Worker, host: &str, stream: Option<&str>) {
        if let Some(feed) = self.feeds.get_mut(host)
            && feed.changed
            && feed.stream.as_deref() == stream
            && feed
                .source
                .as_ref()
                .is_some_and(|source| source.current(worker, host))
        {
            feed.changed = false;
            feed.focus_page = true;
            self.choose_run = true;
        }
    }

    // A server can replace its database without replacing its connection.
    // Any reply can be the first to reveal the change. Discard that reply
    // along with old cursors and in-flight reads before fetching page one.
    fn accept_stream(&mut self, host: &str, reply: &V) -> bool {
        let Some(stream) = reply["stream"].as_str() else {
            return true;
        };
        let Some(feed) = self.feeds.get_mut(host) else {
            return false;
        };
        if let Some(previous) = &feed.stream {
            if previous == stream {
                return true;
            }
            *feed = Feed {
                source: feed.source.take(),
                stream: Some(stream.into()),
                changed: true,
                ..Default::default()
            };
            self.history_changed(host);
            return false;
        }
        feed.stream = Some(stream.into());
        true
    }

    fn reconcile_hosts(
        &mut self,
        worker: Option<&Worker>,
        hosts: &mut Vec<String>,
        epoch: u64,
    ) -> bool {
        let reconnect = self.epoch != epoch;
        self.epoch = epoch;
        let mut changed = reconnect;
        let stale: Vec<_> = self
            .feeds
            .iter()
            .filter(|(host, feed)| {
                reconnect
                    || !hosts.contains(host)
                    || feed
                        .source
                        .as_ref()
                        .is_some_and(|source| !worker.is_some_and(|w| source.current(w, host)))
            })
            .map(|(host, _)| host.clone())
            .collect();
        for host in stale {
            changed = true;
            let f = self.feeds.remove(&host).unwrap();
            if let Some(stream) = f.stream {
                self.suspended.insert(
                    host.clone(),
                    Suspended {
                        stream,
                        changed: f.changed,
                        pages: f.pages,
                        probe: Read::default(),
                        source: None,
                    },
                );
                if self
                    .location
                    .address
                    .as_ref()
                    .is_some_and(|a| a.host == host)
                {
                    self.trace = None;
                    self.body = None;
                    self.detail = Read::default();
                    self.evidence = Read::default();
                }
            } else {
                self.forget_history(&host);
            }
        }
        for (host, saved) in &mut self.suspended {
            if reconnect
                || !hosts.contains(host)
                || saved
                    .source
                    .as_ref()
                    .is_some_and(|source| !worker.is_some_and(|w| source.current(w, host)))
            {
                changed |= saved.probe.loading() || saved.probe.error.is_some();
                saved.probe = Read::default();
                saved.source = None;
            }
        }
        let Some(worker) = worker else { return changed };
        hosts.retain(|host| {
            let Some(saved) = self.suspended.get_mut(host) else {
                return true;
            };
            // Verify identity before sending a previous repository, step or search.
            if saved.source.is_none() {
                saved.source = worker.usage_source(host);
            }
            let loading = saved.probe.loading();
            let Some(reply) = saved
                .probe
                .tick(worker, host, 4, || json!({"action":"events"}))
            else {
                changed |= saved.probe.loading() != loading;
                return false;
            };
            changed = true;
            if reply.is_null() {
                return false;
            }
            let saved = self.suspended.remove(host).unwrap();
            let same = reply["stream"] == saved.stream;
            self.feeds.insert(
                host.clone(),
                Feed {
                    source: saved.source,
                    stream: reply["stream"].as_str().map(str::to_owned),
                    pages: if same { saved.pages } else { Vec::new() },
                    changed: saved.changed || !same,
                    ..Default::default()
                },
            );
            if !same {
                self.history_changed(host);
            }
            true
        });
        changed
    }

    // Polling a live host need not redraw a static map. Tick only the
    // clocks on visible panes, independently of identical host replies.
    fn tick_labels(&mut self, now: u64) -> bool {
        let last = std::mem::replace(&mut self.last_tick, now);
        if last == now {
            return false;
        }
        let minute_changed = |start: i64| {
            start > 0
                && now.saturating_sub(start as u64) / 60 != last.saturating_sub(start as u64) / 60
        };
        let timed = |start: i64| {
            start > 0
                && start as u64 <= now
                && (now - (start as u64) < 3600 || minute_changed(start))
        };
        if self.visible(Pane::Runs)
            && self.feeds.iter().any(|(host, f)| {
                self.scope.includes(host)
                    && f.runs.iter().any(|r| {
                        if r.group() == 1 {
                            timed(r.created)
                        } else {
                            minute_changed(r.updated)
                        }
                    })
            })
        {
            return true;
        }
        let active =
            |n: &Node| n.state == "running" && n.finished.is_none() && n.started.is_some_and(timed);
        if self.visible(Pane::Execution) {
            self.trace
                .as_ref()
                .is_some_and(|trace| trace.nodes.iter().any(active))
        } else {
            self.location.pane == Pane::Details && self.focus().is_some_and(active)
        }
    }

    fn lists(&mut self, w: &Worker, hosts: &[String]) -> bool {
        self.scope.resolve(w.primary_server(), hosts);
        let mut changed = false;
        for host in hosts {
            let f = self.feeds.entry(host.clone()).or_insert_with(|| {
                changed = true;
                Feed {
                    source: w.usage_source(host),
                    ..Default::default()
                }
            });
            let modern = w.supports_trails(host);
            // Keep the host available in the picker without sending it another
            // host's repository, search text or profile.
            if f.changed || !self.scope.includes(host) {
                continue;
            }
            if !modern && !self.repo.text.trim().is_empty() {
                f.read.error = Some("This host does not support repository filtering.".into());
                continue;
            }
            let initial = f.read.next.is_none();
            let recovering = f.read.error.is_some();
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
                    q["groupReports"] = json!(true);
                    q["junction"] = json!(true);
                } else {
                    q["flock"] = json!(w.supports_flock(host));
                    if self.state == "active" {
                        q["filter"] = json!("");
                    }
                }
                q
            });
            let Some(v) = response else { continue };
            if !self.accept_stream(host, &v) {
                changed = true;
                continue;
            }
            let f = self.feeds.get_mut(host).unwrap();
            let Some(items) = v[if modern { "runs" } else { "matches" }].as_array() else {
                changed = true;
                f.runs.clear();
                f.older = None;
                f.read
                    .error
                    .get_or_insert_with(|| "Run history unavailable.".into());
                continue;
            };
            let runs = items
                .iter()
                .filter_map(Run::read)
                .filter(|r| {
                    modern
                        || ((self.kind.is_empty() || r.kind == self.kind)
                            && (self.state != "active" || r.group() == 1)
                            && (self.profile.text.trim().is_empty()
                                || r.profile == self.profile.text.trim()))
                })
                .collect();
            changed |= f.replace_page(runs, v["next"].as_i64()) || initial || recovering;
        }
        if !self.choose_run
            && self.location.address.is_none()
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
            && self.location.checkpoints
            && self.detail.next.is_some()
            && self.detail.error.is_none()
        {
            return false;
        }
        let interval = if self.trace.as_ref().is_some_and(|t| {
            t.run.group() == 2
                && !t.nodes.iter().any(|n| {
                    n.key == "report"
                        && matches!(n.state.as_str(), "queued" | "running" | "cancelling")
                })
        }) {
            8
        } else {
            1
        };
        let response = self.detail.tick(w, &a.host, interval, || {
            if modern {
                json!({
                    "action":"trails_inspect","groupReports":true,"junction":true,"completed":self.location.completed,"history":self.location.checkpoints,"expand":self.location.preview,
                    "id":a.id,
                    "before":self.location.pages.last(),
                    "visited":self.location.visited.flatten(),
                    "selected":self.location.node,
                    "step":if self.location.locate_step {self.location.node.as_deref()} else {None},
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
        if !self.accept_stream(&a.host, &v) {
            return true;
        }
        if v["unchanged"] == true {
            if let Some(trace) = &mut self.trace {
                let available = v["hasReport"] == true;
                return std::mem::replace(&mut trace.has_report, available) != available;
            }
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
            self.evidence = Default::default();
            return true;
        };
        if (!self.paused || self.trace.is_none() && self.location.node.is_none())
            && let Some(node) = trace.focus()
            && self.focus().is_none_or(|old| old.key != node.key)
        {
            tx.scroll_center_in_instant("trail-graph", self.reveal_key(&node.key));
        }
        self.location.locate_step = false;
        if let Some(anchor) = v["anchor"].as_i64() {
            self.location.pages.push(anchor);
        }
        // A refresh can push the inspected step past the end of the page.
        // Resolve by key once, preserving the actual attempt and its evidence.
        if modern
            && !self.location.checkpoints
            && v["anchor"].is_null()
            && let Some(key) = &self.location.node
            && self
                .trace
                .as_ref()
                .is_some_and(|t| t.nodes.iter().any(|n| &n.key == key))
            && !trace.nodes.iter().any(|n| &n.key == key)
        {
            self.location.locate_step = true;
            self.detail = Default::default();
            return true;
        }
        let reveal =
            (self.trace.is_none() || v["anchor"].is_number()) && self.location.node.is_some();
        self.replace_trace(trace);
        if reveal {
            self.reveal(tx);
        }
        true
    }

    fn receive_evidence(&mut self, a: &Address) -> bool {
        if self.body.is_some() {
            return false;
        }
        let Some(v) = self.evidence.receive(0) else {
            return false;
        };
        if self.evidence.error.is_none() && self.accept_stream(&a.host, &v) {
            match evidence::Evidence::read(&v, &a.id, self.location.node.as_deref()) {
                Ok(body) => self.body = Some(body),
                Err(message) => self.evidence.error = Some(message),
            }
        }
        true
    }

    fn replace_trace(&mut self, trace: Trace) {
        // A story can acquire a child without changing its position or key.
        // Drop both displayed and in-flight evidence for the previous revision.
        let previous = self.trace.replace(trace);
        if let Some(key) = self.location.node.as_ref()
            && let Some(old) = previous
                .as_ref()
                .and_then(|t| t.nodes.iter().find(|n| &n.key == key))
            && self.focus().is_none_or(|n| {
                !n.evidence
                    || n.revision != old.revision
                    || n.child != old.child
                    || n.state != old.state
            })
        {
            self.body = None;
            self.evidence = Default::default();
        }
    }
}
pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !s.trails.open {
        if s.trails.location.visited.take().is_some() {
            s.trails.location.changes_open = false;
            s.trails.detail = Default::default();
        }
        return false;
    }
    let w = s.server_worker.as_ref();
    let mut hosts = w.map(|w| hosts(s, w)).unwrap_or_default();
    let t = &mut s.trails;
    let mut changed = t.stages.poll();
    if t.location.panned.replace(false) && !t.paused && t.trace.is_some() {
        t.paused = true;
        changed = true;
    }
    changed |= t.tick_labels(crate::ui::unix_time());
    changed |= t.reconcile_hosts(w, &mut hosts, s.snapshot.connection_epoch);
    if t.search_at.is_some_and(|at| Instant::now() >= at) {
        t.search_at = None;
        changed = true;
    }
    if let Some(w) = w {
        if t.search_at.is_none() {
            changed |= t.lists(w, &hosts);
        }
        for (host, feed) in &mut t.feeds {
            if feed.focus_page && !feed.read.loading() {
                feed.focus_page = false;
                if tx.focused() == Some("trail-list")
                    && let Some(run) = feed.runs.first()
                {
                    let key = runs::run_key(host, &run.id);
                    tx.focus_when_shown(&key, true);
                    tx.scroll_into_view_in("trail-list", key);
                }
            }
        }
    } else {
        t.waiting = 0;
    }
    let mut position = None;
    if let Some(a) = t.location.address.clone()
        && let Some(w) = w.filter(|_| t.feeds.get(&a.host).is_some_and(|f| !f.changed))
    {
        // Freeze the baseline during a visit, even as the view refreshes.
        // New or replaced databases must establish their own stream first.
        if t.location.visited.is_none()
            && let Some(stream) = t.history_stream(&a.host)
        {
            t.location.visited = Some(s.command.trail_position(&a.host, stream, &a.id));
            if t.location.visited.flatten().is_some() {
                t.detail = Default::default();
            }
        }
        changed |= t.inspect(w, &a, tx);
        let stream = t.history_stream(&a.host).map(str::to_owned);
        changed |= t.receive_evidence(&a);
        if (t.visible(Pane::Execution) || t.visible(Pane::Details))
            && let Some(trace) = &mut t.trace
        {
            if t.location.visited.is_some()
                && !t.location.checkpoints
                && t.location.pages.is_empty()
                && t.detail.error.is_none()
                && let (Some(stream), Some(cursor)) = (stream, trace.position)
            {
                position = Some((a.host.clone(), stream, a.id.clone(), cursor));
            }
            if let Some(token) = trace.result_token.as_deref()
                && let Some(agent) = s.attention.agents.iter().find(|agent| {
                    collie::server_id::server_of(&agent.id) == a.host
                        && agent
                            .trail_result
                            .as_ref()
                            .is_some_and(|r| r.token == token && r.id == a.id)
                })
                && w.agent_seen(&agent.id, 0, Some(token)).is_ok()
            {
                trace.result_token = None;
            }
            s.flow_watch
                .seen(&a.host, &json!({"id":a.id,"revision":trace.run.revision}));
            if let Some(latest) = trace.run.report_history.first()
                && !matches!(
                    latest.state.as_str(),
                    "running" | "queued" | "cancelling" | "original"
                )
            {
                s.flow_watch.seen(&a.host, &json!({"id":latest.id}));
            }
        }
    }
    let busy = t.suspended.values().any(|h| h.probe.loading())
        || t.detail.pending.is_some()
        || t.evidence.pending.is_some()
        || t.feeds.values().any(|f| f.read.pending.is_some());
    let searching = t.search_at.is_some();
    if let Some((host, stream, id, cursor)) = position {
        crate::command_ui::CommandView::remember_trail(s, host, stream, id, cursor);
    }
    tx.wake_after(Duration::from_millis(if busy {
        80
    } else if searching {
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
    if let (Some(w), Some(a)) = (&s.server_worker, &t.location.address)
        && t.feeds
            .get(&a.host)
            .and_then(|f| f.source.as_ref())
            .is_some_and(|source| source.current(w, &a.host))
    {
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
    fn junction_folds_completed_siblings_but_never_hides_decisions() {
        let mut t = Trails {
            scope: Scope::All,
            ..Default::default()
        };
        for host in ["one", "two"] {
            let feed = t.feeds.entry(host.into()).or_default();
            feed.runs.push(Run {
                id: "root".into(),
                state: "running".into(),
                ..Default::default()
            });
            for n in 0..50 {
                feed.runs.push(Run {
                    id: format!("child{n}"),
                    parent: "root".into(),
                    state: if n == 49 { "waiting" } else { "complete" }.into(),
                    ..Default::default()
                });
            }
        }
        assert_eq!(t.sorted().len(), 4);
        assert_eq!(t.sorted()[0].1.state, "waiting");
        t.expanded_runs.insert(("one".into(), "root".into()));
        assert_eq!(t.sorted().len(), 53);
        t.query.text = "child".into();
        assert_eq!(t.sorted().len(), 102);
        t.query.text.clear();
        t.expanded_runs.clear();
        t.feeds.get_mut("one").unwrap().runs.push(Run {
            id: "assessment".into(),
            parent: "child1".into(),
            state: "complete".into(),
            ..Default::default()
        });
        t.location.address = Some(Address {
            host: "one".into(),
            id: "assessment".into(),
        });
        assert_eq!(t.sorted().len(), 6);
        assert!(
            t.sorted()
                .iter()
                .any(|(h, r)| *h == "one" && r.id == "child1")
        );
    }
    #[test]
    fn identical_pages_stay_quiet_while_visible_clocks_advance() {
        let mut t = Trails {
            scope: Scope::Host(String::new()),
            ..Default::default()
        };
        let row = Run {
            state: "complete".into(),
            updated: 119,
            ..Default::default()
        };
        let feed = t.feeds.entry(String::new()).or_default();
        assert!(feed.replace_page(vec![row.clone()], None));
        assert!(!feed.replace_page(vec![row.clone()], None));
        assert!(feed.replace_page(vec![row], Some(2)));
        assert!(!t.tick_labels(120));
        assert!(!t.tick_labels(178));
        assert!(t.tick_labels(179));
        assert!(!t.tick_labels(180));
        let run = &mut t.feeds.get_mut("").unwrap().runs[0];
        run.state = "running".into();
        run.created = 120;
        assert!(t.tick_labels(181));
        assert!(!t.tick_labels(181));
        t.hide_runs = true;
        assert!(!t.tick_labels(182));
    }

    #[test]
    fn a_run_page_cursor_is_consumed_only_once() {
        let mut f = Feed {
            older: Some(90),
            runs: vec![Run::default()],
            ..Default::default()
        };
        assert!(f.page(true, true));
        assert!(!f.page(true, true));
        assert!(f.runs.is_empty());
        assert_eq!(f.pages, [90]);
        assert!(f.page(false, true));
        assert!(f.pages.is_empty());
        assert!(!f.page(false, true));
    }
    #[test]
    fn first_history_response_sets_the_stream_and_only_its_host_resets() {
        let mut t = Trails::default();
        t.feeds.insert("mac".into(), Feed::default());
        t.feeds.insert("vm".into(), Feed::default());
        let vm = Address {
            host: "vm".into(),
            id: "same".into(),
        };
        t.select(vm.clone(), false);
        t.query = TextEdit::new("open");
        t.feeds.get_mut("mac").unwrap().pages.push(99);
        assert!(t.accept_stream("vm", &json!({"stream":"original"})));
        assert!(t.accept_stream("mac", &json!({"stream":"first"})));
        assert!(t.accept_stream("mac", &json!({"stream":"first","unchanged":true})));
        assert!(t.accept_stream("mac", &json!({"matches":[]})));
        assert!(!t.accept_stream("mac", &json!({"stream":"second","runs":[]})));
        assert!(t.feeds["mac"].pages.is_empty());
        assert!(t.feeds["mac"].changed);
        t.refresh();
        t.search();
        assert!(t.feeds["mac"].changed && !t.feeds["mac"].read.loading());
        assert_eq!(t.query.text, "open");
        assert_eq!(t.location.address, Some(vm));
        assert_eq!(t.feeds["vm"].stream.as_deref(), Some("original"));
    }

    #[test]
    fn evidence_cannot_cross_a_history_reset_on_the_same_host() {
        let mut t = Trails::default();
        let a = Address {
            host: "mac".into(),
            id: "same".into(),
        };
        t.select(a.clone(), false);
        t.reset_node(Some("story".into()));
        let feed = t.feeds.entry("mac".into()).or_default();
        feed.stream = Some("old".into());
        feed.pages.push(41);
        let (list, rx) = std::sync::mpsc::channel();
        feed.read.pending = Some(rx);
        let (detail, rx) = std::sync::mpsc::channel();
        t.detail.pending = Some(rx);
        let (evidence, rx) = std::sync::mpsc::channel();
        t.evidence.pending = Some(rx);
        evidence
            .send(Ok(
                json!({"stream":"new","id":"same","key":"story","text":"Unrelated evidence"}),
            ))
            .unwrap();
        assert!(t.receive_evidence(&a));
        assert!(
            t.body.is_none(),
            "Replacement history supplied evidence for an old step"
        );
        assert!(t.location.node.is_none());
        assert!(t.feeds["mac"].pages.is_empty());
        assert!(list.send(Ok(json!({}))).is_err());
        assert!(detail.send(Ok(json!({}))).is_err());
    }

    #[test]
    fn evidence_is_bound_to_the_selected_revision() {
        let mut t = Trails::default();
        let snapshot = |revision| Trace {
            nodes: vec![Node {
                key: "story".into(),
                revision: Some(revision),
                evidence: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        t.replace_trace(snapshot(1));
        t.reset_node(Some("story".into()));
        t.body = Some(evidence::Evidence::default());
        t.replace_trace(snapshot(1));
        assert!(t.body.is_some());
        t.replace_trace(snapshot(2));
        assert!(t.body.is_none());
        let (send, rx) = std::sync::mpsc::channel();
        t.evidence.pending = Some(rx);
        t.replace_trace(snapshot(3));
        assert!(send.send(Ok(json!({}))).is_err());
        assert_eq!(t.location.node.as_deref(), Some("story"));
    }

    #[test]
    fn searches_stay_scoped_until_explicitly_broadened() {
        let mut t = Trails::default();
        let hosts = ["secondary".to_owned(), "primary".to_owned()];
        assert!(!t.scope.includes("secondary"));
        t.scope.resolve("primary", &hosts);
        assert!(t.scope.includes("primary"));
        assert!(!t.scope.includes("secondary"));
        t.scope.resolve("secondary", &hosts[..1]);
        assert!(!t.scope.includes("secondary"));
        t.query = TextEdit::new("private");
        let f = t.feeds.entry("primary".into()).or_default();
        f.pages.push(44);
        f.older = Some(22);
        let (sender, rx) = std::sync::mpsc::channel();
        f.read.pending = Some(rx);
        t.clear_search();
        assert!(sender.send(Ok(json!({}))).is_err());
        assert!(t.query.text.is_empty());
        assert!(t.feeds["primary"].pages.is_empty());
        assert!(t.feeds["primary"].older.is_none());
        assert!(t.scope.includes("primary"));
        t.scope = Scope::All;
        t.scope.resolve("primary", &hosts);
        assert!(t.scope.includes("secondary"));
    }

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
        t.scope = Scope::All;
        assert_eq!(t.sorted()[0].0, "b");
        t.select(address("a"), false);
        let (details, rx) = std::sync::mpsc::channel();
        t.detail.pending = Some(rx);
        let (evidence, rx) = std::sync::mpsc::channel();
        t.evidence.pending = Some(rx);
        t.select(address("b"), false);
        assert!(details.send(Ok(json!({"id":"same"}))).is_err());
        assert!(evidence.send(Ok(json!({"id":"same"}))).is_err());
        t.scope = Scope::Host("a".into());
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
        t.body = Some(
            evidence::Evidence::read(
                &json!({"id":"epic-1","key":"story-1","text":"private output"}),
                "epic-1",
                Some("story-1"),
            )
            .unwrap(),
        );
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
