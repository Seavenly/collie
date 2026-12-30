//! Keep this terminal's Program Resume record naming the conversation it
//! runs, so Rex starts the conversation again after Rex or the computer
//! restarts. Rex reruns a record by itself only when a trust rule in
//! init.lua names its command, so the command is the stable
//! ~/.local/bin/collie-server link, which survives upgrades and pruning.
//!
//! The process running a conversation also holds a lock on it. macOS has
//! no procfs to prove a provider is live, so a second restore, resume or
//! import of the same conversation waits for or refuses the lock instead.
use crate::{commands, database, host};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use rustix::fs::{FlockOperation, flock};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) const RESTORE: &str = "restore";
const POLL: Duration = Duration::from_secs(2);

fn seal(body: String, token: &str) -> String {
    let mac = Sha256::digest(format!("{body}:{token}"));
    format!("\x1b]7577;{body}:mac={mac:x}\x1b\\")
}

/// An OSC 7577 report: base64 arguments, an optional base64 folder, and a
/// SHA-256 of the body and the terminal's token. It is not an HMAC.
fn report(pid: u32, time: i64, argv: &[&str], cwd: Option<&str>, token: &str) -> String {
    let argv: Vec<_> = argv.iter().map(|a| STANDARD.encode(a)).collect();
    let mut body = format!("pid={pid}:time={time}:argv={}", argv.join(","));
    if let Some(cwd) = cwd {
        body.push_str(":cwd=");
        body.push_str(&STANDARD.encode(cwd));
    }
    seal(body, token)
}

fn clear(pid: u32, time: i64, token: &str) -> String {
    seal(format!("pid={pid}:time={time}:clear=1"), token)
}

/// The command the trust rule names. It must lead to this executable, so a
/// development build or a second installation never reports.
pub(crate) fn command() -> Result<PathBuf> {
    let link = host::home()?.join(".local/bin/collie-server");
    ensure!(
        link.canonicalize().ok() == Some(host::current_exe()?),
        "{} does not start this Collie Server.",
        link.display()
    );
    Ok(link)
}

/// Writes records to this terminal. Absent outside Rex, without the stable
/// command, or when the restored command would open another workspace: Rex
/// keeps only the environment the trust rule names.
struct Reporter {
    token: String,
    command: String,
}

impl Reporter {
    fn new(root: &Path) -> Option<Self> {
        let token = std::env::var("OSC7577_TOKEN")
            .ok()
            .filter(|t| !t.is_empty())?;
        let command = command().ok()?.into_os_string().into_string().ok()?;
        let same = |p: &Path| p.canonicalize().ok();
        (same(&host::state().ok()?)? == same(root)?).then_some(Self { token, command })
    }

    fn send(&self, sequence: &str) {
        // One write, so the provider's own output can't split the sequence.
        let _ = OpenOptions::new()
            .write(true)
            .open("/dev/tty")
            .and_then(|mut tty| tty.write_all(sequence.as_bytes()));
    }

    fn report(&self, agent: &str, cwd: &str) {
        let cwd = Path::new(cwd).is_absolute().then_some(cwd);
        let argv = [self.command.as_str(), RESTORE, agent];
        self.send(&report(std::process::id(), now(), &argv, cwd, &self.token));
    }

    fn clear(&self) {
        self.send(&clear(std::process::id(), now(), &self.token));
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// Holds one conversation for this process. The lock ends with the process.
pub(super) struct Owner {
    _file: File,
    id: String,
}

impl Owner {
    /// Wait up to `patience` for another process to let go of the lock.
    pub(super) fn acquire(root: &Path, id: &str, patience: Duration) -> Result<Option<Self>> {
        ensure!(commands::valid(id), "Invalid conversation.");
        let dir = root.join("conversation-locks");
        host::create(&dir)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(dir.join(id))?;
        let deadline = Instant::now() + patience;
        loop {
            match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => {
                    return Ok(Some(Self {
                        _file: file,
                        id: id.to_owned(),
                    }));
                }
                Err(rustix::io::Errno::WOULDBLOCK) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100))
                }
                Err(rustix::io::Errno::WOULDBLOCK) => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        }
    }
}

fn descriptor(root: &Path, id: &str) -> Result<PathBuf> {
    ensure!(commands::valid(id), "Invalid conversation.");
    Ok(root.join("restore").join(format!("{id}.json")))
}

/// The provider folder this terminal started the conversation with. A
/// restored command starts in a fresh shell that may not name it.
fn remember(root: &Path, id: &str, provider: &str, config: &Path) -> Result<()> {
    let path = descriptor(root, id)?;
    let dir = path.parent().context("Invalid state folder")?;
    host::create(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut file, &json!({"provider":provider,"config":config}))?;
    file.persist(path)?;
    Ok(())
}

pub(super) fn remembered(root: &Path, id: &str, provider: &str) -> Option<PathBuf> {
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(descriptor(root, id).ok()?).ok()?).ok()?;
    let config = PathBuf::from(value["config"].as_str()?);
    (value["provider"] == provider && config.is_absolute()).then_some(config)
}

fn discard(root: &Path, id: &str) {
    if let Ok(path) = descriptor(root, id) {
        let _ = std::fs::remove_file(path);
    }
}

/// Remove the record once the conversation ends in this terminal, so a
/// later restart opens a shell there instead of a closed conversation.
pub(super) fn forget(root: &Path, id: &str) {
    discard(root, id);
    if let Some(reporter) = Reporter::new(root) {
        reporter.clear();
    }
}

/// Follow the conversation tracked in this terminal. A provider can switch
/// conversations in place, such as Claude's /clear or a Codex fork.
pub(super) struct Watch {
    root: PathBuf,
    address: [String; 2],
    provider: String,
    config: PathBuf,
    owner: Option<Owner>,
    reporter: Option<Reporter>,
    reported: Option<(String, String)>,
}

impl Watch {
    pub(super) fn new(
        root: &Path,
        address: &[String; 2],
        provider: &str,
        config: &Path,
        owner: Option<Owner>,
    ) -> Self {
        Self {
            root: root.to_owned(),
            address: address.clone(),
            provider: provider.to_owned(),
            config: config.to_owned(),
            owner,
            reporter: Reporter::new(root),
            reported: None,
        }
    }

    /// Runs until the process exits.
    pub(super) fn start(mut self) {
        let _ = std::thread::Builder::new()
            .name("program-resume".into())
            .spawn(move || {
                let mut db = None;
                loop {
                    if db.is_none() {
                        db = database::open(&self.root, OpenFlags::SQLITE_OPEN_READ_ONLY).ok();
                    }
                    match db.as_ref().map(|db| current(db, &self.address)) {
                        Some(Ok(found)) => self.update(found),
                        Some(Err(_)) => db = None,
                        None => (),
                    }
                    std::thread::sleep(POLL);
                }
            });
    }

    fn update(&mut self, found: Option<(String, String)>) {
        if found == self.reported {
            return;
        }
        let id = found.as_ref().map(|(id, _)| id.as_str());
        if let Some((old, _)) = &self.reported
            && Some(old.as_str()) != id
        {
            discard(&self.root, old);
        }
        if self.owner.as_ref().map(|o| o.id.as_str()) != id {
            self.owner = None;
            self.owner = id.and_then(|id| Owner::acquire(&self.root, id, Duration::ZERO).ok()?);
        }
        let owned = found.filter(|(id, _)| self.owner.as_ref().is_some_and(|o| &o.id == id));
        let reporter = self.reporter.as_ref();
        match (&owned, reporter) {
            (Some((id, cwd)), Some(reporter)) => {
                if remember(&self.root, id, &self.provider, &self.config).is_ok() {
                    reporter.report(id, cwd);
                }
            }
            (None, Some(reporter)) if self.reported.is_some() => reporter.clear(),
            _ => (),
        }
        self.reported = owned;
    }
}

fn current(db: &Connection, address: &[String; 2]) -> Result<Option<(String, String)>> {
    Ok(db
        .query_row(
            "SELECT id,cwd FROM agent_sessions WHERE session=? AND block=? AND archived_at IS NULL",
            params![address[0], address[1]],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccc";

    #[test]
    fn reports_follow_the_program_resume_format() {
        let argv = ["/home/me/.local/bin/collie-server", "restore", "abc"];
        let sequence = report(42, 1_800_000_000, &argv, Some("/work/repo"), "secret");
        let body = "pid=42:time=1800000000:argv=L2hvbWUvbWUvLmxvY2FsL2Jpbi9jb2xsaWUtc2VydmVy,cmVzdG9yZQ==,YWJj:cwd=L3dvcmsvcmVwbw==";
        let mac = format!("{:x}", Sha256::digest(format!("{body}:secret")));
        assert_eq!(sequence, format!("\x1b]7577;{body}:mac={mac}\x1b\\"));
        let cleared = clear(42, 7, "secret");
        let mac = format!("{:x}", Sha256::digest("pid=42:time=7:clear=1:secret"));
        assert_eq!(
            cleared,
            format!("\x1b]7577;pid=42:time=7:clear=1:mac={mac}\x1b\\")
        );
    }

    #[test]
    fn one_process_owns_a_conversation_at_a_time() -> Result<()> {
        let root = tempfile::tempdir()?;
        let first = Owner::acquire(root.path(), A, Duration::ZERO)?.context("first lock")?;
        assert!(Owner::acquire(root.path(), A, Duration::from_millis(150))?.is_none());
        assert!(Owner::acquire(root.path(), B, Duration::ZERO)?.is_some());
        let outside = "../aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        assert!(Owner::acquire(root.path(), outside, Duration::ZERO).is_err());
        drop(first);
        assert!(Owner::acquire(root.path(), A, Duration::ZERO)?.is_some());
        Ok(())
    }

    #[test]
    fn the_provider_folder_is_kept_per_conversation() -> Result<()> {
        let root = tempfile::tempdir()?;
        remember(root.path(), A, "claude", Path::new("/config/claude"))?;
        assert_eq!(
            remembered(root.path(), A, "claude"),
            Some(PathBuf::from("/config/claude"))
        );
        assert_eq!(remembered(root.path(), A, "codex"), None);
        assert_eq!(remembered(root.path(), B, "claude"), None);
        forget(root.path(), A);
        assert_eq!(remembered(root.path(), A, "claude"), None);
        Ok(())
    }

    #[test]
    fn the_watch_locks_and_releases_the_conversation_it_follows() -> Result<()> {
        let root = tempfile::tempdir()?;
        let address = ["s".to_owned(), "b".to_owned()];
        let mut watch = Watch::new(root.path(), &address, "claude", Path::new("/c"), None);
        watch.update(Some((A.into(), "/work".into())));
        assert!(Owner::acquire(root.path(), A, Duration::ZERO)?.is_none());
        watch.update(Some((B.into(), "/work".into())));
        assert!(Owner::acquire(root.path(), A, Duration::ZERO)?.is_some());
        assert!(Owner::acquire(root.path(), B, Duration::ZERO)?.is_none());
        watch.update(None);
        assert!(Owner::acquire(root.path(), B, Duration::ZERO)?.is_some());
        // A conversation another process holds is never reported here.
        let elsewhere = Owner::acquire(root.path(), C, Duration::ZERO)?;
        watch.update(Some((C.into(), "/work".into())));
        assert_eq!(watch.reported, None);
        drop(elsewhere);
        Ok(())
    }
}
