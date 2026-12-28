//! Same-user Linux process evidence for Archive and Today. Only an exact open
//! transcript and a verified Rex foreground process can reclaim a live pane.
use super::{Agent, background, config_key};
use crate::{rex, transcript::lookup};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

struct Process {
    pid: i32,
    session: Option<String>,
    block: Option<String>,
}

fn read(file: &Path) -> io::Result<Option<Vec<u8>>> {
    const LIMIT: u64 = 512 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(file)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() <= LIMIT as usize).then_some(bytes))
}

fn provider(dir: &Path, name: &str) -> bool {
    if fs::read_to_string(dir.join("comm")).is_ok_and(|s| s.trim() == name) {
        return true;
    }
    fs::read_link(dir.join("exe"))
        .ok()
        .and_then(|p| p.file_name()?.to_str().map(str::to_owned))
        .is_some_and(|file| {
            file == name
                || (name == "codex"
                    && (file.starts_with("codex-x86_64-") || file.starts_with("codex-aarch64-")))
        })
}

fn terminal(pid: i32) -> Option<[i32; 4]> {
    let raw = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = raw.rsplit_once(") ")?.1.split_ascii_whitespace().skip(1);
    let parent = fields.next()?.parse().ok()?;
    let group = fields.next()?.parse().ok()?;
    fields.next()?;
    Some([
        parent,
        group,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
    ])
}

/// Workflow workers have no interactive transcript. Check their live ancestry,
/// group leader and executable after the exact-transcript check. Never exclude
/// a process just because it supplied a command-line flag.
fn supervised_workflow(pid: i32) -> Option<bool> {
    let [_, group, _, _] = terminal(pid)?;
    if group <= 1 || group == pid {
        return Some(false);
    }
    let [parent, leader, _, _] = terminal(group)?;
    let exe = crate::host::current_exe().ok()?;
    if leader != group
        || fs::read_link(format!("/proc/{group}/exe")).ok()? != exe
        || fs::read_link(format!("/proc/{parent}/exe")).ok()? != exe
    {
        return Some(false);
    }
    let args = read(Path::new(&format!("/proc/{group}/cmdline"))).ok()??;
    let mut args = args.split(|b| *b == 0).skip(1);
    if args.next() != Some(b"workflow-supervisor".as_slice())
        || args.next() != Some(parent.to_string().as_bytes())
    {
        return Some(false);
    }
    let mut current = pid;
    for _ in 0..8 {
        let [p, g, _, _] = terminal(current)?;
        if g != group {
            return Some(false);
        }
        if p == group {
            return Some(true);
        }
        current = p;
    }
    Some(false)
}

fn descendant(pid: i32, pids: &[i32]) -> Option<bool> {
    let [mut parent, group, tty, foreground] = terminal(pid)?;
    if tty == 0 || group != foreground {
        return Some(false);
    }
    for _ in 0..12 {
        if parent <= 1 {
            return Some(false);
        }
        let [next, _, other, _] = terminal(parent)?;
        if tty != other {
            return Some(false);
        }
        if pids.contains(&parent) {
            return Some(true);
        }
        parent = next;
    }
    Some(false)
}

impl Process {
    fn same(&self, address: &[String; 2]) -> bool {
        self.block.as_ref() == Some(&address[1])
            && self.session.as_ref().is_none_or(|s| s == &address[0])
    }
    async fn verified(&self) -> Option<[String; 2]> {
        let block = rex::target("block", self.block.as_deref()).ok()?;
        let session = match &self.session {
            Some(id) => rex::target("session", Some(id)).ok()?,
            None => {
                let reply = rex::call(
                    "target.resolve",
                    json!({"kinds":["session"],"queries":[block]}),
                )
                .await
                .ok()?;
                let rows = reply["results"].as_array()?;
                if rows.len() != 1
                    || rows[0]["query"] != block
                    || rows[0]["status"] != "resolved"
                    || rows[0]["target"]["kind"] != "session"
                {
                    return None;
                }
                rex::target("session", rows[0]["target"]["session_id"].as_str()).ok()?
            }
        };
        let details = rex::call(
            "com.superlogical.terminal.process",
            json!({"session_id":session,"block_id":block,"args":{}}),
        )
        .await
        .ok()?;
        if !details["last_exit"].is_null() {
            return None;
        }
        let pids: Vec<_> = ["child", "foreground"]
            .iter()
            .filter_map(|key| i32::try_from(details[*key]["pid"].as_i64()?).ok())
            .collect();
        (pids.contains(&self.pid) || descendant(self.pid, &pids) == Some(true))
            .then_some([session, block])
    }
}

fn claude_invocation(args: &[&[u8]], action: &[u8]) -> bool {
    matches!(args.len(), 3 | 4)
        && args[args.len() - 2] == action
        && args[args.len() - 3].rsplit(|b| *b == b'/').next() == Some(b"claude")
}

fn other_claude(
    args: &[&[u8]],
    files: &HashSet<PathBuf>,
    config: &Path,
    thread: &str,
    jobs: &[Value],
) -> bool {
    if args.contains(&b"--fork-session".as_slice()) {
        return false;
    }
    if claude_invocation(args, b"attach") {
        for job in jobs {
            if let (Some(id), Some(session)) = (job["id"].as_str(), job["sessionId"].as_str())
                && Some(&id.as_bytes()) == args.last()
                && session != thread
                && uuid::Uuid::parse_str(session).is_ok_and(|u| u.to_string() == session)
                && matches!(background(jobs, session), Ok(Some(_)))
            {
                return true;
            }
        }
    }
    let projects = config.join("projects");
    let mut candidates = files.iter().filter_map(|path| {
        let id = path.file_stem()?.to_str()?;
        (path.parent()?.parent()? == projects
            && uuid::Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id))
        .then_some((path, id))
    });
    let Some((path, id)) = candidates.next() else {
        return false;
    };
    if candidates.next().is_some() || id == thread {
        return false;
    }
    let mut flags = Vec::new();
    for (i, &arg) in args.iter().enumerate() {
        if arg == b"--" {
            break;
        }
        if matches!(arg, b"-r" | b"--resume") {
            flags.push(args.get(i + 1).copied().unwrap_or_default());
        } else if let Some(value) = arg
            .strip_prefix(b"--resume=")
            .or_else(|| arg.strip_prefix(b"-r="))
        {
            flags.push(value);
        }
    }
    flags == [id.as_bytes()] && matches!(lookup::directory(path, id, false), Ok(Some(_)))
}

fn other_codex(args: &[&[u8]], files: &HashSet<PathBuf>, config: &Path, thread: &str) -> bool {
    if args.is_empty()
        || args
            .iter()
            .any(|a| *a == b"app-server" || a.windows(thread.len()).any(|w| w == thread.as_bytes()))
    {
        return false;
    }
    let pattern = std::sync::LazyLock::force(&ROLLOUT);
    let mut ids = files.iter().filter_map(|path| {
        if !path.starts_with(config.join("sessions")) {
            return None;
        }
        let name = path.file_name()?.to_str()?;
        Some(pattern.captures(name)?.get(1)?.as_str())
    });
    ids.next()
        .is_some_and(|id| id != thread && ids.all(|other| other == id))
}
static ROLLOUT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    let id = r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}";
    regex::Regex::new(&format!(r"^rollout-.+-({id})(?:_{id})?\.jsonl$")).unwrap()
});

struct Scan<'a> {
    provider: &'a str,
    thread: &'a str,
    config: &'a Path,
    transcripts: &'a [PathBuf],
    jobs: &'a [Value],
    deadline: Instant,
}
impl Scan<'_> {
    fn inspect(&self, dir: &Path, pid: i32) -> Result<Option<(Process, bool)>> {
        if dir.metadata()?.uid() != rustix::process::getuid().as_raw()
            || !provider(dir, self.provider)
        {
            return Ok(None);
        }
        let bytes = read(&dir.join("environ"))?
            .context("The provider process environment is too large to verify.")?;
        let field = |name: &str| {
            bytes
                .split(|b| *b == 0)
                .filter_map(|s| s.strip_prefix(name.as_bytes())?.strip_prefix(b"="))
                .rfind(|s| !s.is_empty())
        };
        let path = |value: &[u8]| PathBuf::from(std::ffi::OsStr::from_bytes(value));
        let config = if let Some(custom) = field(config_key(self.provider)) {
            path(custom)
        } else {
            field("HOME")
                .map(path)
                .unwrap_or(crate::host::home()?)
                .join(format!(".{}", self.provider))
        };
        ensure!(
            config.is_absolute(),
            "Unable to verify the provider configuration folder."
        );
        if config.canonicalize().unwrap_or(config) != self.config {
            return Ok(None);
        }
        let id = |key: &str| {
            field(key)
                .and_then(|s| std::str::from_utf8(s).ok())
                .map(str::to_owned)
        };
        let process = Process {
            pid,
            session: id("REX_SESSION"),
            block: id("REX_BLOCK"),
        };
        let raw = read(&dir.join("cmdline"))?.unwrap_or_default();
        let mut args: Vec<_> = raw.split(|b| *b == 0).collect();
        if args.last() == Some(&b"".as_slice()) {
            args.pop();
        }
        if self.provider == "claude"
            && claude_invocation(&args, b"agents")
            && args.last() == Some(&b"--json".as_slice())
        {
            return Ok(None);
        }
        let mut files = HashSet::new();
        for fd in fs::read_dir(dir.join("fd"))? {
            ensure!(
                Instant::now() < self.deadline,
                "The conversation lookup took too long. Try again."
            );
            let target = match fs::read_link(fd?.path()) {
                Ok(target) => target,
                Err(e) if gone(&e) => continue,
                Err(e) => return Err(e.into()),
            };
            let raw = target.as_os_str().as_bytes();
            let file = path(raw.strip_suffix(b" (deleted)").unwrap_or(raw));
            if file.is_absolute() && file.extension().is_some_and(|v| v == "jsonl") {
                files.insert(file);
            }
        }
        if self.transcripts.iter().any(|file| files.contains(file)) {
            return Ok(Some((process, true)));
        }
        if supervised_workflow(pid) == Some(true) {
            return Ok(None);
        }
        let other = if self.provider == "claude" {
            other_claude(&args, &files, self.config, self.thread, self.jobs)
        } else {
            other_codex(&args, &files, self.config, self.thread)
        };
        Ok((!other).then_some((process, false)))
    }

    fn collect(&self) -> Result<(Vec<Process>, Vec<Process>)> {
        ensure!(
            Path::new("/proc/self/environ").is_file(),
            "This Rex host cannot verify whether an untracked conversation is already running."
        );
        let mut matches = Vec::new();
        let mut unclear = Vec::new();
        for entry in fs::read_dir("/proc")? {
            ensure!(
                Instant::now() < self.deadline,
                "The conversation lookup took too long. Try again."
            );
            let entry = entry?;
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<i32>().ok())
            else {
                continue;
            };
            match self.inspect(&entry.path(), pid) {
                Ok(Some((p, true))) => matches.push(p),
                Ok(Some((p, false))) => unclear.push(p),
                Ok(None) => (),
                Err(e) => match e.downcast_ref::<io::Error>() {
                    Some(io) if gone(io) => continue,
                    Some(io) if io.kind() == io::ErrorKind::PermissionDenied => {
                        unclear.push(Process {
                            pid,
                            session: None,
                            block: None,
                        })
                    }
                    _ => return Err(e),
                },
            }
        }
        Ok((matches, unclear))
    }
}
fn gone(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH)
}

pub(super) fn live(
    db: &Connection,
    agent: &Agent,
    config: &Path,
    jobs: &[Value],
) -> Result<Option<[String; 2]>> {
    let transcript = lookup::discover(&agent.thread, Some(&agent.provider), Some(config))?;
    let known = db
        .prepare(
            "SELECT session,block FROM agent_sessions WHERE provider=? AND archived_at IS NULL",
        )?
        .query_map([&agent.provider], |r| Ok([r.get(0)?, r.get(1)?]))?
        .collect::<rusqlite::Result<_>>()?;
    let previous = agent
        .archived
        .filter(|at| super::now().saturating_sub(*at) <= 15)
        .map(|_| &agent.address);
    verify(
        &agent.provider,
        &agent.thread,
        config,
        jobs,
        transcript
            .as_ref()
            .map(|t| t.files.as_slice())
            .unwrap_or_default(),
        Terminals {
            known,
            previous,
            restarting: agent.archived.is_none(),
        },
    )
}

#[derive(Default)]
struct Terminals<'a> {
    known: HashSet<[String; 2]>,
    previous: Option<&'a [String; 2]>,
    restarting: bool,
}

pub(super) fn untracked(
    thread: &str,
    config: &Path,
    jobs: &[Value],
    source: &lookup::Transcript,
) -> Result<Option<[String; 2]>> {
    verify(
        source.provider,
        thread,
        config,
        jobs,
        &source.files,
        Terminals::default(),
    )
}

fn verify(
    name: &str,
    thread: &str,
    config: &Path,
    jobs: &[Value],
    transcripts: &[PathBuf],
    terminals: Terminals<'_>,
) -> Result<Option<[String; 2]>> {
    let Terminals {
        known,
        previous,
        restarting,
    } = terminals;
    let provider = if name == "claude" { "Claude" } else { "Codex" };
    let deadline = Instant::now() + Duration::from_secs(3);
    let runtime = tokio::runtime::Handle::current();
    // Exiting processes may lose their environment and file descriptors
    // before they disappear from procfs. Retain their PID only to retry
    // the scan. It never grants permission to launch or reclaim a pane.
    let mut settling = HashSet::new();
    let mut closing = |process: &Process| {
        if previous.is_some_and(|a| process.same(a)) {
            settling.insert(process.pid);
        }
        settling.contains(&process.pid)
    };
    loop {
        let mut limit = Instant::now() + Duration::from_secs(2);
        if previous.is_some() {
            limit = limit.min(deadline);
        }
        let (matches, unclear) = Scan {
            provider: name,
            thread,
            config,
            transcripts,
            jobs,
            deadline: limit,
        }
        .collect()?;
        ensure!(
            matches.len() <= 1,
            "More than one {provider} process has this conversation open."
        );
        let mut exiting = None;
        let mut verified = None;
        if let Some(process) = matches.first() {
            verified = runtime.block_on(process.verified());
            if verified.is_none() {
                let message = format!(
                    "This {provider} conversation is running outside the verified Rex terminal (PID {}).",
                    process.pid
                );
                ensure!(closing(process), message);
                exiting = Some(message);
            }
        }
        // Reattaching to a verified terminal starts no new process. A restart
        // closes it first, so also check for ambiguous processes elsewhere.
        if matches.is_empty() || restarting {
            for process in unclear {
                if known.iter().any(|address| process.same(address))
                    && runtime
                        .block_on(process.verified())
                        .is_some_and(|a| known.contains(&a))
                {
                    continue;
                }
                let message = format!(
                    "A running {provider} process could not be identified. Open its existing terminal before resuming."
                );
                ensure!(closing(&process), message);
                exiting = Some(message);
            }
        }
        let Some(error) = exiting else {
            return Ok(verified);
        };
        if Instant::now() + Duration::from_millis(100) >= deadline {
            bail!(error)
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIRST: &str = "12345678-aaaa-aaaa-aaaa-000000000001";
    const OTHER: &str = "12345678-aaaa-aaaa-aaaa-000000000002";

    #[test]
    fn codex_requires_unambiguous_rollout_evidence() {
        let config = Path::new("/config");
        let file = |id| config.join(format!("sessions/rollout-today-{id}.jsonl"));
        let mut files = HashSet::from([file(OTHER)]);
        let args: &[&[u8]] = &[b"codex", b"resume", OTHER.as_bytes()];
        assert!(other_codex(args, &files, config, FIRST));
        assert!(!other_codex(
            &[b"codex", b"app-server"],
            &files,
            config,
            FIRST
        ));
        assert!(!other_codex(
            &[b"codex", b"resume", FIRST.as_bytes()],
            &files,
            config,
            FIRST
        ));
        files.insert(file(FIRST));
        assert!(!other_codex(args, &files, config, FIRST));
    }

    #[test]
    fn claude_requires_matching_resume_flag_and_transcript_header() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path();
        let project = config.join("projects/repo");
        fs::create_dir_all(&project).unwrap();
        let file = project.join(format!("{OTHER}.jsonl"));
        let files = HashSet::from([file.clone()]);
        let other = |args: &[&[u8]]| other_claude(args, &files, config, FIRST, &[]);
        let args: &[&[u8]] = &[b"claude", b"--resume", OTHER.as_bytes()];
        let header = |id: &str| format!("{}\n", json!({"sessionId":id,"cwd":"/repo"}));
        fs::write(&file, header(FIRST)).unwrap();
        assert!(!other(args));
        fs::write(&file, header(OTHER)).unwrap();
        assert!(other(args));
        assert!(!other(&[b"claude", b"--resume", FIRST.as_bytes()]));
        assert!(!other(&[
            b"claude",
            b"--resume",
            OTHER.as_bytes(),
            b"--fork-session"
        ]));
    }
}
