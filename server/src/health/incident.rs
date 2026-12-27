use collie_protocol::health::*;
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct Gate {
    active: Option<i64>,
    #[serde(skip)]
    since: Option<i64>,
}
impl Gate {
    fn tick(
        &mut self,
        at: i64,
        problem: Option<bool>,
        kind: Kind,
        clear: Kind,
        out: &mut Vec<Kind>,
    ) {
        let Some(problem) = problem.filter(|p| *p != self.active.is_some()) else {
            self.since = None;
            return;
        };
        let since = *self.since.get_or_insert(at);
        if at - since >= if problem { 60 } else { 120 } {
            self.active = problem.then_some(at);
            self.since = None;
            out.push(if problem { kind } else { clear });
        }
    }
}
#[derive(Default, Serialize, Deserialize)]
pub struct State {
    version: String,
    boot: Option<i64>,
    disk: Gate,
    memory: Gate,
    build: Gate,
    #[serde(skip)]
    last: Option<i64>,
    #[serde(skip)]
    throttle: Option<i64>,
}
impl State {
    pub fn active(&self) -> Vec<(Kind, i64)> {
        [
            (Kind::Disk, self.disk.active),
            (Kind::Memory, self.memory.active),
            (Kind::BuildPressure, self.build.active),
        ]
        .into_iter()
        .filter_map(|(k, t)| Some((k, t?)))
        .collect()
    }
    pub fn observe(&mut self, s: &Sample, events: &mut Vec<Kind>) {
        let at = s.at;
        if self.last.is_none() {
            let boot = s.uptime.map(|u| at - u as i64);
            if self.boot.zip(boot).is_some_and(|(a, b)| a.abs_diff(b) > 60) {
                events.push(Kind::Reboot)
            }
            let version = env!("CARGO_PKG_VERSION");
            events.push(if !self.version.is_empty() && self.version != version {
                Kind::Upgrade
            } else {
                Kind::Started
            });
            self.version = version.to_owned();
            self.boot = boot;
        }
        if self
            .last
            .replace(at)
            .is_some_and(|last| !(0..=15).contains(&(at - last)))
        {
            self.disk.since = None;
            self.memory.since = None;
            self.build.since = None;
        }
        let throttle = events.contains(&Kind::Throttle);
        self.build.tick(
            at,
            s.values[BUILD].map(|_| throttle),
            Kind::BuildPressure,
            Kind::BuildRecovered,
            events,
        );
        events.retain(|k| *k != Kind::Throttle || self.throttle.is_none_or(|t| at - t >= 300));
        if events.contains(&Kind::Throttle) {
            self.throttle = Some(at)
        }
        let low = |v: u32, n: u32| {
            v < n.saturating_add(if self.disk.active.is_some() {
                (n / 5).max(128)
            } else {
                0
            })
        };
        let disk = s.values[DISK].zip(s.disk).map(|(free, total)| {
            let threshold = (total / 20).clamp(1, 2048);
            low(free, threshold)
                || s.reserve
                    .is_some_and(|r| low(s.values[CACHE].unwrap_or(free), r.saturating_add(r / 5)))
        });
        self.disk
            .tick(at, disk, Kind::Disk, Kind::DiskRecovered, events);
        let memory =
            s.values[MEMORY]
                .zip(s.memory)
                .zip(s.values[STALL])
                .map(|((avail, total), stall)| {
                    if self.memory.active.is_some() {
                        avail < total / 10 && stall >= 10
                    } else {
                        avail < total / 20 && stall >= 50
                    }
                });
        self.memory
            .tick(at, memory, Kind::Memory, Kind::MemoryRecovered, events);
    }
}
