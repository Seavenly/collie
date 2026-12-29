//! Trails is a reader. All writes stay in the existing revision-checked dialog.
mod feed;
mod graph;
mod inspector;
mod runs;
use crate::{
    State, theme,
    ui::{
        chrome_button, color,
        controls::{self, ActionIcon},
        divider, font, form_field, label, primary_button,
    },
};
use collie::hq::{
    task_cleanup::Pending,
    trails::{Address, Node, Run, Trace},
};
pub(crate) use feed::{available, poll};
use rune::{El, ScrollSpec, TextEdit, Tx, col, el, row, text};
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
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Location {
    address: Option<Address>,
    node: Option<String>,
    pane: Pane,
    pages: Vec<i64>,
    #[serde(default)]
    folded: std::collections::BTreeSet<String>,
    #[serde(skip)]
    execution: controls::ListViewport,
    #[serde(skip)]
    panned: std::rc::Rc<std::cell::Cell<bool>>,
    #[serde(skip)]
    pan_x: std::rc::Rc<std::cell::Cell<f32>>,
    #[serde(skip)]
    details: controls::ListViewport,
}
#[derive(Default)]
pub(crate) struct Trails {
    pub(crate) open: bool,
    pub(crate) waiting: usize,
    pub(crate) trace: Option<Trace>,
    location: Location,
    history: Vec<Location>,
    feeds: BTreeMap<String, feed::Feed>,
    detail: feed::Read,
    evidence: feed::Read,
    body: Option<String>,
    highlights: Vec<(String, String)>,
    raw: bool,
    epoch: u64,
    host: Option<String>,
    query: TextEdit,
    repo: TextEdit,
    profile: TextEdit,
    kind: String,
    state: String,
    filters: bool,
    list: controls::ListViewport,
    linear: bool,
    map_size: [f32; 2],
    hide_runs: bool,
    hide_details: bool,
    detail_size: crate::pane_resize::PaneSize,
    detail_width: Option<u16>,
    paused: bool,
    compact: std::cell::Cell<bool>,
    search_at: Option<Instant>,
}
impl Trails {
    #[cfg(feature = "desktop")]
    pub(crate) fn has_evidence(&self) -> bool {
        self.body.as_ref().is_some_and(|s| !s.trim().is_empty())
    }
    pub(crate) fn refresh(&mut self) {
        self.detail = Default::default();
        for feed in self.feeds.values_mut() {
            feed.read = Default::default();
        }
    }
    fn reset_node(&mut self, key: Option<String>) {
        self.location.node = key;
        self.body = None;
        self.highlights.clear();
        self.raw = false;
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
        if child {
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
        trace.focus()
    }
    fn reveal(&self, tx: &mut Tx) {
        if let Some(n) = self.focus() {
            tx.scroll_center_in_instant("trail-graph", format!("trail-node-{}", n.key));
        }
    }
    fn pane(&mut self, pane: Pane, tx: &mut Tx) {
        if pane == Pane::Details {
            self.hide_details = false;
        }
        if pane == Pane::Runs {
            self.hide_runs = false;
        }
        self.location.pane = pane;
        if self.compact.get() {
            let (key, offset) = match pane {
                Pane::Runs => ("trail-list", self.list.offset()),
                Pane::Execution => ("trail-graph", self.location.execution.offset()),
                Pane::Details => ("trail-inspector", self.location.details.offset()),
            };
            let x = if pane == Pane::Execution {
                self.location.pan_x.get()
            } else {
                0.
            };
            tx.scroll_to_instant(key, x, offset);
            if pane == Pane::Execution
                && !self.paused
                && let Some(n) = self.focus()
            {
                tx.scroll_into_view_in(key, format!("trail-node-{}", n.key));
            }
        }
        tx.focus_when_shown(
            match pane {
                Pane::Runs => "trails-query",
                Pane::Execution => "trail-graph",
                Pane::Details => "trail-inspector",
            },
            tx.by_keys(),
        );
    }
}
pub(crate) fn open(s: &mut State, tx: &mut Tx, host: &str, id: Option<&str>) {
    s.show_trails(tx);
    let t = &mut s.trails;
    t.host = Some(host.into());
    t.feeds.clear();
    t.query = Default::default();
    t.repo = Default::default();
    t.profile = Default::default();
    t.state.clear();
    t.kind.clear();
    t.filters = false;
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
pub(crate) fn resume(s: &State) -> V {
    let t = &s.trails;
    json!({"host":t.host,"location":t.location,"linear":t.linear,"history":t.history})
}
pub(crate) fn restore(s: &mut State, v: V, _tx: &mut Tx) {
    let t = &mut s.trails;
    t.host = v["host"].as_str().map(str::to_owned);
    t.linear = v["linear"] == true;
    t.history = serde_json::from_value(v["history"].clone()).unwrap_or_default();
    t.load(serde_json::from_value(v["location"].clone()).unwrap_or_default());
}
pub(crate) fn cycle_focus(s: &mut State, tx: &mut Tx) {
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
pub(crate) fn back(s: &mut State, tx: &mut Tx) -> bool {
    let t = &mut s.trails;
    if t.compact.get() && t.location.pane == Pane::Details {
        t.pane(Pane::Execution, tx);
    } else if let Some(location) = t.history.pop() {
        t.load(location);
        t.pane(t.location.pane, tx);
    } else if t.compact.get() && t.location.pane == Pane::Execution {
        t.pane(Pane::Runs, tx);
    } else if t.filters {
        t.filters = false;
    } else {
        return false;
    }
    true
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
        "built" | "complete" | "completed" | "passed" | "approved" | "ok" | "success" => {
            theme::GREEN
        }
        "waiting" | "held" => theme::WORKING,
        "running" | "queued" => theme::LINK,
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
    label(msg).wrap().color(color(theme::ERROR_TEXT))
}
fn line() -> El {
    el().w(1.).h_full().fill(color(theme::BORDER))
}
pub(crate) fn view(s: &State, width: f32, _height: f32, touch: bool) -> El {
    let t = &s.trails;
    let narrow = width < 950.;
    t.compact.set(narrow);
    let mut root = col()
        .key("trails-root")
        .label("Trails")
        .focusable(true)
        .w_full()
        .h_full()
        .min_h(0.)
        .fill(color(theme::PANEL));
    if narrow {
        let mut tabs = controls::segmented_group("Trail panels");
        for (pane, key, title) in [
            (Pane::Runs, "trail-runs", "Runs"),
            (Pane::Execution, "trail-execution", "Execution"),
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
        root = root
            .child(tabs.key("trail-panels").w_full())
            .child(divider().key("trail-separator"));
        return root.child(
            match t.location.pane {
                Pane::Runs => runs::view(s, touch),
                Pane::Execution => graph::view(s, width, touch),
                Pane::Details => inspector::view(s, touch),
            }
            .h(0.)
            .min_h(0.)
            .grow(1.)
            .w_full(),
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
    let mut wide = row()
        .key("trail-wide")
        .grow(1.)
        .min_h(0.)
        .w_full()
        .on_layout_tx(|s: &mut State, rect, tx| {
            if !s.trails.detail_size.layout(rect[2]) {
                tx.live_only()
            }
        });
    if !t.hide_runs {
        wide = wide.child(runs::view(s, touch).w(left)).child(line());
    }
    wide = wide.child(
        graph::view(s, width - left - right - 6., touch)
            .min_w(0.)
            .grow(1.),
    );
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
