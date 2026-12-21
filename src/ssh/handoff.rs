//! Opt-in, bounded, monotonic measurements. A report contains relative times
//! and fixed labels only. Never serialize a profile, address, reply or error.
mod probe;
mod report;
use super::SshProfile;
use std::sync::atomic::{AtomicI32, Ordering};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    net::SocketAddr,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::watch;

static RADIO: AtomicI32 = AtomicI32::new(0);

pub(crate) use probe::observe_rex;
pub(super) use probe::observe_server;
pub(crate) use report::{details, export};
pub(crate) use report::{receipt, save};
const LIMIT: Duration = Duration::from_secs(300);
const GAP: Duration = Duration::from_millis(1500);

fn key(profile: &SshProfile) -> u64 {
    let mut hash = DefaultHasher::new();
    profile.hash(&mut hash);
    hash.finish()
}

struct Run {
    key: u64,
    start: Instant,
    data: Mutex<Data>,
}

#[derive(Default)]
struct Data {
    end: Option<Instant>,
    epoch: u64,
    frame: Option<std::sync::Weak<[Arc<crate::terminal_screen::FrameRow>]>>,
    last_frame: Option<Instant>,
    rex: Vec<u64>,
    server: Vec<u64>,
    interactive: Vec<u64>,
    events: Vec<(u64, &'static str)>,
    latest: Option<Instant>,
    probing: Option<Instant>,
    save: Option<&'static str>,
}

impl Run {
    fn ms(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.start).as_millis() as u64
    }
    fn until(&self) -> Instant {
        self.start + LIMIT
    }
    fn live(&self) -> bool {
        Instant::now() < self.until() && self.data.lock().unwrap().end.is_none()
    }
    fn record(&self, apply: impl FnOnce(&mut Data, Instant)) {
        let mut data = self.data.lock().unwrap();
        let now = Instant::now();
        if data.end.is_none() && now < self.until() {
            apply(&mut data, now);
        }
    }
    fn mark(&self, label: &'static str) {
        self.record(|data, now| data.events.push((self.ms(now), label)));
    }
}

static ACTIVE: LazyLock<watch::Sender<Option<Arc<Run>>>> = LazyLock::new(|| watch::channel(None).0);

fn selected(id: u64) -> Option<Arc<Run>> {
    ACTIVE.borrow().clone().filter(|run| run.key == id)
}

// Connection epochs are unique across servers. Keep just a weak reference
// to the sampled grid so a repaint of an older screen cannot count.
pub(crate) fn stage(epoch: u64, label: &'static str) {
    if let Some(run) = ACTIVE.borrow().as_ref() {
        run.record(|data, now| {
            if epoch != 0 && data.epoch == epoch {
                data.events.push((run.ms(now), label));
            }
        });
    }
}

pub(crate) fn frame(epoch: u64, frame: &crate::terminal_screen::TerminalFrame, draw: bool) {
    if let Some(run) = ACTIVE.borrow().as_ref() {
        run.record(|data, now| {
            if epoch == 0 || data.epoch != epoch {
                return;
            }
            if draw {
                if data
                    .frame
                    .as_ref()
                    .is_some_and(|rows| std::ptr::eq(rows.as_ptr(), Arc::as_ptr(&frame.rows)))
                {
                    data.events.push((run.ms(now), "frame_draw"));
                    data.frame = None;
                }
            } else if data
                .last_frame
                .is_none_or(|at| now.duration_since(at) >= Duration::from_millis(500))
            {
                data.last_frame = Some(now);
                data.frame = Some(Arc::downgrade(&frame.rows));
                data.events.push((run.ms(now), "frame_received"));
            }
        });
    }
}

pub(crate) fn arm(profile: &SshProfile) {
    clear();
    ACTIVE.send_replace(Some(Arc::new(Run {
        key: key(profile),
        start: Instant::now(),
        data: Mutex::new(Data::default()),
    })));
    radio(RADIO.load(Ordering::Relaxed));
}

pub(crate) fn pending() -> bool {
    ACTIVE
        .borrow()
        .as_ref()
        .is_some_and(|run| run.live() || run.data.lock().unwrap().save == Some("Saving…"))
}

pub(crate) fn running(profile: &SshProfile) -> bool {
    selected(key(profile)).is_some_and(|run| run.live())
}

pub(crate) fn stop() {
    ACTIVE.send_if_modified(|active| {
        if let Some(run) = active {
            run.data
                .lock()
                .unwrap()
                .end
                .get_or_insert_with(|| Instant::now().min(run.until()));
            true
        } else {
            false
        }
    });
}

pub(crate) fn clear() {
    stop();
    ACTIVE.send_replace(None);
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn network_changed() {
    if let Some(run) = ACTIVE.borrow().clone() {
        run.record(|data, now| {
            data.events.push((run.ms(now), "network"));
            data.latest = Some(now);
        });
    }
}

pub(crate) fn radio(value: i32) {
    RADIO.store(value, Ordering::Relaxed);
    if let Some(run) = ACTIVE.borrow().clone() {
        let label = match value {
            1 => "wifi",
            2 => "cellular",
            3 => "both",
            _ => "unknown",
        };
        run.record(|data, now| {
            let last = data
                .events
                .iter()
                .rev()
                .find(|(_, kind)| matches!(*kind, "wifi" | "cellular" | "both" | "unknown"));
            if last.is_none_or(|(_, kind)| *kind != label) {
                data.events.push((run.ms(now), label));
            }
        });
    }
}

pub(super) struct Target {
    key: u64,
    peer: SocketAddr,
    connected: Instant,
}

impl Target {
    pub fn connected(profile: &SshProfile, peer: SocketAddr) -> Self {
        let target = Self {
            key: key(profile),
            peer,
            connected: Instant::now(),
        };
        if let Some(run) = selected(target.key) {
            run.mark("ssh_ready");
        }
        target
    }

    pub fn begin(&self) -> Option<Sample> {
        let run = selected(self.key)?;
        let mut sample = None;
        run.record(|data, now| {
            if let Some(event) = data.latest.take()
                && self.connected < event
            {
                data.events.push((run.ms(now), "ssh_ping"));
                sample = Some(Sample(run.clone()));
            }
        });
        if sample.is_some() {
            run.fresh(self.peer);
        }
        sample
    }
}

pub(super) struct Sample(Arc<Run>);

impl Sample {
    pub fn mark(&self, result: &'static str) {
        self.0.mark(result);
    }
}
