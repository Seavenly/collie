use super::{Agent, Evidence, config, config_key, location, now, reclaim, record, release, wait};
use crate::{commands, database, git::Checkout, host, launch::settings, rex, terminal::hooks};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, AtomicI32, Ordering},
    time::{Duration, Instant},
};

#[derive(clap::Args)]
pub(crate) struct Ticket {
    ticket: String,
    #[arg(long)]
    state: PathBuf,
    #[arg(long)]
    background_job: Option<String>,
    #[arg(long, alias = "background-config")]
    provider_config: Option<PathBuf>,
}

const EXPIRED: &str = "This resume request has already been used or expired.";
/// How long a replacement waits for the terminal it replaces to exit.
pub(super) const CLOSING: Duration = Duration::from_secs(10);

pub(super) struct Claim {
    pub(super) command: Command,
    pub(super) watch: record::Watch,
}

impl Ticket {
    fn pending(&self, db: &Connection) -> Result<Agent> {
        let id: String = db.query_row(
            "SELECT id FROM agent_sessions WHERE resume_ticket=? AND ticket_at>? AND archived_at IS NOT NULL",
            params![self.ticket, now()-30],
            |r| r.get(0),
        ).optional()?.context(EXPIRED)?;
        hooks::require_idle(db, &id)?;
        Agent::get(db, &id)
    }

    fn claim(&self, db: &mut Connection, address: &[String; 2]) -> Result<Claim> {
        let pending = self.pending(db)?;
        let owner = record::Owner::acquire(&self.state, &pending.id, CLOSING)?
            .context("This conversation is already running in another terminal.")?;
        let provider = &pending.provider;
        let config = self.provider_config.clone().unwrap_or(config(provider)?);
        ensure!(
            config.is_absolute(),
            "Invalid provider configuration folder."
        );
        let evidence = pending.inspect(db, &config, Some(self.background_job.as_deref()))?;
        let cwd = std::env::current_dir()?;
        let (mut command, stamp) =
            program(&self.state, provider, Some(&pending.id), &pending.thread, &config, evidence)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = self.pending(&tx)?;
        ensure!(
            current.id == pending.id
                && current.thread == pending.thread
                && current.provider == *provider
                && current.archived == pending.archived,
            EXPIRED
        );
        if stamp.is_some() {
            ensure!(
                location::select(&tx, &current)?.0.canonicalize()? == cwd,
                "The conversation folder changed before resume. Open it again from Archive."
            );
        }
        let checkout = wait(Checkout::inspect(&cwd));
        reclaim(
            &tx,
            &current.id,
            address,
            Some((&cwd, &checkout)),
            stamp.is_none(),
        )?;
        if let Some(stamp) = stamp {
            tx.execute(
                "UPDATE agent_sessions SET launch_stamp=? WHERE id=?",
                [&stamp, &current.id],
            )?;
            super::attention::started(&tx, &current.id)?;
        }
        tx.commit()?;
        command.env("COLLIE_SERVER_TITLE", &current.title);
        Ok(Claim {
            command,
            watch: record::Watch::new(
                &self.state,
                &address[1],
                provider,
                &config,
                Some(owner),
                None,
            ),
        })
    }

    pub(crate) async fn run(self) -> Result<()> {
        ensure!(commands::valid(&self.ticket), EXPIRED);
        let address = rex::terminal().await?;
        tokio::task::spawn_blocking(move || {
            let mut db = database::initialize(&self.state)?;
            let claim = match self.claim(&mut db, &address) {
                Ok(claim) => claim,
                Err(error) => {
                    release(&db, &self.ticket)?;
                    return Err(error);
                }
            };
            drop(db);
            claim.watch.start();
            run_provider(&self.state, &address, claim.command)
        })
        .await?
    }
}

pub(super) fn program(
    root: &Path,
    provider: &str,
    // None for a conversation Collie doesn't track yet, so it has no choice.
    agent: Option<&str>,
    thread: &str,
    config: &Path,
    evidence: Evidence,
) -> Result<(Command, Option<String>)> {
    let cwd = std::env::current_dir()?;
    let mut command = Command::new(
        host::executable(provider).context("Provider is unavailable on the Rex host.")?,
    );
    let key = config_key(provider);
    command.env_remove(key);
    if let Some(config) = host::provider_config(key, config)? {
        command.env(key, config);
    }
    command
        .env("COLLIE_SERVER_STATE", root)
        .env_remove("COLLIE_SERVER_LAUNCH")
        .env_remove(record::RUN)
        // Only the Collie wrapper reports this terminal's restart record.
        .env_remove("OSC7577_TOKEN");
    let stamp = match evidence {
        Evidence::Live(_) => {
            anyhow::bail!("This conversation is already running in another Rex terminal.")
        }
        Evidence::Viewer(job) => {
            ensure!(
                job.cwd.canonicalize()? == cwd,
                "Claude's background job changed folders before the viewer opened."
            );
            command.args(["attach", &job.id]);
            None
        }
        Evidence::Resume => {
            let (flags, stamp) = settings::arguments(provider, root)?;
            command
                .arg(if provider == "claude" {
                    "--resume"
                } else {
                    "resume"
                })
                .arg(thread)
                .args(flags)
                // Outside the launch stamp, which identifies Collie's hooks.
                .args(agent.map_or_else(Vec::new, |agent| {
                    let choice = crate::launch::model_choice::load(root, agent);
                    crate::launch::model_choice::arguments(provider, &choice)
                }))
                .env("COLLIE_SERVER_LAUNCH", &stamp);
            crate::workflows::attach(&mut command, provider, root);
            Some(stamp)
        }
    };
    Ok((command, stamp))
}

static STOPPING: AtomicBool = AtomicBool::new(false);
/// A termination the provider must get, even one sent before it started.
static TERMINATED: AtomicBool = AtomicBool::new(false);
static PROVIDER: AtomicI32 = AtomicI32::new(0);

fn terminate() {
    let pid = PROVIDER.load(Ordering::SeqCst);
    if TERMINATED.load(Ordering::SeqCst) && pid > 0 {
        // SAFETY: kill is async-signal-safe and names the unreaped provider.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}

extern "C" fn stopping(signal: libc::c_int) {
    STOPPING.store(true, Ordering::SeqCst);
    if signal == libc::SIGTERM {
        TERMINATED.store(true, Ordering::SeqCst);
        terminate();
    }
}

extern "C" fn ignore(_: libc::c_int) {}

/// Stay alive through a hangup or termination until the provider exits, and
/// leave Ctrl+C and Ctrl+\\ to the provider. Unlike SIG_IGN, a handler resets
/// to the default when the provider starts.
fn trap() {
    for signal in [libc::SIGINT, libc::SIGQUIT] {
        // SAFETY: the handler does nothing.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = ignore as *const () as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
    for signal in [libc::SIGHUP, libc::SIGTERM] {
        // SAFETY: the handler only stores atomics and calls kill.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = stopping as *const () as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
}

/// Whether the provider ended because the person left it. A restart or
/// shutdown hangs up the terminal and signals both processes, sometimes
/// the provider first, so wait briefly before treating an exit as final.
fn finished(status: &std::io::Result<std::process::ExitStatus>) -> bool {
    if status.as_ref().is_ok_and(|s| s.signal().is_some()) {
        return false;
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if STOPPING.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !STOPPING.load(Ordering::SeqCst)
}

/// Archive the conversation only when the person ended it. After a restart
/// or shutdown it stays open, so Rex can start it again in this terminal.
/// Archive whichever conversation the terminal holds by then: the provider
/// may have switched conversations in place.
pub(super) fn run_provider(root: &Path, address: &[String; 2], mut command: Command) -> Result<()> {
    let result = supervise(&mut command);
    if finished(&result) {
        let mut db = database::open(root, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        database::check(&tx)?;
        // A hangup can arrive while this waits for the write lock.
        if !STOPPING.load(Ordering::SeqCst)
            && let Some((id, address, _)) = record::active(&tx, &address[1])?
        {
            if commands::close::archive(&tx, &id, &address, None)? {
                hooks::remove_markers(root, &address)?;
            }
            tx.commit()?;
            record::forget(root, &id);
        }
    }
    record::discard_input();
    exit(result?)
}

/// Run a provider in this terminal and wait for it, as its wrapper. A
/// termination sent to the wrapper alone reaches the provider too.
pub(crate) fn supervise(command: &mut Command) -> std::io::Result<std::process::ExitStatus> {
    trap();
    command.spawn().and_then(|mut child| {
        PROVIDER.store(child.id() as i32, Ordering::SeqCst);
        // A termination that arrived while the provider was starting.
        terminate();
        let status = child.wait();
        // Never signal a reused process ID.
        PROVIDER.store(0, Ordering::SeqCst);
        status
    })
}

/// Exit as the provider did.
pub(crate) fn exit(status: std::process::ExitStatus) -> ! {
    std::process::exit(
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_claim_cannot_consume_or_clear_a_replacement_ticket() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../schema.sql"))?;
        db.execute(
            "INSERT INTO agent_sessions (id,provider,agent_id,session,block,cwd,title,archived_at)
            VALUES ('a','claude','t','s','b','/','title',1)",
            [],
        )?;
        let reserve = || {
            Ok::<_, anyhow::Error>(Ticket {
                ticket: super::super::reserve(&db, "a")?,
                state: PathBuf::new(),
                provider_config: None,
                background_job: None,
            })
        };
        let old = reserve()?;
        assert_eq!(old.pending(&db)?.id, "a");
        db.execute("UPDATE agent_sessions SET ticket_at=?", [now() - 30])?;
        assert!(old.pending(&db).is_err());
        let current = reserve()?;
        assert!(old.pending(&db).is_err());
        release(&db, &old.ticket)?;
        assert_eq!(current.pending(&db)?.id, "a");
        db.execute("UPDATE agent_sessions SET archived_at=NULL", [])?;
        assert!(current.pending(&db).is_err());
        Ok(())
    }
}
