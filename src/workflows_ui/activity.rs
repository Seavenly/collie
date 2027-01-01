use super::*;
use std::collections::{BTreeMap, VecDeque};
#[derive(Default)]
struct Feed {
    source: Option<collie::server_api::usage::Source>,
    waiting: usize,
    stream: Option<String>,
    cursor: Option<i64>,
    pending: Option<Pending<V>>,
    next: u64,
    seen: VecDeque<(String, u64)>,
}
impl Feed {
    fn disconnect(&mut self) {
        self.pending = None;
        self.source = None;
        self.next = 0;
        self.waiting = 0;
        // Only the server's stream ID identifies a durable event cursor.
        // A new reader can reconnect to the very same store.
        if self.stream.is_none() {
            self.cursor = None;
            self.seen.clear();
        }
    }

    fn viewed(&self, event: &V) -> bool {
        self.seen.iter().any(|(id, revision)| {
            event["id"] == *id && event["revision"].as_u64().unwrap_or(0) <= *revision
        })
    }

    fn mark(&mut self, id: &str, revision: u64) {
        if let Some(index) = self.seen.iter().position(|(old, _)| old == id) {
            if self.seen[index].1 >= revision {
                return;
            }
            self.seen.remove(index);
        }
        self.seen.push_back((id.into(), revision));
        if self.seen.len() > 64 {
            self.seen.pop_front();
        }
    }
}
#[derive(Default)]
pub(crate) struct Watch {
    feeds: BTreeMap<String, Feed>,
    notices: VecDeque<(String, V)>,
    epoch: u64,
}
impl Watch {
    pub(super) fn baseline(&mut self, host: &str, initial: &V) {
        let Some(stream) = initial["stream"].as_str() else {
            return;
        };
        let feed = self.feeds.entry(host.to_owned()).or_default();
        if feed.stream.as_deref() != Some(stream) {
            *feed = Feed {
                source: feed.source.take(),
                stream: Some(stream.to_owned()),
                cursor: initial["cursor"].as_i64(),
                ..Default::default()
            };
            self.notices.retain(|(h, _)| h != host);
        }
    }
    fn reconnect(&mut self, epoch: u64) {
        self.epoch = epoch;
        self.notices.clear();
        for feed in self.feeds.values_mut() {
            feed.disconnect();
        }
    }
    #[cfg(feature = "desktop")]
    pub(super) fn has_notice(&self, id: &V) -> bool {
        self.notices.iter().any(|(_, event)| event["id"] == *id)
    }

    pub(crate) fn seen(&mut self, host: &str, run: &V) {
        let feed = self.feeds.entry(host.into()).or_default();
        feed.mark(value(&run["id"]), run["revision"].as_u64().unwrap_or(0));
        self.notices
            .retain(|(h, event)| h != host || !feed.viewed(event));
    }
}
pub(crate) fn watch(s: &mut State, tx: &mut Tx) -> bool {
    let changed_host = s.flow_watch.epoch != s.snapshot.connection_epoch;
    if changed_host {
        s.flow_watch.reconnect(s.snapshot.connection_epoch)
    }
    let Some(worker) = &s.server_worker else {
        let changed = changed_host || !s.flow_watch.notices.is_empty() || s.trails.waiting > 0;
        s.trails.waiting = 0;
        s.flow_watch.notices.clear();
        for feed in s.flow_watch.feeds.values_mut() {
            feed.disconnect();
        }
        return changed;
    };
    let now = crate::ui::unix_time();
    let mut hosts = crate::servers::list(s)
        .into_iter()
        .filter(|v| v.enabled && v.workspace_enabled)
        .map(|v| v.id)
        .collect::<Vec<_>>();
    if hosts.is_empty() {
        hosts.push(worker.primary_server().to_string())
    }
    let watch = &mut s.flow_watch;
    let mut changed = changed_host;
    let count = watch.notices.len();
    watch.notices.retain(|(host, _)| hosts.contains(host));
    changed |= count != watch.notices.len();
    watch.feeds.retain(|k, _| hosts.contains(k));
    for host in hosts {
        let feed = watch.feeds.entry(host.clone()).or_default();
        if feed
            .source
            .as_ref()
            .is_some_and(|source| !source.current(worker, &host))
        {
            feed.disconnect();
            watch.notices.retain(|(h, _)| h != &host);
            changed = true;
        }
        if feed.source.is_none() {
            feed.source = worker.usage_source(&host);
        }
        if let Some(rx) = &feed.pending {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    tx.wake_after(Duration::from_millis(250));
                    continue;
                }
                Ok(Ok(v)) => {
                    feed.waiting = v["waiting"].as_u64().unwrap_or_default() as usize;
                    let stream = v["stream"].as_str().map(str::to_owned);
                    let replaced = feed.stream.is_some() && feed.stream != stream;
                    feed.stream = stream;
                    feed.cursor = v["cursor"].as_i64();
                    if replaced {
                        feed.seen.clear();
                        watch.notices.retain(|(h, _)| h != &host);
                        changed = true;
                        feed.pending = None;
                        continue;
                    }
                    if v["events"]
                        .as_array()
                        .is_some_and(|events| events.len() == 40)
                    {
                        feed.next = now
                    }
                    for event in v["events"].as_array().into_iter().flatten() {
                        if event["regenerate"]
                            .as_str()
                            .is_some_and(|id| s.trails.showing(&host, id))
                            || feed.viewed(event)
                            || s.workflows.as_ref().is_some_and(|d| {
                                d.host == host
                                    && (d.detail["id"] == event["id"]
                                        || (d.native.data["id"] == event["id"]
                                            && d.native.data["revision"].as_u64()
                                                >= event["revision"].as_u64()))
                            })
                        {
                            continue;
                        }
                        watch
                            .notices
                            .retain(|(h, old)| h != &host || old["id"] != event["id"]);
                        watch.notices.push_back((host.clone(), event.clone()));
                        if watch.notices.len() > 8 {
                            watch.notices.pop_front();
                        }
                        changed = true;
                    }
                }
                _ => {
                    feed.waiting = 0;
                    feed.next = now + 60;
                }
            }
            feed.pending = None;
        }
        if now >= feed.next {
            if worker.supports_workflows(&host) || feed.stream.is_some() {
                feed.next = now + 10;
                feed.pending = worker
                    .workflow(
                        &host,
                        json!({"action":"events","after":feed.cursor,"stream":feed.stream}),
                    )
                    .ok();
            } else {
                feed.next = now + 1;
            }
        }
        tx.wake_after(if feed.pending.is_some() {
            Duration::from_millis(250)
        } else {
            Duration::from_secs(feed.next.saturating_sub(now).max(1))
        });
    }
    let waiting = watch.feeds.values().map(|f| f.waiting).sum();
    changed |= s.trails.waiting != waiting;
    s.trails.waiting = waiting;
    changed
}
pub(crate) fn notice(s: &State, touch: bool) -> Option<El> {
    if s.server_worker.is_none()
        || s.workflows.is_some()
        || !s.notice.is_empty()
        || s.compact_drawer.is_some()
        || s.drawer_drag.is_some()
    {
        return None;
    }
    let (host, event) = s.flow_watch.notices.front()?.clone();
    let title = format!(
        "{} · {} · {}",
        if event["regenerate"].is_string() {
            "Report update"
        } else {
            value(&event["program"])
        },
        value(&event["target"]),
        value(&event["state"])
    );
    Some(
        row()
            .key("flow-completion")
            .anchored("app-header", rune::Side::Bottom, rune::Align::Center, 6.)
            .w_full()
            .items_center()
            .padding(5.)
            .fill(color(theme::PANEL))
            .child(
                chrome_button("flow-result", &title, false, move |s, tx| {
                    s.flow_watch.notices.pop_front();
                    if let Some(source) = event["regenerate"].as_str() {
                        crate::trails_ui::open_reference(
                            s,
                            tx,
                            &host,
                            source,
                            Some("report".into()),
                        );
                        return;
                    }
                    show(s, tx, None, Some(&host));
                    s.workflows.as_mut().unwrap().open_id = Some(value(&event["id"]).into());
                })
                .h(if touch { 44. } else { 32. })
                .grow(1.)
                .min_w(0.),
            )
            .child(
                controls::close_button("flow-dismiss", touch, |s, _| {
                    s.flow_watch.notices.pop_front();
                })
                .label("Dismiss workflow result"),
            ),
    )
}

/// Commit page changes only when the corresponding response arrives.
/// Paging uses the submitted query even if the field is being edited.
#[derive(Default)]
pub(super) struct Pages {
    cursors: Vec<i64>,
    query: String,
    filter: String,
    pending: Option<PageRequest>,
}
enum PageRequest {
    First(String, String),
    Older(i64),
    Newer,
}
impl Pages {
    pub(super) fn accept(&mut self) {
        match self.pending.take() {
            Some(PageRequest::First(query, filter)) => {
                self.cursors.clear();
                self.query = query;
                self.filter = filter
            }
            Some(PageRequest::Older(cursor)) => self.cursors.push(cursor),
            Some(PageRequest::Newer) => {
                self.cursors.pop();
            }
            None => (),
        }
    }
}
fn usage_text(r: &V) -> String {
    let n = r["calls"].as_u64().unwrap_or_default();
    let missing = r["unknown"].as_u64().unwrap_or_default();
    let noun = if n == 1 { "call" } else { "calls" };
    if n == 0 {
        return "No provider calls".into();
    }
    if missing >= n {
        return format!("{n} {noun} · usage unknown");
    }
    let mut summary = format!(
        "{n} {noun} · {} input tokens · {} output tokens",
        r["input"], r["output"]
    );
    if missing != 0 {
        summary.push_str(&format!(" · usage missing for {missing}"))
    }
    summary
}
pub(super) fn history(mut body: El, d: &Dialog, h: f32) -> El {
    let mut filters = buttons();
    for (state, title) in [
        ("", "All"),
        ("complete", "Complete"),
        ("incomplete", "Incomplete"),
        ("failed", "Failed"),
        ("interrupted", "Interrupted"),
        ("cancelled", "Cancelled"),
        ("running", "Running"),
        ("waiting", "Waiting"),
        ("queued", "Queued"),
        ("cancelling", "Cancelling"),
    ] {
        if state == "waiting" && !d.native.enabled {
            continue;
        }
        filters = filters.child(
            chrome_button(
                &format!("wf-filter-{state}"),
                title,
                d.filter == state,
                move |s, tx| {
                    if s.workflows.as_ref().unwrap().pending.is_some() {
                        return;
                    }
                    s.workflows.as_mut().unwrap().filter = state.into();
                    search(s, tx, false)
                },
            )
            .h(h),
        );
    }
    body = body
        .child(
            row()
                .items_center()
                .w_full()
                .gap(6.)
                .child(
                    form_field(&d.query)
                        .key("wf-query")
                        .grow(1.)
                        .min_w(0.)
                        .label("Search run history")
                        .placeholder("PR, profile, program, commit or ID", color(theme::MUTED))
                        .on_edit(|s: &mut State| &mut s.workflows.as_mut().unwrap().query)
                        .on_submit(|s, tx| search(s, tx, false)),
                )
                .child(
                    controls::icon_button(
                        "wf-find",
                        "Search history",
                        ActionIcon::Search,
                        h >= 44.,
                        |s, tx| search(s, tx, false),
                    )
                    .disable_action_if(d.pending.is_some()),
                ),
        )
        .child(
            filters.child(
                chrome_button("wf-totals", "Profile usage", d.totals, |s, _| {
                    let d = s.workflows.as_mut().unwrap();
                    d.totals = !d.totals;
                })
                .h(h),
            ),
        );
    if d.totals {
        body = body.child(heading("Last 30 days · recorded runs"));
        for r in d.history["totals"].as_array().into_iter().flatten() {
            body = body.child(
                label(format!(
                    "{} · {} {} · {}",
                    value(&r["profile"]),
                    r["runs"],
                    if r["runs"] == 1 { "run" } else { "runs" },
                    usage_text(r)
                ))
                .wrap(),
            );
        }
    }
    if !d.pages.cursors.is_empty() || d.history["next"].is_number() {
        body = body.child(
            buttons()
                .children((!d.pages.cursors.is_empty()).then(|| {
                    controls::icon_button(
                        "wf-newer",
                        "Newer runs",
                        ActionIcon::PreviousPage,
                        h >= 44.,
                        |s, tx| page(s, tx, PageRequest::Newer),
                    )
                }))
                .child(label(format!("Page {}", d.pages.cursors.len() + 1)))
                .children(d.history["next"].is_number().then(|| {
                    controls::icon_button(
                        "wf-older",
                        "Older runs",
                        ActionIcon::NextPage,
                        h >= 44.,
                        |s, tx| search(s, tx, true),
                    )
                })),
        );
    }
    if d.history["matches"].as_array().is_some_and(Vec::is_empty) {
        body = body.child(label("No matching runs"))
    }
    body
}
pub(super) fn search(s: &mut State, tx: &mut Tx, older: bool) {
    let d = s.workflows.as_ref().unwrap();
    let request = if older {
        let Some(next) = d.history["next"].as_i64() else {
            return;
        };
        PageRequest::Older(next)
    } else {
        PageRequest::First(d.query.text.trim().to_owned(), d.filter.clone())
    };
    page(s, tx, request)
}
fn page(s: &mut State, tx: &mut Tx, request: PageRequest) {
    let d = s.workflows.as_mut().unwrap();
    if d.pending.is_some() {
        return;
    }
    let p = &mut d.pages;
    let (query, filter, before) = match &request {
        PageRequest::First(query, filter) => (query, filter, None),
        PageRequest::Older(cursor) => (&p.query, &p.filter, Some(*cursor)),
        PageRequest::Newer => (&p.query, &p.filter, p.cursors.iter().rev().nth(1).copied()),
    };
    let q = json!({"action":"search","flock":d.native.enabled,"filter":filter,"query":query,"before":before});
    p.pending = Some(request);
    send(s, tx, q)
}
pub(super) fn comparison(c: &V, h: f32) -> El {
    let mut body = col()
        .w_full()
        .gap(9.)
        .child(heading("Same evidence · two reviews"))
        .child(
            label(format!(
                "Snapshot {:.12} · grouped by file and changed line",
                value(&c["digest"])
            ))
            .wrap(),
        );
    for (k, side) in [("left", "First"), ("right", "Second")] {
        let r = &c[k];
        let id = r["id"].clone();
        body = body
            .child(
                chrome_button(
                    &format!("wf-open-{k}"),
                    &format!(
                        "{side} · {} · {} · {}s",
                        value(&r["profile"]),
                        value(&r["state"]),
                        r["seconds"]
                    ),
                    false,
                    move |s, tx| send(s, tx, json!({"action":"inspect","id":id})),
                )
                .h(h),
            )
            .child(label(usage_text(r)).wrap());
        let quality = &r["assessment"];
        if quality.is_object() {
            let blockers = quality["draft_blockers"].as_array().map_or(0, Vec::len);
            body = body.child(
                label(format!(
                    "Audit {} · {} open disputes · {} unverified · {blockers} draft blockers",
                    quality["audit"].as_str().unwrap_or("unknown"),
                    quality["disputes_open"].as_u64().unwrap_or_default(),
                    quality["unverified"].as_u64().unwrap_or_default()
                ))
                .wrap(),
            );
            for reason in quality["draft_blockers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(V::as_str)
            {
                body = body.child(label(reason.to_owned()).wrap());
            }
        }
        if r["stale"] == true {
            body = body.child(heading("PR changed or freshness unknown"))
        }
        for gap in r["gaps"].as_array().into_iter().flatten() {
            body = body.child(label(value(gap)).wrap());
        }
    }
    if c["comparison"].as_array().is_some_and(Vec::is_empty) {
        body = body.child(heading("Neither audit reported a finding"))
    }
    let items = c["comparison"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let same = items.iter().filter(|v| v["status"] == "Identical").count();
    if !items.is_empty() {
        body = body.child(heading(format!(
            "{} {} · {} different · {same} identical",
            items.len(),
            if items.len() == 1 {
                "location"
            } else {
                "locations"
            },
            items.len() - same
        )));
    }
    // Lead with disagreements while retaining path and numeric line order.
    for item in items
        .iter()
        .filter(|x| x["status"] != "Identical")
        .chain(items.iter().filter(|x| x["status"] == "Identical"))
    {
        body = body.child(divider()).child(heading(format!(
            "{} · {}",
            value(&item["location"]),
            value(&item["status"])
        )));
        let identical = item["status"] == "Identical";
        for (key, side) in [("left", "First"), ("right", "Second")] {
            if identical && key == "right" {
                continue;
            }
            let side = if identical {
                "Both".to_owned()
            } else {
                format!("{side} · {}", value(&c[key]["profile"]))
            };
            for f in item[key].as_array().into_iter().flatten() {
                body = body.child(
                    label(format!(
                        "{} · {} · {} · {}",
                        side,
                        value(&f["group"]),
                        value(&f["tier"]),
                        value(&f["body"])
                    ))
                    .wrap(),
                );
                if let Some(evidence) = f["evidence"].as_str().filter(|e| !e.is_empty()) {
                    body = body.child(label(format!("Evidence · {evidence}")).wrap());
                }
                if let Some(tier) = f["before"].as_str()
                    && f["tier"] != tier
                {
                    body = body.child(label(format!("Originally {tier}")).wrap())
                }
                if let Some(reason) = f["audit"]["evidence"].as_str() {
                    body = body.child(
                        label(format!("{} · {reason}", value(&f["audit"]["action"]))).wrap(),
                    );
                }
            }
        }
    }
    body
}

fn evaluation_request(v: &V, name: &str) -> V {
    let mut q = json!({"action":"preview","program":v["program"],"evaluate":v["id"],"input":v["input"],"target":v["target"],"focus":v["focus"],"delta":v["delta"],"owner":v["owner"],"profile":name});
    if v["program"] == "adhoc" {
        plan::copy_definition(&mut q, v);
    }
    q
}

#[test]
fn evaluation_carries_the_approved_one_off_definition() {
    let run = json!({"program":"adhoc","id":"review","source":"return {}","manifest":{"api":2,"output":"audit"},"declaredRoles":["reviewer","auditor"],"roles":["reviewer","auditor","explainer"],"receipt":"old","decisions":false});
    let q = evaluation_request(&run, "Other");
    assert_eq!(q["source"], run["source"]);
    assert_eq!(q["manifest"], run["manifest"]);
    assert_eq!(q["roles"], run["declaredRoles"]);
    assert_eq!(q["evaluate"], run["id"]);
    assert!(q["receipt"].is_null());
}

pub(super) fn evaluation(mut body: El, d: &Dialog, h: f32) -> El {
    let v = &d.detail;
    if let Some(old) = v["evaluate"].as_str() {
        let q = json!({"action":"compare","id":old,"other":v["id"]});
        body = body.child(
            primary_button("wf-diff", "Compare results", move |s, tx| {
                send(s, tx, q.clone())
            })
            .h(h),
        );
    }
    let mut bar = buttons();
    for name in d.catalog["config"]["profiles"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
    {
        let q = evaluation_request(v, name);
        bar = bar.child(
            chrome_button(&format!("wf-eval-{name}"), name, false, move |s, tx| {
                send(s, tx, q.clone())
            })
            .h(h),
        );
    }
    if d.catalog["config"]["profiles"].is_object() {
        body = body
            .child(heading("Preview another review on this evidence"))
            .child(bar);
    }
    body
}
pub(super) fn capacity(mut body: El, d: &Dialog, v: &V, h: f32) -> El {
    let mut changes: BTreeMap<(&str, &str), Vec<&str>> = BTreeMap::new();
    for (role, sw) in v["switched"].as_object().into_iter().flatten() {
        changes
            .entry((value(&sw["from"]), value(&sw["profile"])))
            .or_default()
            .push(role);
    }
    for ((from, profile), roles) in changes {
        body = body
            .child(heading(format!(
                "{} limit reached at preview",
                provider_name(from)
            )))
            .child(label(format!("Using {profile} for {}.", roles.join(", "))).wrap());
    }
    for (phase, roles) in v["phases"].as_object().into_iter().flatten() {
        for (role, change) in roles.as_object().into_iter().flatten() {
            if v["switched"][role].is_null() && v["routes"][role].is_object() {
                body = body.child(
                    label(format!(
                        "Phase {phase} · {role} · {} {}",
                        value(&change["model"]),
                        value(&change["effort"])
                    ))
                    .wrap(),
                )
            }
        }
    }
    let quota = if d.catalog["quota"].is_object() {
        &d.catalog["quota"]
    } else {
        &v["quota"]
    };
    if quota != &v["quota"] && v["quota"].is_object() {
        body = body.child(
            label("Account readings changed. Refresh the plan to recalculate routes.").wrap(),
        );
    }
    for id in ["codex", "claude"] {
        if !v["routes"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(_, r)| r["provider"] == id)
            && !v["switched"]
                .as_object()
                .into_iter()
                .flatten()
                .any(|(_, sw)| sw["from"] == id)
        {
            continue;
        }
        let provider = provider_name(id);
        let labels = quota[id]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| {
                let used = w["used"].as_f64()?;
                let remaining = 100. - used;
                let amount = if remaining > 0. && remaining < 0.1 {
                    "<0.1".to_string()
                } else {
                    format!("{remaining:.1}")
                };
                Some(format!("{} {amount}% left", value(&w["label"])))
            })
            .collect::<Vec<_>>();
        body = body.child(
            label(if labels.is_empty() {
                format!("{provider} · remaining quota unknown")
            } else {
                format!("{provider} · {}", labels.join(" · "))
            })
            .wrap(),
        );
    }
    body.child(
        chrome_button("wf-limits", "Check account limits", false, |s, tx| {
            send(s, tx, json!({"action":"limits"}))
        })
        .disable_action_if(d.pending.is_some())
        .h(h),
    )
}

#[cfg(feature = "desktop")]
pub(super) fn verify_notices() {
    let mut watch = Watch::default();
    watch.baseline("work", &json!({"stream":"before","cursor":1}));
    let first = json!({"id":"feature-a","revision":2});
    let next = json!({"id":"feature-a","revision":4});
    watch.notices.push_back(("work".into(), first.clone()));
    watch.notices.push_back(("home".into(), first.clone()));
    watch.notices.push_back(("work".into(), next.clone()));
    watch.seen("work", &first);
    assert_eq!(watch.notices.len(), 2);
    assert!(watch.feeds["work"].viewed(&first));
    assert!(!watch.feeds["work"].viewed(&next));
    watch.seen("work", &next);
    watch.seen("work", &first);
    assert!(watch.feeds["work"].viewed(&next));
    assert_eq!(watch.notices.len(), 1);
    watch.reconnect(2);
    assert_eq!(watch.feeds["work"].cursor, Some(1));
    assert!(watch.feeds["work"].viewed(&next));
    assert!(watch.notices.is_empty());
    watch.baseline("work", &json!({"stream":"replacement","cursor":0}));
    assert!(!watch.feeds["work"].viewed(&first));
}
