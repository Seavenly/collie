//! Linux process identity includes the kernel start tick. Only descendants
//! of the exact Rex roots in the accepted preview may receive a graceful stop.
use anyhow::{Result, ensure};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    os::unix::fs::MetadataExt,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(super) struct Process {
    pid: i32,
    parent: i32,
    session: i32,
    start: u64,
    pub name: String,
}

fn owned(pid: i32) -> Option<Process> {
    if pid <= 1 || !cfg!(target_os = "linux") {
        return None;
    }
    let dir = Path::new("/proc").join(pid.to_string());
    if dir.metadata().ok()?.uid() != rustix::process::geteuid().as_raw() {
        return None;
    }
    let raw = fs::read(dir.join("stat")).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let (header, fields) = text.rsplit_once(") ")?;
    let fields: Vec<_> = fields.split_whitespace().collect();
    if fields.len() < 20 || matches!(fields[0], "Z" | "X") {
        return None;
    }
    let name = header.split_once('(')?.1.replace(char::is_control, "?");
    Some(Process {
        pid,
        parent: fields[1].parse().ok()?,
        session: fields[3].parse().ok()?,
        start: fields[19].parse().ok()?,
        name,
    })
}

#[derive(Default, Debug, Serialize, PartialEq, Eq)]
pub(super) struct Tree {
    roots: BTreeMap<i32, u64>,
    pub detached: Vec<Process>,
}

fn pids() -> Result<Vec<i32>> {
    let mut out = Vec::new();
    for entry in fs::read_dir("/proc")? {
        if let Ok(pid) = entry?.file_name().to_string_lossy().parse() {
            out.push(pid);
        }
    }
    Ok(out)
}

impl Tree {
    pub fn inspect(candidates: impl Iterator<Item = i32>) -> Result<Self> {
        let roots = candidates
            .filter_map(|pid| Some((pid, owned(pid)?.start)))
            .collect();
        let mut tree = Self {
            roots,
            ..Self::default()
        };
        tree.detached = tree.descendants()?.0;
        Ok(tree)
    }
    fn descendants(&self) -> Result<(Vec<Process>, HashSet<i32>)> {
        if self.roots.is_empty() {
            return Ok(Default::default());
        }
        let mut pending = Vec::new();
        let mut children = HashMap::<i32, Vec<Process>>::new();
        let mut seen = HashSet::new();
        for row in pids()?.into_iter().filter_map(owned) {
            if self.roots.get(&row.pid) == Some(&row.start) {
                pending.push((row.pid, row.session, 0));
                seen.insert(row.pid);
            }
            children.entry(row.parent).or_default().push(row);
        }
        let mut detached = Vec::new();
        while let Some((pid, session, depth)) = pending.pop() {
            for child in children.remove(&pid).unwrap_or_default() {
                if seen.insert(child.pid) {
                    pending.push((child.pid, session, depth + 1));
                    if child.session != session {
                        detached.push((depth, child));
                    }
                }
            }
        }
        detached.sort_by_key(|(depth, p)| (std::cmp::Reverse(*depth), p.pid));
        Ok((detached.into_iter().map(|(_, p)| p).collect(), seen))
    }

    pub fn stop(&self) -> Result<()> {
        let (current, related) = self.descendants()?;
        ensure!(
            !related.contains(&(std::process::id() as i32)),
            "This terminal is running Collie Server. Move the server before closing the task."
        );
        ensure!(
            current.iter().all(|p| self.detached.contains(p)),
            "The detached processes changed. Reopen the cleanup preview."
        );
        #[cfg(target_os = "linux")]
        for process in current {
            use rustix::{
                io::Errno,
                process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal},
            };
            let Some(pid) = Pid::from_raw(process.pid) else {
                continue;
            };
            let fd = match pidfd_open(pid, PidfdFlags::empty()) {
                Ok(fd) => fd,
                Err(Errno::SRCH) => continue,
                Err(e) => return Err(e.into()),
            };
            if owned(process.pid).as_ref() == Some(&process)
                && let Err(e) = pidfd_send_signal(fd, Signal::TERM)
                && e != Errno::SRCH
            {
                return Err(e.into());
            }
        }
        Ok(())
    }

    fn includes(&self, pid: i32) -> bool {
        let expected = self
            .roots
            .get(&pid)
            .copied()
            .or_else(|| self.detached.iter().find(|p| p.pid == pid).map(|p| p.start));
        expected.is_some_and(|start| owned(pid).is_some_and(|row| row.start == start))
    }

    pub fn wait_for_exit(&self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(3);
        while self
            .roots
            .keys()
            .copied()
            .chain(self.detached.iter().map(|p| p.pid))
            .any(|pid| self.includes(pid))
        {
            ensure!(
                Instant::now() < deadline,
                "Rex closed the panes, but one or more of their processes are still running."
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }
}

pub(super) fn users(root: &Path, excluding: &Tree) -> Result<(usize, bool)> {
    if !cfg!(target_os = "linux") {
        return Ok((0, false));
    }
    let mut count = 0;
    let mut complete = true;
    for pid in pids()? {
        if excluding.includes(pid) {
            continue;
        }
        let dir = Path::new("/proc").join(pid.to_string());
        let check = || -> std::io::Result<bool> {
            if dir.metadata()?.uid() != rustix::process::geteuid().as_raw() {
                return Ok(false);
            }
            let cwd = fs::read_link(dir.join("cwd"))?;
            Ok(cwd.starts_with(root)
                || cwd
                    .to_str()
                    .and_then(|s| s.strip_suffix(" (deleted)"))
                    .is_some_and(|s| Path::new(s).starts_with(root)))
        };
        match check() {
            Ok(true) => count += 1,
            Ok(false) => (),
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => (),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => complete = false,
            Err(e) => return Err(e.into()),
        }
    }
    Ok((count, complete))
}
