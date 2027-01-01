//! A server-scoped reader. The graph is fetched on entry or range change,
//! then only when the next bucket opens. Live reads never include history.
mod chart;
#[cfg(feature = "desktop")]
mod demo;
use super::manager::Page;
use crate::{
    State, servers, theme,
    ui::{color, controls, divider, font, label},
};
use collie::server_api::{
    health::{Failure, Response},
    usage::Source,
};
use collie_protocol::health::*;
use rune::{El, Tx, col, row, text};
use std::{
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct View {
    source: Option<Source>,
    pending: Option<Response>,
    queued: bool,
    received: Option<Instant>,
    next: Option<Instant>,
    snapshot: Option<Snapshot>,
    history: Option<History>,
    through: i64,
    range: usize,
    processes: bool,
    events: bool,
    detail: bool,
    cursor: Option<i64>,
    error: Option<&'static str>,
}
impl View {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
}
fn request(s: &mut State, tx: &mut Tx, full: bool) {
    let Page::Health(id) = &s.connection_details.page else {
        return;
    };
    let enabled = servers::is_enabled(s, id);
    let h = &mut s.connection_details.health;
    #[cfg(feature = "desktop")]
    if s.demo {
        demo::fill(h);
        return;
    }
    if h.busy() {
        h.queued = true;
        return;
    }
    let Some(worker) = s.server_worker.as_ref().filter(|w| enabled && w.has_server(id)) else {
        h.error = Some("Connect Collie Server to view health.");
        h.next = None;
        return;
    };
    h.source = worker.usage_source(id);
    let graph = full
        || h.history.is_none()
        || h.snapshot
            .as_ref()
            .is_some_and(|snap| snap.sample.at - h.through >= i64::from(STEPS[h.range].max(60)));
    let range = graph.then_some(RANGES[h.range]);
    match worker.health(id, range, h.processes) {
        Ok(rx) => {
            h.pending = Some(rx);
            h.next = None;
            tx.wake_after(Duration::from_millis(60));
        }
        Err(_) => {
            h.error = Some("Server unavailable. Refresh to retry.");
            h.next = None;
        }
    }
}
pub(super) fn refresh(s: &mut State, tx: &mut Tx) {
    s.connection_details.health.cursor = None;
    request(s, tx, true);
}
pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Page::Health(id) = &s.connection_details.page else {
        return false;
    };
    if !s.connection_details.open || s.demo {
        return false;
    }
    #[cfg(target_os = "android")]
    if !crate::android_host::interest().visible {
        return false;
    }
    let h = &mut s.connection_details.health;
    if h.source
        .as_ref()
        .is_some_and(|src| s.server_worker.as_ref().is_none_or(|w| !src.current(w, id)))
    {
        *h = View {
            range: h.range,
            ..Default::default()
        };
        request(s, tx, true);
        return true;
    }
    let now = Instant::now();
    if let Some(rx) = &h.pending {
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(TryRecvError::Empty) => {
                tx.wake_after(Duration::from_millis(80));
                return false;
            }
            Err(_) => Err(Failure::Unavailable),
        };
        h.pending = None;
        if std::mem::take(&mut h.queued) {
            request(s, tx, true);
            return true;
        }
        match result {
            Ok(mut snap) => {
                if let Some(history) = snap.history.take() {
                    h.history = Some(history);
                    h.through = snap.sample.at;
                }
                if !snap.recording {
                    h.history = None;
                } else if let Some(history) = &mut h.history {
                    let step = STEPS[h.range] as i64;
                    let t = snap.sample.at / step * step;
                    // Bridge small live updates between full range reads. Never
                    // connect across missing periods or invent zero readings.
                    history
                        .points
                        .retain(|p| p.0 + step > snap.sample.at - RANGES[h.range] as i64);
                    if history.points.last().is_none_or(|p| p.0 < t) {
                        history
                            .points
                            .push(Point(t, snap.sample.values.map(|v| v.map(|n| [n; 3]))));
                    }
                }
                if h.snapshot
                    .as_ref()
                    .is_none_or(|old| old.sample.at != snap.sample.at)
                {
                    h.received = Some(now);
                }
                if !h.processes {
                    snap.processes = None;
                }
                h.snapshot = Some(snap);
                h.error = None;
                h.next = Some(now + Duration::from_secs(5));
            }
            Err(Failure::Unsupported) => {
                h.error = Some("Update Collie Server to view health.");
                h.next = None;
            }
            Err(Failure::Unavailable) => {
                h.error = Some("Health unavailable. Showing last readings if available.");
                h.next = Some(now + Duration::from_secs(30));
            }
        }
        if let Some(next) = h.next {
            tx.wake_after(next.saturating_duration_since(now));
        }
        return true;
    }
    if let Some(next) = h.next
        && !crate::polling::current().saver
        && h.cursor.is_none()
    {
        if next <= now {
            request(s, tx, false);
            return true;
        }
        tx.wake_after(next - now);
    }
    false
}
fn pair(title: &str, value: String) -> El {
    row()
        .w_full()
        .items_center()
        .gap(6.)
        .child(label(title).min_w(0.).grow(1.).truncate_middle())
        .child(text(value).font(font(13., 500.)).color(color(theme::TEXT)))
}
fn size(x: u32) -> String {
    if x < 1024 {
        format!("{x} MiB")
    } else {
        format!("{:.1} GiB", x as f64 / 1024.)
    }
}
fn stamp(at: i64, day: bool) -> String {
    let Ok(t) = time::OffsetDateTime::from_unix_timestamp(at) else {
        return "—".into();
    };
    let t = time::UtcOffset::local_offset_at(t)
        .ok()
        .and_then(|offset| t.checked_to_offset(offset))
        .unwrap_or(t);
    let clock = format!("{:02}:{:02}", t.hour(), t.minute());
    if day {
        format!("{} {} · {clock}", &t.month().to_string()[..3], t.day())
    } else {
        clock
    }
}
pub(super) fn panel(s: &State, id: &str, touch: bool, width: f32) -> El {
    let h = &s.connection_details.health;
    let height = controls::target_size(touch, 34.);
    let mut body = col().w_full().gap(9.);
    let Some(server) = servers::list(s).into_iter().find(|v| v.id == id) else {
        return label("Server removed");
    };
    let status = if let Some(at) = h.cursor {
        if h.range < 2 {
            format!("{}:{:02}", stamp(at, false), at.rem_euclid(60))
        } else {
            stamp(at, true)
        }
    } else if let Some(snap) = &h.snapshot {
        let age = h
            .received
            .map(|at| at.elapsed().as_secs())
            .unwrap_or_default();
        if age > 20 || h.error.is_some() {
            format!("Last · {}", stamp(snap.sample.at, true))
        } else if crate::polling::current().saver {
            stamp(snap.sample.at, false)
        } else {
            "Live".into()
        }
    } else {
        String::new()
    };
    let mut top = row()
        .w_full()
        .h(height)
        .gap(6.)
        .items_center()
        .child(
            text(&server.name)
                .font(font(15., 600.))
                .color(color(theme::TEXT))
                .grow(1.)
                .min_w(0.)
                .truncate_middle(),
        )
        .child(label(status));
    if h.cursor.is_some() {
        top = top.child(controls::icon_button(
            "health-live",
            "Return to live readings",
            controls::ActionIcon::Latest,
            touch,
            refresh,
        ));
    }
    body = body.child(top);
    if let Some(e) = h.error {
        body = body.child(super::manager::warning(e));
    }
    let Some(snap) = &h.snapshot else {
        return if h.error.is_none() {
            body.child(label("Reading host metrics…"))
        } else {
            body
        };
    };
    let sample = &snap.sample;
    let mut ranges = controls::segmented_group("History range").w_full();
    for (i, name) in ["1h", "6h", "24h", "7d", "30d"].into_iter().enumerate() {
        ranges = ranges.child(
            controls::segment(
                "health-range",
                &format!("health-range-{i}"),
                name,
                i == h.range,
                touch,
                move |s, tx| {
                    let h = &mut s.connection_details.health;
                    if i != h.range {
                        h.range = i;
                        h.history = None;
                        refresh(s, tx);
                    }
                },
            )
            .w(0.)
            .grow(1.)
            .min_w(0.)
            .px(1.),
        );
    }
    body = body.child(ranges);

    for warning in &snap.warnings {
        body = body.child(super::manager::warning(warning.label()));
    }
    if !snap.recording {
        body = body.child(label("History unavailable · current readings only"));
    }
    let memory = if sample.mac {
        "Free + inactive"
    } else {
        "Memory available"
    };
    for (i, title, ink) in [
        (CPU, "CPU", theme::INFO),
        (MEMORY, memory, theme::PINE),
        (DISK, "Disk free", theme::IRIS),
        (BUILD, "Build memory", theme::SYNTAX_LITERAL),
        (CACHE, "Build disk free", theme::IRIS),
    ] {
        if sample.values[i].is_some()
            || i == CPU
            || h.history
                .as_ref()
                .is_some_and(|p| p.points.iter().any(|v| v.1[i].is_some()))
        {
            body = body.child(chart::plot(h, sample, i, title, ink, width));
        }
    }
    if let Some(history) = &h.history
        && !history.events.is_empty()
    {
        body = body.child(controls::settings_disclosure(
            "health-events",
            &format!(
                "Events · {}{}",
                history.events.len(),
                if history.truncated { "+" } else { "" }
            ),
            h.events,
            height,
            |s, _| {
                let h = &mut s.connection_details.health;
                h.events = !h.events;
            },
        ));
        if h.events {
            for e in &history.events {
                let at = e.at;
                body = body.child(
                    crate::ui::chrome_button(
                        &format!("health-event-{at}-{:?}", e.kind),
                        e.kind.label(),
                        h.cursor == Some(at),
                        move |s, tx| {
                            s.connection_details.health.cursor = Some(at);
                            tx.scroll_to_instant("health-scroll", 0., 0.);
                        },
                    )
                    .w_full()
                    .h(height)
                    .child(rune::el().grow(1.))
                    .child(label(stamp(at, true))),
                );
            }
        }
    }
    #[cfg(all(target_os = "android", collie_webview))]
    {
        body = body.children(crate::notifications::android::health_control(s, id));
    }
    body = body.child(divider()).child(controls::settings_disclosure(
        "health-processes",
        "Top processes",
        h.processes,
        height,
        |s, tx| {
            let h = &mut s.connection_details.health;
            h.processes = !h.processes;
            h.cursor = None;
            if h.processes {
                request(s, tx, false)
            } else if let Some(snap) = &mut h.snapshot {
                snap.processes = None;
            }
        },
    ));
    if h.processes {
        if let Some(p) = &snap.processes {
            body = body.child(label(
                "Live · server user · CPU per core and resident memory",
            ));
            for v in &p.rows {
                let cpu = v
                    .cpu
                    .map(|n| format!("{:.1}%", n as f32 / 10.))
                    .unwrap_or_else(|| "—".into());
                body = body.child(pair(&v.name, format!("{cpu}    {}", size(v.mib))));
            }
            if p.partial || p.rows.is_empty() {
                body = body.child(label("Some processes are unavailable."));
            }
        } else {
            body = body.child(label("Reading processes…"));
        }
    }
    body = body.child(controls::settings_disclosure(
        "health-detail",
        "Host details",
        h.detail,
        height,
        |s, _| {
            let h = &mut s.connection_details.health;
            h.detail = !h.detail;
        },
    ));
    if h.detail {
        body = body
            .child(pair(
                "Rex",
                if server.connected {
                    "Connected"
                } else {
                    "Disconnected"
                }
                .into(),
            ))
            .child(pair(
                "Collie Server",
                if h.error.is_none() {
                    "Connected"
                } else {
                    "Unavailable"
                }
                .into(),
            ));
        if let Some(u) = sample.uptime {
            body = body.child(pair(
                "Uptime",
                format!("{}d {}h {}m", u / 86400, u / 3600 % 24, u / 60 % 60),
            ));
        }
        for (title, v) in [
            ("Memory", sample.memory),
            ("Swap used", sample.values[SWAP]),
            ("Disk capacity", sample.disk),
            ("Build disk capacity", sample.cache),
            ("Build disk reserve", sample.reserve),
            ("Build throttle", sample.high),
            ("Build limit", sample.limit),
        ] {
            if let Some(n) = v {
                body = body.child(pair(title, size(n)));
            }
        }
        if let Some(n) = sample.values[STALL] {
            body = body.child(pair(
                "Memory stalls · 10s",
                format!("{:.1}%", n as f32 / 10.),
            ));
        }
        if let Some(n) = sample.values[LOAD] {
            body = body.child(pair("Load · 1m", format!("{:.2}", n as f32 / 100.)));
        }
    }
    body
}
