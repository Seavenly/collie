//! Keep this terminal's Program Resume record naming the conversation it
//! runs, so Rex starts the conversation again after Rex or the computer
//! restarts. Rex reruns a record by itself only when a trust rule in
//! init.lua names its command, so the command goes through the installer's
//! `current` link, which survives upgrades and pruning.
//!
//! The process running a conversation also holds a lock on it. macOS has
//! no procfs to prove a provider is live, so a second restore, resume or
//! import of the same conversation waits for or refuses the lock instead.
use crate::{commands, database, host};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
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

/// The command the trust rule names. Rex trusts a record only while the
/// process that wrote it is the program the command starts, so this names the
/// server executable. The public ~/.local/bin/collie is a shell launcher and
/// never matches.
fn stable(home: &Path) -> PathBuf {
    home.join(".local/lib/collie/server/current/collie-server")
}

/// It must lead to this executable, so a development build or a second
/// installation never reports.
pub(crate) fn command() -> Result<PathBuf> {
    let link = stable(&host::home()?);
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

    /// One write, so the provider's own output can't split the sequence.
    fn send(&self, sequence: &str) -> bool {
        OpenOptions::new()
            .write(true)
            .open("/dev/tty")
            .and_then(|mut tty| tty.write_all(sequence.as_bytes()))
            .is_ok()
    }

    fn report(&self, agent: &str, cwd: &str) -> bool {
        let cwd = Path::new(cwd).is_absolute().then_some(cwd);
        let argv = [self.command.as_str(), RESTORE, agent];
        self.send(&report(std::process::id(), now(), &argv, cwd, &self.token))
    }

    fn clear(&self) -> bool {
        self.send(&clear(std::process::id(), now(), &self.token))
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

/// Names a wrapper's run in its provider's environment. The provider's hooks
/// write each conversation they register into the run's file.
pub(crate) const RUN: &str = "COLLIE_SERVER_RUN";

fn run_file(root: &Path, run: &str) -> Result<PathBuf> {
    ensure!(commands::valid(run), "Invalid run");
    Ok(root.join("runs").join(run))
}

/// A run file is only ever this regular file, holding one conversation ID.
fn open_run(path: &Path, write: bool) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .read(!write)
        .write(write)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

fn registered(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut id = String::new();
    open_run(path, false)
        .ok()?
        .take(64)
        .read_to_string(&mut id)
        .ok()?;
    commands::valid(&id).then_some(id)
}

/// A wrapper started in a terminal that may still list an earlier
/// conversation, such as a shell where someone typed claude before. Only a
/// conversation its own provider registered is the wrapper's to restart.
pub(crate) struct Run {
    pub(crate) id: String,
    path: PathBuf,
}

impl Run {
    pub(super) fn create(root: &Path) -> Result<Self> {
        let id = host::random_hex::<16>()?;
        let path = run_file(root, &id)?;
        let dir = path.parent().context("Invalid state folder")?;
        host::create(dir)?;
        ensure!(dir.symlink_metadata()?.is_dir(), "Invalid runs folder");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)?;
        Ok(Self { id, path })
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Record that a provider started by a wrapper registered this
/// conversation, after the registration commits. Every ID has the same
/// length, so one write replaces the last. A run whose wrapper has gone
/// has no file, and none is made.
pub(crate) fn register_run(root: &Path, run: &str, agent: &str) -> Result<()> {
    use std::os::unix::fs::FileExt;
    ensure!(commands::valid(agent), "Invalid conversation");
    match open_run(&run_file(root, run)?, true) {
        Ok(file) => Ok(file.write_all_at(agent.as_bytes(), 0)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Stop Rex from starting anything in this terminal after a restart.
pub(super) fn clear_terminal(root: &Path) {
    if let Some(reporter) = Reporter::new(root) {
        reporter.clear();
    }
}

/// The conversation ended in this terminal. Also drop its saved folder.
pub(super) fn forget(root: &Path, id: &str) {
    if let Ok(path) = descriptor(root, id) {
        let _ = std::fs::remove_file(path);
    }
    clear_terminal(root);
}

/// Drop input the provider never read, so the shell that gets the terminal
/// back doesn't run a queued chat message as a command.
pub(super) fn discard_input() {
    // SAFETY: both calls only inspect or flush standard input.
    unsafe {
        if libc::isatty(0) == 1 {
            libc::tcflush(0, libc::TCIFLUSH);
        }
    }
}

/// The conversation tracked in a terminal, found by block alone: moving a
/// terminal to another Space changes its session.
pub(super) fn active(
    db: &Connection,
    block: &str,
) -> Result<Option<(String, [String; 2], String)>> {
    Ok(db
        .query_row(
            "SELECT id,session,block,cwd FROM agent_sessions WHERE block=? AND archived_at IS NULL",
            [block],
            |r| Ok((r.get(0)?, [r.get(1)?, r.get(2)?], r.get(3)?)),
        )
        .optional()?)
}

/// Follow the conversation tracked in this terminal. A provider can switch
/// conversations in place, such as Claude's /clear or a Codex fork.
pub(super) struct Watch {
    root: PathBuf,
    block: String,
    provider: String,
    config: PathBuf,
    owner: Option<Owner>,
    /// The run file of a wrapper that follows only its own conversations.
    run: Option<PathBuf>,
    reporter: Option<Reporter>,
    /// What this terminal's record says, after the last successful write.
    reported: Option<(String, String)>,
}

impl Watch {
    pub(super) fn new(
        root: &Path,
        block: &str,
        provider: &str,
        config: &Path,
        owner: Option<Owner>,
        run: Option<&Run>,
    ) -> Self {
        Self {
            root: root.to_owned(),
            block: block.to_owned(),
            provider: provider.to_owned(),
            config: config.to_owned(),
            owner,
            run: run.map(|run| run.path.clone()),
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
                    let looked = db.as_ref().map(|db| self.look(db));
                    match looked {
                        Some(Ok(found)) => self.update(found),
                        Some(Err(_)) => db = None,
                        None => (),
                    }
                    std::thread::sleep(POLL);
                }
            });
    }

    /// The conversation this terminal runs and its folder.
    fn look(&self, db: &Connection) -> Result<Option<(String, String)>> {
        let found = active(db, &self.block)?.map(|(id, _, cwd)| (id, cwd));
        let ours = |id: &String| {
            self.run
                .as_deref()
                .is_none_or(|run| registered(run).as_ref() == Some(id))
        };
        Ok(found.filter(|(id, _)| ours(id)))
    }

    fn update(&mut self, found: Option<(String, String)>) {
        // Keep the lock after the conversation closes: its provider may
        // still be exiting. Release it only for the next conversation here.
        if let Some((id, _)) = &found
            && self.owner.as_ref().is_none_or(|o| &o.id != id)
        {
            self.owner = None;
            self.owner = Owner::acquire(&self.root, id, Duration::ZERO)
                .ok()
                .flatten();
        }
        let owned = found.filter(|(id, _)| self.owner.as_ref().is_some_and(|o| &o.id == id));
        if owned == self.reported {
            return;
        }
        let Some(reporter) = &self.reporter else {
            return;
        };
        let written = match &owned {
            Some((id, cwd)) => {
                remember(&self.root, id, &self.provider, &self.config).is_ok()
                    && reporter.report(id, cwd)
            }
            None => reporter.clear(),
        };
        // A failed write is retried on the next look.
        if written {
            self.reported = owned;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccc";

    #[test]
    fn reports_follow_the_program_resume_format() {
        let command = stable(Path::new("/home/me"));
        // Rex compares this name with the reporting process. The launcher script never matches.
        assert_eq!(command.file_name().unwrap(), env!("CARGO_PKG_NAME"));
        let argv = [command.to_str().unwrap(), "restore", "abc"];
        let sequence = report(42, 1_800_000_000, &argv, Some("/work/repo"), "secret");
        let body = "pid=42:time=1800000000:argv=L2hvbWUvbWUvLmxvY2FsL2xpYi9jb2xsaWUvc2VydmVyL2N1cnJlbnQvY29sbGllLXNlcnZlcg==,cmVzdG9yZQ==,YWJj:cwd=L3dvcmsvcmVwbw==";
        let mac = format!("{:x}", Sha256::digest(format!("{body}:secret")));
        assert_eq!(sequence, format!("\x1b]7577;{body}:mac={mac}\x1b\\"));
        let cleared = clear(42, 7, "secret");
        let mac = format!("{:x}", Sha256::digest("pid=42:time=7:clear=1:secret"));
        assert_eq!(
            cleared,
            format!("\x1b]7577;pid=42:time=7:clear=1:mac={mac}\x1b\\")
        );
    }

    fn released(root: &Path, id: &str) -> bool {
        crate::testing::eventually(|| Owner::acquire(root, id, Duration::ZERO).unwrap().is_some())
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
        assert!(released(root.path(), A));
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
        assert_eq!(remembered(root.path(), B, "claude"), None);
        Ok(())
    }

    #[test]
    fn the_watch_holds_the_conversation_it_follows_until_the_next_one() -> Result<()> {
        let root = tempfile::tempdir()?;
        let address = ["s".to_owned(), "b".to_owned()];
        let held =
            |id| Ok::<_, anyhow::Error>(Owner::acquire(root.path(), id, Duration::ZERO)?.is_none());
        let mut watch = Watch::new(
            root.path(),
            &address[1],
            "claude",
            Path::new("/c"),
            None,
            None,
        );
        watch.update(Some((A.into(), "/work".into())));
        assert!(held(A)?);
        watch.update(Some((B.into(), "/work".into())));
        assert!(released(root.path(), A) && held(B)?);
        // Closed, but its provider may still be exiting.
        watch.update(None);
        assert!(held(B)?);
        // Another process holds the next conversation. Never report it here.
        let elsewhere = Owner::acquire(root.path(), C, Duration::ZERO)?;
        watch.update(Some((C.into(), "/work".into())));
        assert!(watch.owner.is_none() && released(root.path(), B));
        drop(elsewhere);
        watch.update(Some((C.into(), "/work".into())));
        assert!(held(C)?);
        Ok(())
    }

    #[test]
    fn a_terminal_is_found_by_block_after_it_moves() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../schema.sql"))?;
        db.execute(
            "INSERT INTO agent_sessions (id,provider,agent_id,session,block,cwd,title)
            VALUES ('a','claude','t','moved','b','/w','title')",
            [],
        )?;
        let found = active(&db, "b")?.context("active")?;
        assert_eq!(
            found,
            ("a".into(), ["moved".into(), "b".into()], "/w".into())
        );
        db.execute("UPDATE agent_sessions SET archived_at=1", [])?;
        assert!(active(&db, "b")?.is_none());
        Ok(())
    }

    #[test]
    fn a_wrapper_follows_only_what_its_provider_registered() -> Result<()> {
        let root = tempfile::tempdir()?;
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../schema.sql"))?;
        let open = |id: &str, agent: &str| {
            db.execute(
                "UPDATE agent_sessions SET archived_at=1 WHERE block='b'",
                [],
            )?;
            db.execute(
                "INSERT INTO agent_sessions (id,provider,agent_id,session,block,cwd,title)
                VALUES (?1,'claude',?2,'s','b','/w','title')
                ON CONFLICT(provider,agent_id) DO UPDATE SET archived_at=NULL",
                [id, agent],
            )
        };
        // Someone typed claude here earlier, and that conversation is still listed.
        open(A, "earlier")?;
        let run = Run::create(root.path())?;
        let watch = Watch::new(
            root.path(),
            "b",
            "claude",
            Path::new("/c"),
            None,
            Some(&run),
        );
        assert_eq!(watch.look(&db)?, None);
        // The new provider resumes the earlier conversation itself.
        register_run(root.path(), &run.id, A)?;
        assert_eq!(watch.look(&db)?, Some((A.into(), "/w".into())));
        // Then switches conversations in place.
        open(B, "next")?;
        assert_eq!(watch.look(&db)?, None);
        register_run(root.path(), &run.id, B)?;
        assert_eq!(watch.look(&db)?, Some((B.into(), "/w".into())));
        // Another wrapper's run never names this one's conversations.
        let other = Run::create(root.path())?;
        register_run(root.path(), &other.id, C)?;
        assert_eq!(watch.look(&db)?, Some((B.into(), "/w".into())));
        // Without a run file, nothing is written: the wrapper has gone.
        let path = run.path.clone();
        drop(run);
        register_run(root.path(), &crate::host::random_hex::<16>()?, A)?;
        assert!(!path.exists() && watch.look(&db)?.is_none());
        Ok(())
    }
}
