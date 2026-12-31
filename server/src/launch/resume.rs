//! Reserve a conversation before checking external evidence. The provider
//! terminal repeats the checks and consumes the exact claim under the same
//! write lock used by SessionStart and cleanup.
pub(crate) mod attention;
pub(crate) mod conversation;
pub(crate) mod deferred;
pub(crate) mod inbox;
pub(super) mod location;
#[cfg(target_os = "linux")]
mod process;
mod record;
pub(crate) mod restart;
mod restore;
mod ticket;

use super::Destination;
use crate::{Service, commands, database, git::Checkout, host, runtime, terminal::hooks};
use anyhow::{Context, Result, ensure};
pub(crate) use record::{RUN, Run, register_run};
pub(crate) use restore::{Restore, status as restore_status};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
pub(crate) use ticket::Ticket;
pub(crate) use ticket::{exit, supervise};

/// Follow the conversation in a terminal that started its provider directly,
/// so Rex can start that conversation again after a restart. The provider
/// needs the run in its environment, and the run lasts until it exits.
pub(crate) fn follow(root: &Path, block: &str, provider: &str) -> Result<Run> {
    let run = Run::create(root)?;
    record::Watch::new(root, block, provider, &config(provider)?, None, Some(&run)).start();
    Ok(run)
}

fn wait<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Handle::current().block_on(future)
}
fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}
fn config_key(provider: &str) -> &'static str {
    if provider == "claude" {
        "CLAUDE_CONFIG_DIR"
    } else {
        "CODEX_HOME"
    }
}
fn config(provider: &str) -> Result<PathBuf> {
    let p =
        host::variable(config_key(provider)).unwrap_or(host::home()?.join(format!(".{provider}")));
    Ok(p.canonicalize().unwrap_or(std::path::absolute(p)?))
}

struct Agent {
    id: String,
    provider: String,
    thread: String,
    title: String,
    address: [String; 2],
    archived: Option<i64>,
    last: i64,
    ticket: Option<String>,
    issued: Option<i64>,
    viewer: bool,
    position: Option<usize>,
    cwd: String,
    root: Option<String>,
    main: Option<String>,
    identity: Option<String>,
    stamp: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Inspection {
    Resume,
    Restart,
    DeferredRestart,
    Message,
}

impl Agent {
    fn get(db: &Connection, id: &str) -> Result<Self> {
        let row = db.query_row(
            "SELECT id,provider,agent_id,title,session,block,archived_at,last_archived_at,
            resume_ticket,ticket_at,background_viewer,window_position,cwd,checkout_root,main_checkout,checkout_identity,worktree_stamp
            FROM agent_sessions WHERE id=?",
            [id],
            |r| Ok(Self {
                id: r.get(0)?,
                provider: r.get(1)?,
                thread: r.get(2)?,
                title: r.get(3)?,
                address: [r.get(4)?, r.get(5)?],
                archived: r.get(6)?,
                last: r.get(7)?,
                ticket: r.get(8)?,
                issued: r.get(9)?,
                viewer: r.get(10)?,
                position: r.get::<_, Option<i64>>(11)?.and_then(|i| i.try_into().ok()),
                cwd: r.get(12)?,
                root: r.get(13)?,
                main: r.get(14)?,
                identity: r.get(15)?,
                stamp: r.get(16)?,
            }),
        ).optional()?.context("Agent session is unavailable.")?;
        ensure!(
            matches!(row.provider.as_str(), "claude" | "codex"),
            "Unknown provider."
        );
        Ok(row)
    }
    fn target(&self) -> Value {
        json!({"session":self.address[0],"block":self.address[1]})
    }
    fn inspect(
        &self,
        db: &Connection,
        config: &Path,
        expected: Option<Option<&str>>,
    ) -> Result<Evidence> {
        self.inspect_for_restart(db, config, expected, None, Inspection::Resume)
    }

    fn inspect_for_restart(
        &self,
        db: &Connection,
        config: &Path,
        expected: Option<Option<&str>>,
        closing: Option<&std::collections::HashSet<i32>>,
        purpose: Inspection,
    ) -> Result<Evidence> {
        let mut jobs = if self.provider == "claude" {
            let list = wait(runtime::background::list(config));
            if closing.is_some() {
                list.context(
                    "Could not check Claude for active work. Retry when Claude is available.",
                )?
            } else {
                list.unwrap_or_default()
            }
        } else {
            Vec::new()
        };
        if let Some(pids) = closing {
            if matches!(purpose, Inspection::DeferredRestart | Inspection::Message)
                && self.provider == "claude"
            {
                ensure!(
                    jobs.iter()
                        .any(|j| j["kind"] == "interactive" && j["sessionId"] == self.thread),
                    "Claude has not confirmed this conversation."
                );
            }
            restart::check_interactive(&mut jobs, &self.thread, pids, purpose)?;
        }
        let job = background(&jobs, &self.thread)?;
        if let Some(expected) = expected {
            ensure!(
                job.as_ref().map(|j| j.id.as_str()) == expected,
                "Claude's background job changed before the terminal opened. Try again."
            );
        }
        if let Some(job) = job {
            ensure!(
                job.cwd.is_dir(),
                "Claude's background job folder is unavailable on this Rex host."
            );
            return Ok(Evidence::Viewer(job));
        }
        ensure!(
            !self.viewer,
            "Claude's active background job could not be verified. Check Claude's agent view."
        );
        #[cfg(target_os = "linux")]
        if let Some(address) = process::live(db, self, config, &jobs)? {
            return Ok(Evidence::Live(address));
        }
        #[cfg(not(target_os = "linux"))]
        let _ = db;
        Ok(Evidence::Resume)
    }
}

enum Evidence {
    Viewer(Job),
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "Only Linux procfs can prove a live terminal")
    )]
    Live([String; 2]),
    Resume,
}
struct Job {
    id: String,
    cwd: PathBuf,
}

fn background(jobs: &[Value], thread: &str) -> Result<Option<Job>> {
    let mut matches = jobs.iter().filter(|job| job["sessionId"] == thread);
    let Some(job) = matches.next() else {
        return Ok(None);
    };
    ensure!(
        matches.next().is_none(),
        "More than one Claude background job has this conversation ID."
    );
    let invalid = "The exact Claude background job could not be verified.";
    let id = job["id"].as_str().context(invalid)?;
    let cwd = job["cwd"].as_str().context(invalid)?;
    ensure!(
        job["kind"] == "background"
            && id.len() == 8
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && jobs.iter().filter(|j| j["id"] == id).count() == 1
            && !cwd.contains('\0')
            && Path::new(cwd).is_absolute(),
        invalid
    );
    Ok(Some(Job {
        id: id.to_owned(),
        cwd: cwd.into(),
    }))
}

fn reclaim(
    db: &Connection,
    id: &str,
    address: &[String; 2],
    checkout: Option<(&Path, &Checkout)>,
    viewer: bool,
) -> Result<()> {
    ensure!(
        !db.prepare(
            "SELECT 1 FROM agent_sessions WHERE session=? AND block=? AND archived_at IS NULL"
        )?
        .exists(params![address[0], address[1]])?,
        "This terminal already belongs to another conversation."
    );
    if let Some((cwd, checkout)) = checkout {
        checkout.assign(db, id)?;
        db.execute(
            "UPDATE agent_sessions SET
            checkout_root=coalesce(?1,CASE WHEN cwd=?2 THEN checkout_root END),
            main_checkout=coalesce(?3,CASE WHEN cwd=?2 THEN main_checkout END),
            checkout_identity=coalesce(?4,CASE WHEN cwd=?2 THEN checkout_identity END),
            worktree_stamp=CASE WHEN ?1 IS NULL AND cwd=?2 THEN worktree_stamp ELSE ?5 END,
            cwd=?2 WHERE id=?6",
            params![
                checkout.root,
                cwd.to_str().context("Invalid folder")?,
                checkout.main,
                checkout.identity,
                checkout.stamp,
                id
            ],
        )?;
    }
    db.execute("UPDATE agent_sessions SET session=?,block=?,archived_at=NULL,resume_ticket=NULL,ticket_at=NULL,
        window_position=NULL,background_viewer=? WHERE id=?",params![address[0],address[1],viewer,id])?;
    hooks::relocate(db, id, address)?;
    db.execute("DELETE FROM agent_archive_hidden WHERE agent=?", [id])?;
    Ok(())
}

fn release(db: &Connection, ticket: &str) -> Result<()> {
    db.execute(
        "UPDATE agent_sessions SET resume_ticket=NULL,ticket_at=NULL WHERE resume_ticket=?",
        [ticket],
    )?;
    Ok(())
}

fn launch(root: &Path, db: &mut Connection, initial: Agent, ticket: &str, fallback: Option<&str>) -> Result<Value> {
    ensure!(
        host::executable(&initial.provider).is_some(),
        "{} is unavailable on the Rex host.",
        initial.provider
    );
    let config = config(&initial.provider)?;
    let evidence = initial.inspect(db, &config, None)?;
    let existing = if let Evidence::Live([session, block]) = &evidence {
        let address = (session.clone(), block.clone());
        wait(super::worktree::directory(root, &address))?.map(|cwd| {
            let checkout = wait(Checkout::inspect(&cwd));
            (cwd, checkout)
        })
    } else {
        None
    };
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = Agent::get(&tx, &initial.id)?;
    hooks::require_idle(&tx, &row.id)?;
    if row.archived.is_none() {
        return Ok(row.target());
    }
    ensure!(
        row.ticket.as_deref() == Some(ticket)
            && row.archived == initial.archived
            && row.thread == initial.thread
            && row.provider == initial.provider,
        "The resume request changed. Check Archive and try again."
    );
    if let Evidence::Live(address) = evidence {
        reclaim(
            &tx,
            &row.id,
            &address,
            existing.as_ref().map(|(cwd, c)| (cwd.as_path(), c)),
            false,
        )?;
        tx.commit()?;
        return Ok(json!({"session":address[0],"block":address[1]}));
    }
    tx.execute(
        "UPDATE agent_sessions SET ticket_at=? WHERE id=?",
        params![now(), row.id],
    )?;
    tx.commit()?;
    let mut command = vec![
        host::current_exe()?
            .to_str()
            .context("Invalid server path")?
            .into(),
        "resume-ticket".into(),
        ticket.into(),
        "--provider-config".into(),
        config.to_str().context("Invalid config directory")?.into(),
        "--state".into(),
        root.canonicalize()?
            .to_str()
            .context("Invalid state directory")?
            .into(),
    ];
    let (cwd, main) = if let Evidence::Viewer(job) = evidence {
        command.extend(["--background-job".to_owned(), job.id]);
        let checkout = wait(Checkout::inspect(&job.cwd));
        (job.cwd, checkout.main)
    } else {
        location::select(db, &row)?
    };
    let original = &row.address[0];
    let destination = match location::space(db, original, fallback, &cwd, main.as_deref())? {
        Some(session) if &session == original && row.position.is_some() => {
            Destination::Restore(session, row.position.unwrap())
        }
        Some(session) => Destination::Window(session),
        None => Destination::Space(
            cwd.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&row.title)
                .into(),
        ),
    };
    wait(destination.program(&row.title, &cwd, command))
}

pub(super) fn open(service: &Service, id: &str, data: &Value, restarting: bool) -> Result<Value> {
    let generation = data
        .get("archived_at")
        .map(|v| {
            v.as_i64()
                .filter(|n| *n >= 0)
                .context("Invalid archive generation.")
        })
        .transpose()?;
    let root = service.root.as_path();
    let mut db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    crate::cleanup::recover(root, &mut db)?;
    if restarting {
        return restart::restart(root, &mut db, id);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = Agent::get(&tx, id)?;
    ensure!(
        generation.is_none_or(|at| row.archived.unwrap_or(row.last) == at),
        "The archived conversation changed. Refresh Archive and try again."
    );
    hooks::require_idle(&tx, id)?;
    if row.archived.is_none() {
        return Ok(row.target());
    }
    ensure!(
        row.issued.is_none_or(|at| at <= now() - 30),
        "This session is already starting."
    );
    let ticket = reserve(&tx, id)?;
    tx.commit()?;
    let result = launch(root, &mut db, row, &ticket, data["fallback_session"].as_str());
    if result.is_err() {
        release(&db, &ticket)?;
    }
    result
}

/// `POST /v1/agents/<id>/model` saves a model choice and restarts with it.
pub(crate) fn model_route(path: &str) -> Option<&str> {
    path.strip_prefix("/v1/agents/")?
        .strip_suffix("/model")
        .filter(|s| commands::valid(s))
}

pub(crate) fn route(path: &str) -> Option<&str> {
    let route = path.strip_prefix("/v1/agents/")?;
    route
        .strip_suffix("/resume")
        .or_else(|| route.strip_suffix("/restart"))
        .filter(|s| commands::valid(s))
}

fn reserve(tx: &Connection, id: &str) -> Result<String> {
    let ticket = uuid::Uuid::new_v4().simple().to_string();
    tx.execute(
        "UPDATE agent_sessions SET resume_ticket=?,ticket_at=? WHERE id=?",
        params![ticket, now(), id],
    )?;
    Ok(ticket)
}
