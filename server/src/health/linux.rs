use super::*;
use std::fs;
fn field(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut it = line.split_whitespace();
        (it.next()? == key).then(|| it.next()?.parse().ok())?
    })
}
fn cpu(text: &str) -> Option<(u64, u64)> {
    let mut fields = text.lines().next()?.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let ticks = fields
        .take(8)
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let total = ticks.iter().sum::<u64>();
    Some((total - ticks.get(3)? - ticks.get(4).unwrap_or(&0), total))
}
pub fn read(s: &mut Sample) -> Counters {
    let file = |p: &str| fs::read_to_string(p).unwrap_or_default();
    let mem = file("/proc/meminfo");
    let size = |name| field(&mem, name).map(|k| (k / 1024) as u32);
    s.memory = size("MemTotal:");
    s.values[MEMORY] = size("MemAvailable:");
    s.values[SWAP] = size("SwapTotal:")
        .zip(size("SwapFree:"))
        .map(|(t, f)| t.saturating_sub(f));
    s.values[LOAD] = file("/proc/loadavg")
        .split_whitespace()
        .next()
        .and_then(|x| x.parse::<f64>().ok())
        .map(|v| (v * 100.) as u32);
    s.uptime = file("/proc/uptime")
        .split('.')
        .next()
        .and_then(|v| v.parse().ok());
    s.values[STALL] = file("/proc/pressure/memory").lines().find_map(|l| {
        let n = l
            .strip_prefix("some avg10=")?
            .split_whitespace()
            .next()?
            .parse::<f64>()
            .ok()?;
        Some((n * 10.).round() as u32)
    });
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let group = crate::host::variable("COLLIE_HEALTH_BUILD_GROUP").unwrap_or_else(|| {
        format!("/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/colliebuild.slice")
            .into()
    });
    let value = |key: &str| fs::read_to_string(group.join(key)).unwrap_or_default();
    let bytes = |key| value(key).trim().parse().ok().map(mib);
    s.high = bytes("memory.high");
    s.limit = bytes("memory.max");
    s.values[BUILD] = bytes("memory.current");
    let events = value("memory.events");
    Counters {
        cpu: cpu(&file("/proc/stat")),
        throttled: field(&events, "high"),
        killed: field(&events, "oom_kill"),
    }
}

pub fn processes() -> Scan {
    let mut scan = Scan::default();
    // SAFETY: sysconf and geteuid take no pointers.
    let (uid, hz, page) = unsafe {
        (
            libc::geteuid(),
            libc::sysconf(libc::_SC_CLK_TCK),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    let Ok(entries) = fs::read_dir("/proc") else {
        return Scan {
            partial: true,
            ..scan
        };
    };
    if hz <= 0 || page <= 0 {
        return Scan {
            partial: true,
            ..scan
        };
    }
    for (i, entry) in entries.flatten().enumerate() {
        if i >= 8192 {
            scan.partial = true;
            break;
        }
        let Ok(pid) = entry.file_name().to_string_lossy().parse() else {
            continue;
        };
        let Ok(mut f) = fs::File::open(entry.path().join("stat")) else {
            scan.partial = true;
            continue;
        };
        if f.metadata().ok().is_none_or(|m| m.uid() != uid) {
            continue;
        }
        use std::io::Read;
        let mut text = String::new();
        if f.read_to_string(&mut text).is_err() {
            scan.partial = true;
            continue;
        }
        if let Some(row) = parse(pid, &text, hz as u64, page as u64) {
            scan.rows.push(row)
        } else {
            scan.partial = true
        }
    }
    scan
}
fn parse(pid: u32, line: &str, hz: u64, page: u64) -> Option<(Id, String, u64, u32)> {
    let (name, rest) = line.rsplit_once(") ")?;
    let name = name.split_once('(')?.1;
    let fields: Vec<_> = rest.split_whitespace().take(22).collect();
    let n = |i: usize| fields.get(i)?.parse::<u64>().ok();
    let micros = (n(11)? + n(12)?).saturating_mul(1_000_000) / hz;
    Some((
        (pid, n(19)?),
        name.into(),
        micros,
        mib(n(21)?.saturating_mul(page)),
    ))
}

#[test]
fn counters_exclude_idle_wait_and_duplicate_guest_ticks() {
    assert_eq!(cpu("cpu 10 2 3 100 20 1 4 0 5 1"), Some((20, 140)));
    assert_eq!(cpu("cpu 1 2"), None);
    assert_eq!(field("high 123\nmax 8", "high"), Some(123));
}
