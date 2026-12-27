use collie_protocol::health::*;
use std::{collections::HashMap, os::unix::fs::MetadataExt, path::Path, time::Instant};

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod platform;

pub type Id = (u32, u64);
#[derive(Default)]
pub struct Counters {
    pub cpu: Option<(u64, u64)>,
    pub throttled: Option<u64>,
    pub killed: Option<u64>,
}
#[derive(Default)]
pub struct Scan {
    pub rows: Vec<(Id, String, u64, u32)>,
    pub partial: bool,
}
pub fn mib(bytes: u64) -> u32 {
    (bytes >> 20).min(u32::MAX as u64) as u32
}

fn volume(path: &Path) -> Option<(u32, u32, u64)> {
    let handle = std::fs::File::open(path).ok()?;
    let v = rustix::fs::fstatvfs(&handle).ok()?;
    Some((
        mib(v.f_bavail.saturating_mul(v.f_frsize)),
        mib(v.f_blocks.saturating_mul(v.f_frsize)),
        handle.metadata().ok()?.dev(),
    ))
}

pub fn sample(root: &Path, at: i64, prev: &mut Counters) -> (Sample, Vec<Kind>) {
    let mut s = Sample {
        at,
        ..Default::default()
    };
    let mut events = vec![];
    let cur = platform::read(&mut s);
    if let (Some((old, n)), Some((new, m))) = (prev.cpu, cur.cpu)
        && m > n
        && new >= old
        && new - old <= m - n
    {
        s.values[CPU] = Some(((new - old) * 1000 / (m - n)) as u32);
    }
    for (a, b, k) in [
        (prev.throttled, cur.throttled, Kind::Throttle),
        (prev.killed, cur.killed, Kind::Oom),
    ] {
        if matches!((a,b),(Some(x),Some(y)) if y>x) {
            events.push(k)
        }
    }
    *prev = cur;
    let main = volume(root);
    if let Some((free, total, _)) = main {
        s.disk = Some(total);
        s.values[DISK] = Some(free);
    }
    let cache = crate::host::variable("COLLIE_HEALTH_BUILD_DIR").or_else(|| {
        crate::host::home()
            .ok()
            .map(|p| p.join(".cache/collie-build"))
    });
    if let Some((free, total, device)) = cache.filter(|p| p.is_dir()).and_then(|p| volume(&p)) {
        if main.is_none_or(|(_, _, d)| device != d) {
            s.cache = Some(total);
            s.values[CACHE] = Some(free);
        }
        s.reserve = crate::host::setting("COLLIE_HEALTH_RESERVE_MIB")
            .and_then(|v| v.parse().ok())
            .or_else(|| {
                crate::host::home()
                    .ok()?
                    .join(".local/bin/collie-build-safe")
                    .is_file()
                    .then_some(10240)
            });
    }
    (s, events)
}

#[derive(Default)]
pub struct Ranking {
    last: Option<Instant>,
    times: HashMap<Id, u64>,
    cached: Processes,
}
impl Ranking {
    pub fn get(&mut self) -> Processes {
        let now = Instant::now();
        if self
            .last
            .is_none_or(|t| now.duration_since(t).as_secs() >= 4)
        {
            self.update(now, platform::processes());
        }
        self.cached.clone()
    }
    fn update(&mut self, now: Instant, scan: Scan) {
        let elapsed = self
            .last
            .replace(now)
            .map(|t| now.duration_since(t).as_micros() as u64)
            .filter(|us| (1..=30_000_000).contains(us));
        let old = std::mem::take(&mut self.times);
        let mut rows = Vec::new();
        for (id, name, micros, mib) in scan.rows {
            let cpu = elapsed.and_then(|dt| {
                Some((micros.checked_sub(*old.get(&id)?)?.saturating_mul(1000) / dt) as u32)
            });
            self.times.insert(id, micros);
            let name: String = name
                .chars()
                .filter(|c| c.is_alphanumeric() || " ._-+".contains(*c))
                .take(32)
                .collect();
            if !name.trim().is_empty() {
                rows.push(Process { name, cpu, mib });
            }
        }
        rows.sort_by_key(|p| std::cmp::Reverse((p.cpu.unwrap_or(0), p.mib)));
        rows.truncate(5);
        self.cached = Processes {
            rows,
            partial: scan.partial,
        };
    }
}
#[test]
fn process_cpu_uses_interval_and_start_time_not_pid_alone() {
    let mut r = Ranking::default();
    let now = Instant::now();
    let scan = |rows| Scan {
        rows,
        partial: false,
    };
    r.update(
        now,
        scan(vec![
            ((1, 2), "old".into(), 90_000_000, 50),
            ((4, 2), "job".into(), 100, 20),
        ]),
    );
    r.update(
        now + std::time::Duration::from_secs(5),
        scan(vec![
            ((1, 3), "new".into(), 100_000_000, 600),
            ((4, 2), "job\n".into(), 2_500_100, 20),
        ]),
    );
    assert_eq!(r.cached.rows[0].name, "job");
    assert_eq!(r.cached.rows[0].cpu, Some(500));
    assert!(r.cached.rows[1].cpu.is_none());
}
