//! Shared Review and Command workflow inspector. The dialog owns no work.
mod activity;
pub(crate) use activity::{Watch, notice, watch};
mod catalog;
mod flock;
use catalog::profile_choices;
pub(crate) use flock::launch;
#[cfg(feature = "desktop")]
mod checks;
use catalog::{Page, Target};
#[cfg(feature = "desktop")]
pub(crate) use checks::{attached, author_proof, flock_proof, live_proof, proof};
mod editor;
mod plan;
mod report;
use crate::{
    State, theme,
    ui::{
        chrome_button, color,
        controls::{self, ActionIcon},
        divider, font, form_field, form_overlay, label, primary_button,
    },
};
use collie::hq::task_cleanup::Pending;
use rune::{El, ScrollSpec, TextEdit, Tx, auto_grow, col, row, text, text_input};
use serde_json::{Value as V, json};
use std::{
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

pub(super) struct Dialog {
    native: flock::Panel,
    origin: Option<String>,
    host: String,
    owner: Option<String>,
    epoch: u64,
    pending: Option<Pending<V>>,
    error: Option<String>,
    next: Instant,
    catalog: V,
    detail: V,
    history: V,
    pages: activity::Pages,
    observed: Option<(u64, Instant)>,
    deadline: Option<Instant>,
    expired: bool,
    query: TextEdit,
    filter: String,
    totals: bool,
    comparison: V,
    retries: u8,
    reading: bool,
    page: Page,
    all_plans: bool,
    mode: Target,
    sample: &'static str,
    practice_profile: String,
    repo: TextEdit,
    input: TextEdit,
    input_program: String,
    focus: TextEdit,
    profile: String,
    program: String,
    key: String,
    show_source: bool,
    restore_editor: Option<editor::Editor>,
    // One level for each drill-down. No unbounded stack of report bodies.
    preview_origin: Option<V>,
    comparison_origin: Option<(V, V)>,
    open_id: Option<String>,
    graph: bool,
    expanded: Option<usize>,
    editor: Option<editor::Editor>,
    anchor: Option<String>,
    delta: bool,
}
fn value(x: &V) -> &str {
    x.as_str().unwrap_or("")
}
/// Names the release behind a `FAMILY-latest` route or a CLI alias. Claude
/// Code resolves its alias per call, so its version appears in step usage.
fn model_label(route: &V, models: &V, used: &V) -> String {
    let model = value(&route["model"]);
    let requested = route["requested"].as_str().unwrap_or(model);
    let resolved = used.as_str().filter(|m| !m.is_empty()).or_else(|| {
        if route["requested"].is_string() {
            Some(model)
        } else {
            models[format!(
                "{}/{model}/{}",
                value(&route["provider"]),
                value(&route["effort"])
            )]
            .as_str()
        }
    });
    match resolved {
        Some(m) if m != requested && requested.strip_suffix("-latest") != Some(m) => {
            format!("{requested} → {m}")
        }
        _ => requested.to_owned(),
    }
}
fn provider_name(id: &str) -> &str {
    match id {
        "codex" => "Codex",
        "claude" => "Claude Code",
        other => other,
    }
}
fn busy(x: &V) -> bool {
    matches!(value(&x["state"]), "queued" | "running" | "cancelling")
}
impl Dialog {
    fn new(target: &str, epoch: u64) -> Self {
        Self {
            native: flock::Panel::new(),
            origin: None,
            host: String::new(),
            owner: None,
            epoch,
            pending: None,
            error: None,
            next: Instant::now(),
            catalog: V::Null,
            detail: V::Null,
            history: V::Null,
            pages: Default::default(),
            observed: None,
            deadline: None,
            expired: false,
            query: TextEdit::new(""),
            filter: String::new(),
            totals: false,
            comparison: V::Null,
            retries: 0,
            reading: false,
            page: Page::Run,
            all_plans: false,
            mode: if target == "fixture" {
                Target::Practice
            } else {
                Target::Pull
            },
            sample: "fixture",
            practice_profile: "Practice".into(),
            repo: TextEdit::new(if target == "fixture" { "" } else { target }),
            input: TextEdit::new(""),
            input_program: String::new(),
            focus: TextEdit::new(""),
            profile: String::new(),
            program: "quick".into(),
            key: String::new(),
            show_source: false,
            open_id: None,
            restore_editor: None,
            preview_origin: None,
            comparison_origin: None,
            graph: true,
            expanded: None,
            editor: None,
            anchor: None,
            delta: false,
        }
    }
    fn run_time(&self) -> u64 {
        self.detail["finished"]
            .as_u64()
            .or_else(|| {
                self.observed
                    .map(|(host, at)| host.saturating_add(at.elapsed().as_secs()))
            })
            .unwrap_or_else(crate::ui::unix_time)
    }
    fn receive(&mut self, v: V) {
        self.next = Instant::now() + Duration::from_millis(700);
        self.retries = 0;
        if v["flock"].is_string() {
            self.deadline = v["valid_for"]
                .as_u64()
                .and_then(|secs| Instant::now().checked_add(Duration::from_secs(secs)));
            self.expired = v["valid_for"] == 0;
            self.native.receive(v);
            return;
        }
        if v["capacity"].is_object() {
            self.catalog["quota"] = v["capacity"].clone();
            return;
        }
        if v["comparison"].is_array() {
            self.comparison = v;
            return;
        }
        if v["matches"].is_array() {
            self.pages.accept();
            self.page = Page::History;
            self.history = v;
            return;
        }
        if v["unchanged"] != true {
            self.deadline = v["valid_for"]
                .as_u64()
                .and_then(|secs| Instant::now().checked_add(Duration::from_secs(secs)));
            self.expired = v["valid_for"] == 0;
        }
        if self.comparison.is_object() && v["id"].is_string() && v["unchanged"] != true {
            self.comparison_origin = Some((self.detail.take(), self.comparison.take()));
        }
        if v["id"] != self.detail["id"] && v["unchanged"] != true {
            self.expanded = None;
            self.anchor = None;
        }
        if v["unchanged"] == true {
            return;
        }
        if v["versions"].is_array() {
            if v["revision"] != self.catalog["config"]["revision"] {
                self.error = Some("Programs changed. Refresh before editing.".into());
            } else if let Some(editor) = &mut self.editor {
                editor.history(v);
            }
            return;
        }
        if v["runs"].is_array() {
            self.history = V::Null;
            if self.page == Page::History {
                self.page = Page::Run
            }
            if let Some(programs) = v["config"]["programs"].as_object() {
                if !programs.contains_key(&self.input_program) {
                    self.input_program.clear()
                }
                if !matches!(self.program.as_str(), "quick" | "full")
                    && !programs.contains_key(&self.program)
                {
                    self.program = "quick".into()
                }
            }
            self.show_source = false;
            self.restore_editor = None;
            self.preview_origin = None;
            self.comparison_origin = None;
            self.comparison = V::Null;
            self.catalog = v;
            self.detail = V::Null;
            self.editor = None;
            self.anchor = None;
            self.expanded = None
        } else {
            if v["id"].is_null() {
                if self.editor.is_some() {
                    self.restore_editor = self.editor.take();
                }
                if self.detail["id"].is_string() && !busy(&self.detail) {
                    self.preview_origin = Some(self.detail.take());
                }
                self.key = uuid::Uuid::new_v4().to_string()
            } else if self.detail["receipt"].is_string() && self.detail["id"].is_null() {
                self.preview_origin = None;
                self.restore_editor = None;
                self.comparison_origin = None;
            }
            if v["quota"].is_object() {
                self.catalog["quota"] = v["quota"].clone();
            }
            self.observed = v["observed_at"]
                .as_u64()
                .map(|sample| (sample, Instant::now()));
            self.detail = v
        }
    }
}
fn send(s: &mut State, tx: &mut Tx, q: V) {
    let Some(d) = s.workflows.as_mut() else {
        return;
    };
    if d.pending.is_some() && !d.reading {
        return;
    }
    d.error = None;
    if d.epoch != s.snapshot.connection_epoch || s.hq_worker.is_none() {
        d.error = Some("Connection changed. Reopen Workflows.".into());
        return;
    }
    d.reading = value(&q["action"]).ends_with("inspect") && q["since"].is_number();
    match s.hq_worker.as_ref().unwrap().workflow(&d.host, q) {
        Ok(rx) => {
            d.pending = Some(rx);
            tx.wake_after(Duration::from_millis(80))
        }
        Err(e) => d.error = Some(e.to_string()),
    }
}
fn list(s: &mut State, tx: &mut Tx) {
    send(s, tx, json!({"action":"list"}))
}
pub(super) fn create(s: &mut State, tx: &mut Tx, host: &str) {
    show(s, tx, None, Some(host))
}
pub(super) fn open_epic(s: &mut State, tx: &mut Tx, host: &str, id: &str) {
    show(s, tx, None, Some(host));
    s.workflows.as_mut().unwrap().open_id = Some(id.to_owned());
}
pub(super) fn open(s: &mut State, tx: &mut Tx) {
    show(s, tx, None, None)
}
pub(crate) fn open_task(s: &mut State, tx: &mut Tx, agent: &str) {
    show(s, tx, Some(agent), None)
}
pub(crate) fn open_run(s: &mut State, tx: &mut Tx, agent: &str, id: &str) {
    if !id.is_empty() && !id.starts_with("proposal-") && !id.starts_with("flock-plan-") {
        return crate::trails_ui::open(s, tx, collie::server_id::server_of(agent), Some(id));
    }
    open_task(s, tx, agent);
    if !id.is_empty() {
        s.workflows.as_mut().unwrap().open_id = Some(id.to_owned())
    }
}
fn back(s: &mut State, tx: &mut Tx) {
    let d = s.workflows.as_mut().unwrap();
    if d.pending.is_some() && !d.reading {
        return;
    }
    d.pending = None;
    d.error = None;
    if d.native.active() {
        d.native.back();
        if !d.native.active() && d.detail.is_null() && !d.history.is_object() {
            list(s, tx)
        } else if d.native.data["id"].is_string()
            && !d.native.approval()
            && d.native.data["flock"] != "review"
        {
            let q = d.native.inspect();
            send(s, tx, q);
        }
        return;
    }
    if d.comparison.is_object() {
        d.comparison = V::Null;
    } else if d.editor.is_some() && d.detail["id"].is_string() {
        d.editor = None;
    } else if plan::active(d) && (d.preview_origin.is_some() || d.restore_editor.is_some()) {
        d.editor = d.restore_editor.take();
        d.detail = d.preview_origin.take().unwrap_or(V::Null);
        d.deadline = None;
        d.expired = false;
    } else if let Some((report, compare)) = d.comparison_origin.take() {
        d.detail = report;
        d.comparison = compare;
        d.expanded = None;
        d.anchor = None;
    } else if d.history.is_object() && d.detail.is_object() && d.editor.is_none() {
        d.detail = V::Null;
    } else {
        list(s, tx)
    }
}
fn show(s: &mut State, tx: &mut Tx, agent: Option<&str>, host: Option<&str>) {
    let target = s
        .review
        .selected_pull()
        .filter(|_| s.review.open)
        .map(|p| p.key.as_str())
        .unwrap_or("fixture");
    let mut d = Dialog::new(target, s.snapshot.connection_epoch);
    d.origin = tx.focused().map(str::to_owned);
    d.host = host
        .or_else(|| agent.map(collie::server_id::server_of))
        .or_else(|| s.hq_worker.as_ref().map(|w| w.primary_server()))
        .unwrap_or("")
        .to_owned();
    d.native.enabled = s
        .hq_worker
        .as_ref()
        .is_some_and(|w| w.supports_flock(&d.host));
    d.native.parity = d.native.enabled;
    if let Some(a) = agent.and_then(|id| s.attention.agents.iter().find(|a| a.id == id)) {
        d.native.repo = TextEdit::new(&a.cwd);
    }
    d.owner = agent.map(|id| collie::server_id::local(id).to_owned());
    s.workflows = Some(d);
    list(s, tx);
    tx.focus_when_shown("flow-close", tx.by_keys());
}
pub(super) fn close(s: &mut State, tx: &mut Tx) {
    if let Some(d) = s.workflows.take() {
        s.trails.refresh();
        tx.focus_when_shown(d.origin.as_deref().unwrap_or("show-finder"), tx.by_keys())
    }
}
pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(d) = &mut s.workflows else {
        return false;
    };
    if d.epoch != s.snapshot.connection_epoch {
        d.pending = None;
        let msg = "Connection changed. Reopen Workflows.";
        if d.error.as_deref() == Some(msg) {
            return false;
        }
        d.error = Some(msg.into());
        return true;
    }
    if let Some(rx) = &d.pending {
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                tx.wake_after(Duration::from_millis(80));
                return false;
            }
            Ok(Ok(v)) => {
                if v["feed"].is_object() {
                    s.flow_watch.baseline(&d.host, &v["feed"]);
                }
                if v["id"].is_string() && v["state"].is_string() && !busy(&v) {
                    s.flow_watch.seen(&d.host, &v);
                }
                d.receive(v)
            }
            Ok(Err(e)) => d.error = Some(e),
            Err(_) => d.error = Some("Connection closed".into()),
        }
        d.pending = None;
        if d.error.is_some() && d.reading && d.retries < 4 {
            d.retries += 1;
            let delay = Duration::from_secs(1 << d.retries);
            d.next = Instant::now() + delay;
            tx.wake_after(delay);
            return true;
        }
        if d.catalog.is_object()
            && let Some(q) = d.native.take_epic_request()
        {
            send(s, tx, q);
            return true;
        }
        if d.catalog.is_object()
            && let Some(id) = d.open_id.take()
        {
            let action = if id.starts_with("flock-plan-") {
                "flock_plan"
            } else if id.starts_with("feature-") {
                "feature_inspect"
            } else if id.starts_with("epic-") {
                "epic_inspect"
            } else if id.starts_with("proposal-") {
                "proposal"
            } else {
                "inspect"
            };
            send(s, tx, json!({"action":action,"id":id}));
            return true;
        }
        if d.error.is_none()
            && let Some(q) = d.native.requested_operation()
        {
            send(s, tx, q);
            return true;
        }
        if (plan::active(d) || d.native.approval())
            && let Some(deadline) = d.deadline
        {
            tx.wake_after(deadline.saturating_duration_since(Instant::now()));
        }
        if busy(&d.detail) || d.native.busy() {
            tx.wake_after(Duration::from_millis(710))
        }
        return true;
    }
    if (plan::active(d) || d.native.approval())
        && !d.expired
        && let Some(deadline) = d.deadline
    {
        if Instant::now() >= deadline {
            d.expired = true;
            return true;
        }
        tx.wake_after(deadline.saturating_duration_since(Instant::now()));
    }
    if d.native.busy() && (d.error.is_none() || d.reading && d.retries < 4) {
        if Instant::now() >= d.next {
            let q = d.native.inspect();
            send(s, tx, q)
        } else {
            tx.wake_after(d.next.saturating_duration_since(Instant::now()))
        }
        return false;
    }
    if busy(&d.detail) && (d.error.is_none() || d.reading && d.retries < 4) {
        if Instant::now() >= d.next {
            let q = json!({"action":"inspect","id":d.detail["id"],"since":d.detail["revision"]});
            send(s, tx, q)
        } else {
            tx.wake_after(d.next.saturating_duration_since(Instant::now()))
        }
    }
    false
}
fn heading(title: impl Into<String>) -> El {
    text(title.into())
        .font(font(14., 620.))
        .color(color(theme::TEXT))
        .wrap()
}
fn buttons() -> El {
    row().w_full().flex_wrap().items_center().gap(6.)
}
fn edit(s: &mut State, q: V) {
    if let Some(d) = &mut s.workflows {
        d.editor = Some(editor::Editor::from(q));
        d.error = None
    }
}
fn run_rows(mut body: El, d: &Dialog, h: f32, runs: &V, limit: usize) -> El {
    for run in runs.as_array().into_iter().flatten().take(limit) {
        let id = run["id"].clone();
        let when = run["created"]
            .as_i64()
            .and_then(|at| time::OffsetDateTime::from_unix_timestamp(at).ok())
            .map(|t| {
                format!(
                    "{:02}/{:02} {:02}:{:02} UTC",
                    t.month() as u8,
                    t.day(),
                    t.hour(),
                    t.minute()
                )
            })
            .unwrap_or_default();
        let here = d.owner.is_some() && run["owner"] == d.owner.as_deref().unwrap_or("");
        let title = format!("{} · {}", plan::program(run), plan::target(run));
        let full = value(&id);
        let suffix = full
            .strip_prefix("feature-")
            .or_else(|| full.strip_prefix("epic-"))
            .unwrap_or(full);
        let id_label = format!("{suffix:.8}");
        let details = format!(
            "{}{} · {}{}",
            if here { "This task · " } else { "" },
            when,
            value(&run["profile"]),
            run["head"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| format!(" · {s:.9}"))
                .unwrap_or_default()
        );
        let state = value(&run["state"]);
        let caption = format!("{title} · {state} · {details} · {id_label}");
        let summary = col()
            .grow(1.)
            .min_w(0.)
            .gap(4.)
            .child(
                text(&title)
                    .font(font(14., 560.))
                    .color(color(theme::TEXT))
                    .truncate()
                    .help_when_truncated(&title),
            )
            .child(label(&details).truncate().help_when_truncated(&details));
        let status = col()
            .gap(4.)
            .child(
                label(state).color(color(if matches!(state, "failed" | "interrupted") {
                    theme::ERROR_TEXT
                } else {
                    theme::TEXT
                })),
            )
            .child(label(&id_label).help(format!("Run {}", value(&id))));
        let action = if value(&id).starts_with("feature-") {
            "feature_inspect"
        } else if value(&id).starts_with("epic-") {
            "epic_inspect"
        } else {
            "inspect"
        };
        body = body.child(
            chrome_button(&format!("flow-{id}"), "", false, move |s, tx| {
                send(s, tx, json!({"action":action,"id":id}))
            })
            .w_full()
            .min_w(0.)
            .h(h.max(52.))
            .px(4.)
            .gap(8.)
            .label(&caption)
            .help(&caption)
            .child(summary)
            .child(status),
        );
    }
    body
}
// Each synchronous batch consumes prior results. Nodes in a row can run in
// parallel and the next row cannot start until the entire batch settles.
fn branches(steps: &[V], expanded: Option<usize>, h: f32) -> El {
    let mut tree = col().w_full().gap(5.);
    let mut offset = 0;
    for group in steps.chunk_by(|a, b| a["batch"] == b["batch"]) {
        if offset > 0 {
            tree = tree.child(label(format!("↓  Phase {}", group[0]["batch"])));
        }
        let mut nodes = buttons();
        for (j, step) in group.iter().enumerate() {
            let i = offset + j;
            let name = step["lens"]
                .as_str()
                .unwrap_or_else(|| value(&step["role"]));
            let state = if step["reused"] == true {
                "reused"
            } else {
                value(&step["state"])
            };
            let selected = expanded == Some(i);
            let title = format!("{name} · {state}");
            let mark = match state {
                "complete" => Some(controls::action_icon(ActionIcon::Check, color(theme::DONE))),
                "failed" => Some(controls::action_icon(
                    ActionIcon::Close,
                    color(theme::ERROR_TEXT),
                )),
                _ => None,
            };
            let mut node = chrome_button(&format!("flow-node-{i}"), "", selected, move |s, _| {
                s.workflows.as_mut().unwrap().expanded = (!selected).then_some(i)
            })
            .h(h)
            .label(&title)
            .help(&title)
            .gap(5.);
            if !selected {
                node = node.fill(color(theme::FIELD));
            }
            let caption = if mark.is_some() { name } else { &title };
            nodes = nodes.child(
                node.children(mark).child(
                    text(caption.to_owned())
                        .font(crate::ui::type_scale::control())
                        .color(color(match state {
                            "failed" => theme::ERROR_TEXT,
                            "running" => theme::LINK,
                            _ => theme::TEXT,
                        })),
                ),
            );
        }
        tree = tree.child(nodes);
        offset += group.len();
    }
    tree
}

fn code(source: &str) -> El {
    text(source.to_owned())
        .font(crate::ui::mono())
        .color(color(theme::TEXT))
        .wrap()
        .padding(8.)
        .fill(color(theme::FIELD))
}
fn detail(d: &Dialog, h: f32, touch: bool) -> El {
    let v = &d.detail;
    let mut body = col()
        .gap(9.)
        .w_full()
        .child(heading(format!(
            "{} · {}",
            plan::program(v),
            plan::target(v)
        )))
        .child(label(format!("{} · {}", value(&v["profile"]), plan::limits(v))).wrap());
    if v["evaluate"].is_string() {
        body = body.child(heading(format!(
            "Frozen comparison · {:.12}",
            value(&v["pin"]["digest"])
        )));
    }
    for (provider, cap) in v["provider_calls"].as_object().into_iter().flatten() {
        let unit = if cap == 1 { "call" } else { "calls" };
        body = body.child(label(format!("{provider} · up to {cap} {unit}")).wrap());
    }
    if busy(v) {
        body = body.child(
            buttons()
                .child(controls::activity_ring(14., color(theme::ACCENT), None))
                .child(heading(format!(
                    "{} · {}",
                    value(&v["state"]),
                    value(&v["phase"])
                )))
                .child(
                    controls::icon_button(
                        "flow-stop",
                        "Stop workflow",
                        ActionIcon::Stop,
                        touch,
                        |s, tx| {
                            let id = s.workflows.as_ref().unwrap().detail["id"].clone();
                            send(s, tx, json!({"action":"cancel","id":id}))
                        },
                    )
                    .disabled(v["state"] == "cancelling" || d.pending.is_some() && !d.reading),
                ),
        )
    } else if !v["state"].is_null() {
        body = body.child(heading(value(&v["state"])))
    }
    if v["fixture"] == true {
        body = body.child(label("Practice run · simulated responses, no provider usage").wrap())
    }
    body = body.children(plan::scope(v));
    body = report::render(body, d, h);
    body = report::usage(body, v, d.run_time());
    if let Some(n) = v["program_version"].as_u64() {
        body = body.child(label(format!("Program revision {n}")));
    }
    if v["report"].is_object()
        && v["fixture"] != true
        && matches!(value(&v["program"]), "quick" | "full")
    {
        if v["input"]["review"].is_object() {
            let id = v["id"].clone();
            body = body.child(
                buttons().child(
                    chrome_button(
                        "flock-report",
                        "Review findings and draft",
                        false,
                        move |s, tx| send(s, tx, json!({"action":"review_report","id":id})),
                    )
                    .h(h),
                ),
            );
        }
        body = activity::evaluation(body, d, h);
    }
    let steps = v["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
    let parallel = steps
        .windows(2)
        .any(|pair| pair[0]["batch"] == pair[1]["batch"]);
    if parallel {
        body = body.child(
            buttons()
                .key("flow-step-view")
                .child(
                    chrome_button("flow-graph", "Branches", d.graph, |s, _| {
                        s.workflows.as_mut().unwrap().graph = true
                    })
                    .h(h),
                )
                .child(
                    chrome_button("flow-steps", "Steps", !d.graph, |s, _| {
                        s.workflows.as_mut().unwrap().graph = false
                    })
                    .h(h),
                ),
        );
        if d.graph {
            body = body.child(branches(steps, d.expanded, h));
        }
    }
    let mut batch = 0;
    for (i, step) in v["steps"].as_array().into_iter().flatten().enumerate() {
        let group = step["batch"].as_u64().unwrap_or(0);
        if group != batch && v["program"] != "quick" && !(parallel && d.graph) {
            let width = v["steps"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|x| x["batch"] == group)
                .count();
            let title = if batch == 0 {
                format!("Phase {group} · {width} branches")
            } else {
                format!("Phase {batch} → {group} · {width} branches")
            };
            body = body.child(heading(title).key(format!("flow-phase-{group}")));
            batch = group;
        }
        let selected = d.expanded == Some(i);
        let elapsed = step["finished"]
            .as_i64()
            .or_else(|| (step["state"] == "running").then(|| d.run_time() as i64))
            .zip(step["started"].as_i64())
            .map(|(a, b)| format!(" · {}s", a.saturating_sub(b).max(0)))
            .unwrap_or_default();
        if !parallel || !d.graph || selected {
            body = body.child(
                chrome_button(
                    &format!("flow-step-{i}"),
                    &format!(
                        "{}   {} {} · {}{elapsed}",
                        i + 1,
                        value(&step["role"]),
                        value(&step["lens"]),
                        if step["reused"] == true {
                            "reused"
                        } else {
                            value(&step["state"])
                        }
                    ),
                    selected,
                    move |s, _| s.workflows.as_mut().unwrap().expanded = (!selected).then_some(i),
                )
                .h(h),
            );
        }
        if selected {
            let route = step
                .get("route")
                .unwrap_or(&v["routes"][value(&step["role"])]);
            let usage = if step["reused"] == true || v["fixture"] == true {
                "No new usage".to_owned()
            } else if step["usage"].is_object() {
                format!(
                    "{} in · {} out",
                    step["usage"]["input"], step["usage"]["output"]
                )
            } else {
                "Usage unknown".to_owned()
            };
            body = body.child(
                label(format!(
                    "{} / {} / {} · {usage}",
                    value(&route["provider"]),
                    model_label(route, &v["models"], &step["usage"]["model"]),
                    value(&route["effort"])
                ))
                .wrap(),
            );
            if let Some(task) = step["task"].as_str() {
                body = body.child(heading("Instruction")).child(label(task).wrap());
            }
            if !step["data"].is_null() {
                body = body
                    .child(heading("Input"))
                    .child(code(&serde_json::to_string_pretty(&step["data"]).unwrap()));
            }
            if !step["output"].is_null() {
                body = body.child(heading("Output")).child(code(
                    &serde_json::to_string_pretty(&step["output"]).unwrap(),
                ));
            }
        }
        for gap in step["output"]["gaps"].as_array().into_iter().flatten() {
            body = body.child(label(format!("Coverage gap · {}", value(gap))).wrap())
        }
        if let Some(e) = step["error"].as_str() {
            let role = value(&step["role"]);
            let route = step.get("route").unwrap_or(&v["routes"][role]);
            let error = if v["fixture"] != true && e.ends_with("returned an error.") {
                format!(
                    "{} could not finish the {role} step. Check the host's CLI login, access to {} at {} effort and available usage.",
                    value(&route["provider"]),
                    value(&route["model"]),
                    value(&route["effort"])
                )
            } else {
                format!("{role} · {e}")
            };
            body = body.child(label(error).wrap())
        }
    }
    if busy(v) {
        body
    } else {
        plan::reruns(body, d, h)
    }
}
pub(super) fn view(s: &State, bounds @ [_, _, w, h]: [f32; 4], touch: bool) -> Option<El> {
    let d = s.workflows.as_ref()?;
    let size = if touch { 44. } else { 32. };
    let title = if d.native.enabled {
        "Trails"
    } else {
        "Workflows"
    };
    let mut header = controls::dialog_header(title, false, touch);
    if d.native.active() || d.detail.is_object() || d.editor.is_some() || d.comparison.is_object() {
        header = header.child(controls::icon_button(
            "flow-back",
            "Back",
            ActionIcon::Back,
            touch,
            back,
        ))
    } else {
        header = header.child(controls::icon_button(
            "flow-reload",
            "Refresh workflows",
            ActionIcon::Refresh,
            touch,
            catalog::refresh,
        ))
    }

    let data = if d.native.active() {
        &d.native.data
    } else {
        &d.detail
    };
    if !d.native.approval()
        && !plan::active(d)
        && data["state"].is_string()
        && data["dryRun"] != true
        && let Some(id) = data["id"].as_str()
    {
        let host = d.host.clone();
        let id = id.to_owned();
        header = header.child(controls::icon_button(
            "flow-trail",
            "Open execution in Trails",
            ActionIcon::Layers,
            touch,
            move |s, tx| {
                close(s, tx);
                crate::trails_ui::open(s, tx, &host, Some(&id));
            },
        ));
    }
    if let Some(owner) = d.detail["owner"].as_str() {
        let id = collie::server_id::qualify(&d.host, owner);
        if s.attention
            .agents
            .iter()
            .any(|a| a.id == id && a.archived_at.is_none())
        {
            header = header.child(controls::icon_button(
                "wf-origin",
                "Open originating task",
                ActionIcon::Terminal,
                touch,
                move |s, tx| {
                    if let Some(target) = s
                        .attention
                        .agents
                        .iter()
                        .find(|a| a.id == id && a.archived_at.is_none())
                        .map(|a| a.target.clone())
                    {
                        close(s, tx);
                        s.reveal_terminal(&target, tx);
                    }
                },
            ));
        }
    }
    header = header.child(controls::close_button("flow-close", touch, close));
    let mut content = if d.native.active() {
        col().w_full().child(flock::detail(d, size, touch))
    } else if d.comparison.is_object() {
        activity::comparison(&d.comparison, size)
    } else if let Some(e) = &d.editor {
        editor::view(e, size, d)
    } else if plan::active(d) {
        plan::view(d, size)
    } else if d.detail.is_object() {
        detail(d, size, touch)
    } else if d.catalog.is_null() && d.history.is_null() {
        col().child(label("Connecting to Collie Server…"))
    } else {
        catalog::view(d, size, touch)
    };
    if d.native.active() && d.pending.is_some() && !d.reading {
        content = content.disabled(true);
        header = header.child(controls::activity_ring(14., color(theme::ACCENT), None));
    }
    if let Some(e) = &d.error
        && !plan::active(d)
        && d.editor.is_none()
    {
        content = col().w_full().gap(8.).child(label(e).wrap()).child(content)
    }
    Some(
        form_overlay("flow-overlay", bounds).child(
            controls::dialog("flow-dialog", title, theme::PANEL)
                .modal_tx(true, close)
                .w((w - 24.).clamp(0., 650.))
                .max_h((h - 24.).clamp(0., 740.))
                .child(header)
                .child(divider())
                .child(
                    col()
                        .key("flow-scroll")
                        .w_full()
                        .min_h(0.)
                        .shrink()
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(
                            content
                                .key(if d.native.active() {
                                    d.native.key()
                                } else if d.comparison.is_object() {
                                    "wf-comparison"
                                } else if d.editor.is_some() {
                                    "wf-edit"
                                } else if d.detail.is_null() {
                                    match d.page {
                                        Page::Run => "wf-home",
                                        Page::Library => "wf-catalog",
                                        Page::History => "wf-results",
                                    }
                                } else if d.detail["id"].is_null() {
                                    "wf-preview"
                                } else if busy(&d.detail) {
                                    "wf-running"
                                } else {
                                    d.detail["id"].as_str().unwrap_or("wf-report")
                                })
                                .padding(16.),
                        ),
                )
                .children(
                    (plan::active(d) || d.editor.is_some())
                        .then(|| divider().key("wf-footer-rule")),
                )
                .children(flock::footer(d, size))
                .children(plan::active(d).then(|| plan::footer(d, size).key("wf-approval")))
                .children(
                    d.editor
                        .is_some()
                        .then(|| editor::footer(d, size).key("wf-save-footer")),
                ),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_routes_name_the_release_they_use() {
        let route = |provider, model| json!({"provider":provider,"model":model,"effort":"high"});
        let table =
            json!({"codex/astra-latest/high":"gpt-6.3-astra","claude/opus-latest/high":"opus"});
        let none = V::Null;
        let cases = [
            (
                route("codex", "astra-latest"),
                &none,
                "astra-latest → gpt-6.3-astra",
            ),
            (route("claude", "opus-latest"), &none, "opus-latest"),
            (route("codex", "gpt-6.2-astra"), &none, "gpt-6.2-astra"),
        ];
        for (r, used, expected) in cases {
            assert_eq!(model_label(&r, &table, used), expected);
        }
        let step =
            json!({"provider":"claude","model":"opus","requested":"opus-latest","effort":"high"});
        let used = json!("claude-opus-5-5");
        assert_eq!(
            model_label(&step, &V::Null, &used),
            "opus-latest → claude-opus-5-5"
        );
        let pinned = json!({"provider":"codex","model":"gpt-6.3-astra","requested":"astra-latest","effort":"high"});
        assert_eq!(
            model_label(&pinned, &V::Null, &V::Null),
            "astra-latest → gpt-6.3-astra"
        );
        assert_eq!(
            model_label(&route("claude", "opus"), &V::Null, &used),
            "opus → claude-opus-5-5"
        );
    }
}
