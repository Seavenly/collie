//! Trails is a reader. All writes stay in the existing revision-checked dialog.
mod evidence;
mod feed;
mod feedback;
mod graph;
mod inspector;
mod labels;
pub(crate) use labels::status;
mod runs;
use crate::{
    State, theme,
    ui::{
        chrome_button, color,
        controls::{self, ActionIcon},
        divider, font, form_field, label, primary_button,
    },
};
use collie::server_api::{
    task_cleanup::Pending,
    trails::{Address, Node, Run, Trace},
};
pub(crate) use feed::{available, poll};
use rune::{El, ScrollSpec, TextEdit, Tx, col, el, row, text};
#[cfg(feature = "desktop")]
pub(crate) use runs::verify_history_anchor;
use serde_json::{Value as V, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
enum Pane {
    #[default]
    Runs,
    Execution,
    Details,
}
#[derive(Default, Clone, Copy, PartialEq)]
enum Layout {
    Single,
    Split,
    #[default]
    Wide,
}

impl Layout {
    fn for_width(width: f32) -> Self {
        if width < 740. {
            Self::Single
        } else if width < 950. {
            Self::Split
        } else {
            Self::Wide
        }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Location {
    #[serde(default)]
    checkpoints: bool,
    #[serde(default)]
    completed: bool,
    #[serde(default)]
    preview: Option<String>,
    address: Option<Address>,
    node: Option<String>,
    #[serde(skip)]
    locate_step: bool,
    #[serde(skip)]
    visited: Option<Option<[i64; 2]>>,
    #[serde(skip)]
    now_folded: Option<bool>,
    #[serde(skip)]
    changes_open: bool,
    #[serde(skip)]
    from_chat: bool,
    pane: Pane,
    pages: Vec<i64>,
    #[serde(default)]
    folded: std::collections::BTreeSet<String>,
    #[serde(default)]
    expanded: std::collections::BTreeSet<String>,
    #[serde(skip)]
    execution: controls::ListViewport,
    #[serde(skip)]
    panned: std::rc::Rc<std::cell::Cell<bool>>,
    #[serde(skip)]
    details: controls::ListViewport,
}
#[derive(Default, PartialEq, Clone)]
enum Scope {
    #[default]
    Initial,
    Host(String),
    All,
}

pub(crate) fn launch_hosts(s: &State) -> impl Iterator<Item = &str> {
    s.trails.feeds.keys().map(String::as_str).filter(|id| {
        s.trails.scope.includes(id)
            && !s.trails.feeds[*id].changed
            && s.server_worker
                .as_ref()
                .is_some_and(|w| w.supports_workflows(id) || w.supports_flock(id))
    })
}

impl Scope {
    fn host(&self) -> Option<&str> {
        match self {
            Self::Host(host) => Some(host),
            _ => None,
        }
    }

    fn includes(&self, id: &str) -> bool {
        *self == Self::All || self.host() == Some(id)
    }

    fn resolve(&mut self, primary: &str, hosts: &[String]) {
        if *self == Self::Initial
            && let Some(host) = hosts.iter().find(|h| *h == primary).or(hosts.first())
        {
            *self = Self::Host(host.clone());
        }
    }
}

#[derive(Default)]
pub(crate) struct Trails {
    pub(crate) open: bool,
    pub(crate) waiting: usize,
    pub(crate) trace: Option<Trace>,
    location: Location,
    history: Vec<Location>,
    // A removed host leaves a tombstone so Back cannot consume an older visit.
    visits: Vec<Option<Visit>>,
    expanded_runs: std::collections::BTreeSet<(String, String)>,
    feeds: BTreeMap<String, feed::Feed>,
    suspended: BTreeMap<String, feed::Suspended>,
    choose_run: bool,
    detail: feed::Read,
    evidence: feed::Read,
    body: Option<evidence::Evidence>,
    technical: bool,
    epoch: u64,
    scope: Scope,
    query: TextEdit,
    repo: TextEdit,
    profile: TextEdit,
    kind: String,
    state: String,
    filters: bool,
    list: controls::ListViewport,
    linear: bool,
    runs_height: f32,
    last_tick: u64,
    map_size: [f32; 2],
    stages: graph::stages::Strip,
    hide_runs: bool,
    hide_details: bool,
    detail_size: crate::pane_resize::PaneSize,
    detail_width: Option<u16>,
    paused: bool,
    layout: std::cell::Cell<Layout>,
    search_at: Option<Instant>,
}
impl Trails {
    fn visible(&self, pane: Pane) -> bool {
        match self.layout.get() {
            Layout::Single => self.location.pane == pane,
            Layout::Split => pane == Pane::Execution || self.location.pane == pane,
            Layout::Wide => match pane {
                Pane::Runs => !self.hide_runs,
                Pane::Execution => true,
                Pane::Details => !self.hide_details,
            },
        }
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn has_evidence(&self) -> bool {
        self.body.is_some()
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn evidence_text(&self) -> Option<&str> {
        self.body.as_ref().map(|e| e.text.as_str())
    }
    pub(crate) fn refresh(&mut self) {
        self.detail = Default::default();
        for saved in self.suspended.values_mut() {
            saved.probe = Default::default();
        }
        for feed in self.feeds.values_mut() {
            feed.read = Default::default();
        }
    }
    pub(crate) fn at_run(&self, host: &str, id: &str) -> bool {
        self.location
            .address
            .as_ref()
            .is_some_and(|a| a.host == host && a.id == id)
    }
    pub(crate) fn showing(&self, host: &str, id: &str) -> bool {
        self.open
            && self
                .location
                .address
                .as_ref()
                .is_some_and(|a| a.host == host && a.id == id)
    }

    pub(crate) fn short_search(&self, keyboard: bool, height: f32) -> bool {
        keyboard && self.location.pane == Pane::Runs && height < 144.
    }
    fn reset_node(&mut self, key: Option<String>) {
        if self.location.node != key {
            self.location.details = Default::default();
        }
        self.location.node = key;
        self.body = None;
        self.evidence = Default::default();
    }
    fn load(&mut self, location: Location) {
        self.trace = None;
        self.detail = Default::default();
        self.reset_node(None);
        self.paused = location.node.is_some() || !location.pages.is_empty();
        self.location = location;
    }
    fn select(&mut self, address: Address, child: bool) {
        self.choose_run = false;
        if child {
            if self.history.len() >= 32 {
                self.history.remove(0);
            }
            self.history.push(std::mem::take(&mut self.location));
        } else {
            self.history.clear();
        }
        self.load(Location {
            address: Some(address),
            pane: Pane::Execution,
            ..Default::default()
        });
    }
    fn focus(&self) -> Option<&Node> {
        let trace = self.trace.as_ref()?;
        if let Some(key) = &self.location.node {
            return trace.nodes.iter().find(|n| &n.key == key);
        }
        if self.location.checkpoints {
            trace.nodes.last()
        } else {
            trace.focus()
        }
    }
    fn reveal_key(&self, key: &str) -> String {
        if !self.location.checkpoints && !self.linear && self.map_size[0] >= graph::MAP_MIN {
            format!("trail-card-{key}")
        } else {
            format!("trail-node-{key}")
        }
    }
    fn reveal(&self, tx: &mut Tx) {
        if let Some(n) = self.focus() {
            tx.scroll_center_in_instant("trail-graph", self.reveal_key(&n.key));
        }
    }
    fn pane(&mut self, pane: Pane, tx: &mut Tx) {
        if self.layout.get() == Layout::Wide {
            if pane == Pane::Details {
                self.hide_details = false;
            }
            if pane == Pane::Runs {
                self.hide_runs = false;
            }
        }
        self.location.pane = pane;
        if self.layout.get() != Layout::Wide {
            let (key, offset) = match pane {
                Pane::Runs => ("trail-list", self.list.offset()),
                Pane::Execution => ("trail-graph", self.location.execution.offset()),
                Pane::Details => ("trail-inspector", self.location.details.offset()),
            };
            tx.scroll_to_instant(key, 0., offset);
            if pane == Pane::Execution
                && !self.paused
                && let Some(n) = self.focus()
            {
                tx.scroll_into_view_in(key, self.reveal_key(&n.key));
            }
        }
        tx.focus_when_shown(
            match pane {
                Pane::Runs => "trails-query",
                Pane::Execution if feedback::missing_host(self).is_some() => {
                    "trail-status-execution"
                }
                Pane::Execution => "trail-graph",
                Pane::Details if self.trace.is_none() => "trail-status-details",
                Pane::Details => "trail-inspector",
            },
            tx.by_keys(),
        );
    }
}
fn report_action(s: &mut State, tx: &mut Tx, copy: bool) {
    let Some(address) = s.trails.location.address.clone() else {
        return;
    };
    report_version(s, tx, &address.host, &address.id, copy);
}

fn report_version(s: &mut State, tx: &mut Tx, host: &str, id: &str, copy: bool) {
    let Some(url) = crate::command_ui::references::url(
        s,
        host,
        collie_protocol::reference::Entity::TrailReport(id),
    ) else {
        crate::command_ui::navigation::set_feedback(s, "Reconnect to the review host.".into(), tx);
        return;
    };
    if copy {
        crate::command_ui::navigation::copy_with_feedback(
            s,
            url,
            "Copied",
            "Report link copied",
            tx,
        );
    } else {
        crate::command_ui::references::open(s, &url, tx);
    }
}

pub(crate) fn report_started(s: &mut State, tx: &mut Tx) {
    let t = &mut s.trails;
    t.refresh();
    t.location.pages.clear();
    t.location.folded.remove("report");
    t.reset_node(Some("report".into()));
    t.paused = true;
    t.location.panned.set(false);
    t.pane(Pane::Details, tx);
    tx.scroll_to_instant("trail-inspector", 0., 0.);
    t.reveal(tx);
}

fn open_report(s: &mut State, tx: &mut Tx) {
    report_action(s, tx, false);
}

struct Visit {
    epic: crate::epic_ui::ReturnVisit,
    list: controls::ListViewport,
    expanded_runs: std::collections::BTreeSet<(String, String)>,
    query: TextEdit,
    repo: TextEdit,
    profile: TextEdit,
    kind: String,
    state: String,
    filters: bool,
    pages: BTreeMap<String, Vec<i64>>,
    linear: bool,
    location: Location,
    history: Vec<Location>,
    scope: Scope,
    paused: bool,
    origin: Option<crate::command_ui::navigation::Layout>,
}
pub(crate) fn from_epic(s: &mut State, tx: &mut Tx, host: &str, id: &str) {
    let epic = s.epic_return_visit(host);
    let t = &mut s.trails;
    if t.visits.len() >= 32 {
        t.visits.remove(0);
    }
    t.visits.push(Some(Visit {
        epic,
        list: std::mem::take(&mut t.list),
        expanded_runs: t.expanded_runs.clone(),
        query: std::mem::take(&mut t.query),
        repo: std::mem::take(&mut t.repo),
        profile: std::mem::take(&mut t.profile),
        kind: std::mem::take(&mut t.kind),
        state: std::mem::take(&mut t.state),
        filters: std::mem::take(&mut t.filters),
        pages: t
            .feeds
            .iter()
            .map(|(h, f)| (h.clone(), f.pages.clone()))
            .collect(),
        linear: t.linear,
        location: std::mem::take(&mut t.location),
        history: std::mem::take(&mut t.history),
        scope: t.scope.clone(),
        paused: t.paused,
        origin: s.trails_origin.take(),
    }));
    t.search();
    s.show_trails(tx);
    let t = &mut s.trails;
    t.scope = Scope::Host(host.to_owned());
    t.select(
        Address {
            host: host.to_owned(),
            id: id.to_owned(),
        },
        false,
    );
    t.location.from_chat = true;
}
pub(crate) fn return_to_epic(s: &mut State, tx: &mut Tx) {
    if let Some(frame) = s.trails.visits.pop() {
        let Some(visit) = frame else {
            s.trails.visits.clear();
            s.restore_trails(tx);
            s.trails.pane(Pane::Runs, tx);
            tx.announce(
                "The original host changed. Choose a Trail to continue.",
                rune::LiveRegion::Polite,
            );
            return;
        };
        let t = &mut s.trails;
        t.load(visit.location);
        t.list = visit.list;
        t.expanded_runs = visit.expanded_runs;
        t.history = visit.history;
        t.scope = visit.scope;
        t.query = visit.query;
        t.repo = visit.repo;
        t.profile = visit.profile;
        t.kind = visit.kind;
        t.state = visit.state;
        t.filters = visit.filters;
        t.linear = visit.linear;
        t.search();
        for (host, pages) in visit.pages {
            if let Some(f) = t.feeds.get_mut(&host) {
                f.pages = pages
            }
        }
        t.paused = visit.paused;
        s.trails_origin = visit.origin;
        s.restore_epic_visit(visit.epic, tx);
    } else {
        s.show_epic(tx)
    }
}

pub(crate) fn open(s: &mut State, tx: &mut Tx, host: &str, id: Option<&str>) {
    s.show_trails(tx);
    let t = &mut s.trails;
    t.choose_run = false;
    t.scope = Scope::Host(host.into());
    t.clear_search();
    t.history.clear();
    t.load(Location::default());
    if let Some(id) = id {
        t.select(
            Address {
                host: host.into(),
                id: id.into(),
            },
            false,
        );
    }
}
pub(crate) fn open_reference(
    s: &mut State,
    tx: &mut Tx,
    host: &str,
    id: &str,
    step: Option<String>,
) {
    let from_chat = crate::chat::visible(s) || crate::chat::archive_visible(s);
    open(s, tx, host, Some(id));
    s.trails.location.from_chat = from_chat;
    if let Some(key) = step {
        if key.starts_with("history-") {
            s.trails.select(
                Address {
                    host: host.into(),
                    id: id.into(),
                },
                true,
            );
            s.trails.location.checkpoints = true;
        }
        s.trails.reset_node(Some(key));
        s.trails.location.completed = true;
        s.trails.location.locate_step = true;
        s.trails.paused = true;
        tx.focus_when_shown("trail-graph", true);
    }
}

pub(crate) fn resume(s: &State) -> V {
    let t = &s.trails;
    json!({"host":t.scope.host(),"allHosts":t.scope == Scope::All,"location":t.location,"linear":t.linear,"history":t.history})
}
pub(crate) fn restore(s: &mut State, v: V, _tx: &mut Tx) {
    let t = &mut s.trails;
    let scope = if let Some(host) = v["host"].as_str() {
        Scope::Host(host.to_owned())
    } else if v["allHosts"] == true {
        Scope::All
    } else {
        Scope::Initial
    };
    if t.scope != scope {
        t.scope = scope;
        t.clear_search();
    }
    t.linear = v["linear"] == true;
    t.history = serde_json::from_value(v["history"].clone()).unwrap_or_default();
    t.load(serde_json::from_value(v["location"].clone()).unwrap_or_default());
}
fn track_focus(pane: Pane) -> impl Fn(&mut State, bool, &mut Tx) {
    move |s, focused, tx| {
        if focused && s.trails.layout.get() == Layout::Wide {
            s.trails.location.pane = pane;
        }
        tx.live_only();
    }
}

#[cfg(collie_webview)]
pub(crate) fn focus_after_report(s: &mut State, tx: &mut Tx) {
    let pane = s.trails.location.pane;
    s.trails.pane(pane, tx);
}

// Directional shortcuts stop at the edges. Keep forward cycling separate
// so Ctrl-A O can still reach search and wrap from Details to Runs.
pub(crate) fn move_focus(s: &mut State, right: bool, tx: &mut Tx) {
    let t = &mut s.trails;
    #[cfg(collie_webview)]
    if s.html.in_trails() {
        if !right && t.layout.get() == Layout::Wide {
            focus_run(t, tx);
        } else if right {
            tx.focus_when_shown("show-terminal", true);
        }
        return;
    }
    // Clicking a graph node can display its details without moving focus.
    let pane = match tx.focused() {
        Some("trail-graph") => Pane::Execution,
        Some(key) if key.starts_with("trail-node-") => Pane::Execution,
        _ => t.location.pane,
    };
    match (pane, right) {
        (Pane::Execution, false) => focus_run(t, tx),
        (Pane::Execution, true) => t.pane(Pane::Details, tx),
        (Pane::Runs, true) | (Pane::Details, false) => t.pane(Pane::Execution, tx),
        _ => {}
    }
}

fn focus_run(t: &mut Trails, tx: &mut Tx) {
    t.pane(Pane::Runs, tx);
    // Only focus a row present on this page. If a filter hides the selected
    // run, leave focus on search rather than copying an unrelated result.
    if let Some(a) = &t.location.address
        && t.sorted().iter().any(|(host,r)| *host == a.host && r.id == a.id)
    {
        let key = runs::run_key(&a.host, &a.id);
        tx.focus_when_shown(&key, true);
        tx.scroll_into_view_in("trail-list", key);
    }
}

pub(crate) fn cycle_focus(s: &mut State, tx: &mut Tx) {
    #[cfg(collie_webview)]
    if s.html.in_trails() {
        let runs = s.trails.layout.get() == Layout::Wide && !s.trails.hide_runs;
        let in_list = tx.focused().is_some_and(|key| key.starts_with("trail"));
        tx.focus_when_shown(
            if runs && !in_list {
                "trails-query"
            } else {
                "show-terminal"
            },
            true,
        );
        return;
    }
    let t = &mut s.trails;
    t.pane(
        match t.location.pane {
            Pane::Runs => Pane::Execution,
            Pane::Execution => Pane::Details,
            Pane::Details => Pane::Runs,
        },
        tx,
    )
}
fn parent(t: &mut Trails, tx: &mut Tx) {
    if let Some(location) = t.history.pop() {
        t.load(location);
        t.pane(t.location.pane, tx);
    }
}
pub(crate) fn back(s: &mut State, tx: &mut Tx) -> bool {
    #[cfg(collie_webview)]
    if s.html.in_trails() {
        crate::local_html::return_to_terminal(s, tx);
        return true;
    }
    let t = &mut s.trails;
    if t.filters && t.visible(Pane::Runs) {
        t.filters = false;
        tx.scroll_to_instant("trail-list", 0., 0.);
    } else if t.layout.get() != Layout::Wide && t.location.pane == Pane::Details {
        t.pane(Pane::Execution, tx);
    } else if !t.history.is_empty() {
        parent(t, tx);
    } else if t.location.from_chat && t.location.pane == Pane::Execution {
        t.location.from_chat = false;
        return false;
    } else if t.layout.get() != Layout::Wide && t.location.pane == Pane::Execution {
        t.pane(Pane::Runs, tx);
    } else {
        return false;
    }
    true
}
impl Location {
    fn expand(&mut self, key: &str) {
        self.folded.remove(key);
        self.expanded.insert(key.to_owned());
    }
}

fn run_name(run: &Run) -> String {
    if run.kind != "feature" {
        return run.title.clone();
    }
    let goal = run.title.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = if run.story.is_empty() || goal.starts_with(&run.story) {
        goal
    } else {
        labels::pair(&run.story, &goal)
    };
    let Some((end, _)) = name.char_indices().nth(56) else {
        return name;
    };
    let prefix = &name[..end];
    let short = prefix.rsplit_once(' ').map_or(prefix, |(s, _)| s);
    format!("{short}…")
}

fn heading(title: &str) -> El {
    text(title.split_whitespace().collect::<Vec<_>>().join(" "))
        .font(font(15., 600.))
        .color(color(theme::TEXT))
        .min_w(0.)
        .truncate()
        .help_when_truncated(title)
}
fn ink(state: &str) -> theme::Role {
    match state {
        "failed" | "incomplete" | "error" | "blocked" | "interrupted" => theme::ERROR_TEXT,
        "built" | "done" | "complete" | "completed" | "passed" | "ok" | "success" => theme::GREEN,
        "waiting" | "held" | "needs-human" | "proposed" => theme::WORKING,
        "running" | "queued" | "approved" | "admitted" => theme::LINK,
        _ => theme::MUTED,
    }
}
fn elapsed(secs: i64) -> String {
    match secs.max(0) {
        n if n >= 3600 => format!("{}h {}m", n / 3600, n / 60 % 60),
        n if n >= 60 => format!("{}m {}s", n / 60, n % 60),
        n => format!("{n}s"),
    }
}
fn bar() -> El {
    row().items_center().gap(5.).px(10.).py(6.).w_full()
}
// The run title and status set the first row height across the three panes.
// The search field and stage navigation share the row immediately below.
fn pane_header(touch: bool) -> El {
    bar().h(if touch { 56. } else { 46. })
}

fn secondary_height(touch: bool) -> f32 {
    if touch { 52. } else { 42. }
}

fn scroll(key: &str) -> El {
    col()
        .key(key)
        .grow(1.)
        .min_h(0.)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}
fn error(msg: &str) -> El {
    label(msg).wrap_anywhere().color(color(theme::ERROR_TEXT))
}
fn line() -> El {
    el().w(1.).h_full().fill(color(theme::BORDER))
}
pub(crate) fn view(s: &State, width: f32, height: f32, touch: bool, keyboard_open: bool) -> El {
    let t = &s.trails;
    let layout = Layout::for_width(width);
    t.layout.set(layout);
    let mut root = col()
        .key("trails-root")
        .label("Trails")
        .focusable(true)
        .w_full()
        .h_full()
        .min_h(0.)
        .fill(color(theme::PANEL));
    // Keep the pane paths stable as the window crosses each breakpoint.
    // Scroll offsets and keyboard focus belong to the pane, not its layout.
    let panes = row().key("trail-panes").grow(1.).min_h(0.).w_full();
    #[cfg(collie_webview)]
    if layout != Layout::Wide && s.html.in_trails() {
        return root.child(panes.child(crate::local_html::view(s, touch)));
    }
    if layout != Layout::Wide {
        // When the keyboard leaves less than one row, reserve the remaining
        // space for the editor and scrollable results until it closes.
        let editing = keyboard_open && t.location.pane == Pane::Runs;
        let mut tabs = controls::segmented_group("Trail panels");
        for (pane, key, title) in [
            (Pane::Runs, "trail-runs", "Runs"),
            (
                Pane::Execution,
                "trail-execution",
                if width < 246. { "Steps" } else { "Execution" },
            ),
            (Pane::Details, "trail-details", "Details"),
        ] {
            tabs = tabs.child(
                controls::segment(
                    "trail-panels",
                    key,
                    title,
                    pane == t.location.pane,
                    touch,
                    move |s, tx| s.trails.pane(pane, tx),
                )
                .min_w(0.)
                .grow(1.),
            );
        }
        if !editing || height >= 230. {
            root = root
                .child(tabs.key("trail-panels").w_full())
                .child(divider().key("trail-separator"));
        }
        if layout == Layout::Split {
            let mut panes = panes;
            let mut center = width;
            // Preserve room for two map columns. Execution can take the
            // entire row without changing the desktop divider preferences.
            let side = (width * 0.34)
                .clamp(254., 310.)
                .min(width - graph::MAP_MIN - 1.);
            if t.visible(Pane::Runs) {
                panes = panes
                    .child(runs::view(s, touch, editing && height < 310., side).w(side))
                    .child(line());
                center -= side + 1.;
            } else if t.visible(Pane::Details) {
                center -= side + 1.;
            }
            panes = panes.child(graph::view(s, center, height, touch).min_w(0.).grow(1.));
            if t.visible(Pane::Details) {
                panes = panes.child(line()).child(inspector::view(s, touch).w(side));
            }
            return root.child(panes);
        }
        return root.child(
            panes.child(
                match t.location.pane {
                    Pane::Runs => runs::view(s, touch, editing && height < 310., width),
                    Pane::Execution => graph::view(s, width, height, touch),
                    Pane::Details => inspector::view(s, touch),
                }
                .h_full()
                .min_h(0.)
                .w_full(),
            ),
        );
    }
    use crate::pane_resize::{self, Edge, Limits};
    let left = if t.hide_runs {
        0.
    } else {
        (width * 0.24).clamp(244., 336.)
    };
    let limits = Limits {
        edge: Edge::Left,
        default: (width * 0.27).clamp(280., 410.) as u16,
        min: 254,
        max: 560,
        content_min: left as u16 + 396,
    };
    let saved = t.detail_width.unwrap_or(limits.default);
    let right = if t.hide_details {
        0.
    } else {
        t.detail_size.size(saved, limits)
    };
    let mut wide = panes.on_layout_tx(|s: &mut State, rect, tx| {
        if !s.trails.detail_size.layout(rect[2]) {
            tx.live_only()
        }
    });
    if !t.hide_runs {
        wide = wide
            .child(runs::view(s, touch, false, left).w(left))
            .child(line());
    }
    #[cfg(collie_webview)]
    if s.html.in_trails() {
        return root.child(wide.child(crate::local_html::view(s, touch)));
    }
    let mut center = width - left - right;
    if !t.hide_runs {
        center -= 1.;
    }
    if !t.hide_details {
        center -= f32::from(pane_resize::DIVIDER_THICKNESS);
    }
    wide = wide.child(graph::view(s, center, height, touch).min_w(0.).grow(1.));
    if !t.hide_details {
        let handle = pane_resize::handle("trail-resize", "Resize step details", limits.edge)
            .on_drag(move |s: &mut State, gesture, tx| {
                let t = &mut s.trails;
                if let Some(w) = t.detail_size.drag(saved, limits, gesture, tx) {
                    t.detail_width = (w != limits.default).then_some(w);
                }
            })
            .on_key(move |s: &mut State, event, tx| {
                let t = &mut s.trails;
                let Some(w) = t.detail_size.keyboard(saved, limits, event) else {
                    return false;
                };
                t.detail_width = (w != limits.default).then_some(w);
                tx.instant();
                true
            });
        wide = wide.child(handle).child(inspector::view(s, touch).w(right));
    }
    root.child(wide)
}
