//! Open a full conversation ID from a Today brief. Only newly imported
//! conversations need a separate reservation. Existing tasks use Archive.
use super::{Agent, Destination, Evidence, background, config, now, record, ticket, wait};
use crate::{
    Service, commands, database, host, launch::worktree, rex, runtime, terminal::hooks,
    transcript::lookup,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const EXPIRED: &str = "This conversation request has already been used or expired.";

fn tracked(db: &Connection, thread: &str) -> Result<Option<String>> {
    let rows = db
        .prepare(
            "SELECT id, archived_at IS NULL FROM agent_sessions
             WHERE agent_id=? ORDER BY archived_at IS NULL DESC",
        )?
        .query_map([thread], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(
        rows.len() < 2 || (rows[0].1 && !rows[1].1),
        "This conversation ID matches more than one provider. Use its exact Archive entry."
    );
    Ok(rows.into_iter().next().map(|r| r.0))
}

fn existing(service: &Service, db: &mut Connection, id: &str) -> Result<Value> {
    let agent = Agent::get(db, id)?;
    if agent.archived.is_none() {
        let [session, block] = &agent.address;
        let exists = wait(crate::launch::session_exists(session))?
            && wait(rex::call(
                "session.list_blocks",
                json!({"session_id":session}),
            ))?["blocks"]
                .as_array()
                .context("Missing Rex blocks")?
                .iter()
                .any(|b| b["block_id"] == *block);
        if !exists {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current = Agent::get(&tx, id)?;
            if current.last == agent.last
                && commands::close::archive(&tx, id, &agent.address, None)?
            {
                hooks::remove_markers(&service.root, &agent.address)?;
            }
            tx.commit()?;
        }
    }
    super::open(service, id, &json!({}), false)
}

fn destination(
    root: &Path,
    db: &Connection,
    anchor: &Value,
    cwd: &Path,
    title: &str,
) -> Result<Destination> {
    if !anchor.is_null() {
        let address = (
            rex::target("session", anchor["session"].as_str())?,
            rex::target("block", anchor["block"].as_str())?,
        );
        if let Ok(Some(path)) = wait(worktree::directory(root, &address))
            && path == cwd
        {
            return Ok(Destination::Window(address.0));
        }
    }
    let catalog = wait(rex::call("session.list", json!({})))?;
    let sessions = catalog["sessions"]
        .as_array()
        .context("Missing Rex sessions")?;
    let mut stmt = db.prepare(
        "SELECT session FROM agent_sessions WHERE cwd=? AND archived_at IS NULL ORDER BY rowid DESC",
    )?;
    for row in stmt.query_map([text(cwd)?], |row| row.get::<_, String>(0))? {
        let id = row?;
        if sessions.iter().any(|s| s["session_id"] == id) {
            return Ok(Destination::Window(id));
        }
    }
    Ok(Destination::Space(
        cwd.file_name()
            .and_then(|v| v.to_str())
            .unwrap_or(title)
            .into(),
    ))
}

fn text(path: &Path) -> Result<&str> {
    path.to_str().context("Invalid conversation path.")
}

fn label(value: Option<&Value>, provider: &str, cwd: &Path) -> Result<String> {
    let message = "Use a conversation label of up to 128 characters.";
    let title = match value {
        Some(v) => v.as_str().context(message)?,
        None => "",
    };
    ensure!(
        title.chars().count() <= 128 && !title.chars().any(char::is_control),
        message
    );
    if !title.trim().is_empty() {
        return Ok(title.trim().into());
    }
    let name = if provider == "claude" {
        "Claude"
    } else {
        "Codex"
    };
    let folder = cwd.file_name().and_then(|v| v.to_str()).unwrap_or_default();
    Ok(format!("{name} · {folder}").chars().take(128).collect())
}

fn live(
    thread: &str,
    config: &Path,
    jobs: &[Value],
    source: &lookup::Transcript,
) -> Result<Option<[String; 2]>> {
    #[cfg(target_os = "linux")]
    {
        super::process::untracked(thread, config, jobs, source)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (thread, config, jobs, source);
        anyhow::bail!(
            "This Rex host cannot verify whether an untracked conversation is already running."
        )
    }
}

fn release(db: &Connection, key: &str) -> Result<()> {
    db.execute("DELETE FROM conversation_opens WHERE ticket=?", [key])?;
    Ok(())
}

pub(crate) fn open(service: &Service, data: &Value) -> Result<Value> {
    let message = "Use the full conversation ID from the brief.";
    let thread = data["conversation"].as_str().context(message)?;
    ensure!(
        Uuid::parse_str(thread).is_ok_and(|id| id.to_string() == thread),
        message
    );
    let root = service.root.as_path();
    let mut db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    if let Some(id) = tracked(&db, thread)? {
        return existing(service, &mut db, &id);
    }
    let source = lookup::discover(thread, None, None)?;
    let claude = config("claude")?;
    let jobs = wait(runtime::background::list(&claude)).unwrap_or_default();
    let job = background(&jobs, thread)?;
    let (provider, folder, cwd) = if let Some(job) = &job {
        if let Some(source) = source {
            ensure!(
                source.provider == "claude",
                "Both providers have this conversation ID. Open it from the provider directly."
            );
            ensure!(
                source.cwd.canonicalize()? == job.cwd.canonicalize()?,
                "Claude's background job and transcript disagree on the original folder."
            );
        }
        ("claude", claude, job.cwd.clone())
    } else {
        let source=source.context("No matching Claude or Codex transcript or active Claude background job was found on this Rex host.")?;
        let folder = config(source.provider)?;
        if let Some([session, block]) = live(thread, &folder, &jobs, &source)? {
            return Ok(json!({"session":session,"block":block}));
        }
        (source.provider, folder, source.cwd)
    };
    ensure!(
        cwd.is_dir(),
        "This conversation's original folder no longer exists on the Rex host."
    );
    ensure!(
        host::executable(provider).is_some(),
        "Provider is unavailable on the Rex host."
    );
    let title = label(data.get("label"), provider, &cwd)?;
    let destination = destination(root, &db, &data["anchor"], &cwd, &title)?;
    let key = Uuid::new_v4().simple().to_string();
    let program = vec![
        text(&crate::host::current_exe()?)?.into(),
        "conversation-ticket".into(),
        key.clone(),
        "--state".into(),
        text(&root.canonicalize()?)?.into(),
    ];
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(id) = tracked(&tx, thread)? {
        drop(tx);
        return existing(service, &mut db, &id);
    }
    let at = now();
    tx.execute("DELETE FROM conversation_opens WHERE opened<=?", [at - 30])?;
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO conversation_opens
        (conversation,ticket,provider,config,cwd,title,opened,background_job) VALUES (?,?,?,?,?,?,?,?)",
        params![thread,key,provider,text(&folder)?,text(&cwd)?,title,at,job.map(|j|j.id)],
    )?;
    ensure!(inserted == 1, "This conversation is already starting.");
    tx.commit()?;
    let result = wait(destination.program(&title, &cwd, program));
    if result.is_err() {
        release(&db, &key)?;
    }
    result
}

#[derive(clap::Args)]
pub(crate) struct Ticket {
    ticket: String,
    #[arg(long)]
    state: PathBuf,
}

#[derive(PartialEq)]
struct Pending {
    thread: String,
    provider: String,
    folder: PathBuf,
    cwd: PathBuf,
    title: String,
    job: Option<String>,
}

impl Ticket {
    fn pending(&self, db: &Connection) -> Result<Pending> {
        db.query_row(
            "SELECT conversation,provider,config,cwd,title,background_job
            FROM conversation_opens WHERE ticket=? AND opened>?",
            params![self.ticket, now() - 30],
            |r| {
                Ok(Pending {
                    thread: r.get(0)?,
                    provider: r.get(1)?,
                    folder: r.get::<_, String>(2)?.into(),
                    cwd: r.get::<_, String>(3)?.into(),
                    title: r.get(4)?,
                    job: r.get(5)?,
                })
            },
        )
        .optional()?
        .context(EXPIRED)
    }

    fn claim(&self, db: &mut Connection, address: &[String; 2]) -> Result<ticket::Claim> {
        let pending = self.pending(db)?;
        let Pending {
            provider,
            thread,
            folder,
            cwd,
            title,
            ..
        } = &pending;
        ensure!(
            matches!(provider.as_str(), "claude" | "codex")
                && folder.is_absolute()
                && cwd.is_absolute()
                && Uuid::parse_str(thread).is_ok_and(|u| u.to_string() == *thread),
            EXPIRED
        );
        ensure!(
            std::env::current_dir()? == cwd.canonicalize()?,
            "Rex could not reopen the conversation's original folder."
        );
        let jobs = if provider == "claude" {
            wait(runtime::background::list(folder)).unwrap_or_default()
        } else {
            Vec::new()
        };
        let job = background(&jobs, thread)?;
        ensure!(
            job.as_ref().map(|j| &j.id) == pending.job.as_ref(),
            "Claude's background job changed before the terminal opened. Try again."
        );
        let evidence = if let Some(job) = job {
            Evidence::Viewer(job)
        } else {
            let source = lookup::discover(thread, Some(provider), Some(folder))?
                .filter(|s| s.cwd == *cwd)
                .context("The source transcript changed before the resume started.")?;
            ensure!(
                live(thread, folder, &jobs, &source)?.is_none(),
                "This conversation is already running in another Rex terminal."
            );
            Evidence::Resume
        };
        let (mut command, stamp) =
            ticket::program(&self.state, provider, None, thread, folder, evidence)?;
        let import = wait(hooks::Import::prepare(cwd, title, stamp.is_none()))?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            self.pending(&tx)? == pending && tracked(&tx, thread)?.is_none(),
            EXPIRED
        );
        release(&tx, &self.ticket)?;
        let id = import.register(&tx, &self.state, provider, thread, address)?;
        tx.execute(
            "UPDATE agent_sessions SET launch_stamp=? WHERE id=?",
            params![stamp, id],
        )?;
        if stamp.is_some() {
            super::attention::started(&tx, &id)?;
        }
        tx.commit()?;
        command.env("COLLIE_SERVER_TITLE", title);
        // The import holds no lock yet. The watch takes it on its first look.
        let watch = record::Watch::new(&self.state, &address[1], provider, folder, None, None);
        Ok(ticket::Claim { command, watch })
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
            ticket::run_provider(&self.state, &address, claim.command)
        })
        .await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_id_prefers_a_unique_active_provider_and_rejects_ambiguity() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../schema.sql"))?;
        assert_eq!(tracked(&db, "t")?, None);
        db.execute_batch(
            "INSERT INTO agent_sessions (id,provider,agent_id,session,block,cwd,title,archived_at)
            VALUES ('a','claude','t','s','b','/','old',1);",
        )?;
        assert_eq!(tracked(&db, "t")?.as_deref(), Some("a"));
        db.execute_batch(
            "INSERT INTO agent_sessions (id,provider,agent_id,session,block,cwd,title)
            VALUES ('b','codex','t','s','b2','/','new');",
        )?;
        assert_eq!(tracked(&db, "t")?.as_deref(), Some("b"));
        db.execute("UPDATE agent_sessions SET archived_at=NULL", [])?;
        assert!(tracked(&db, "t").is_err());
        db.execute("UPDATE agent_sessions SET archived_at=1", [])?;
        assert!(tracked(&db, "t").is_err());
        Ok(())
    }

    #[test]
    fn labels_are_single_line_and_bounded_in_characters() -> Result<()> {
        let cwd = Path::new("/work/repo");
        assert_eq!(label(None, "claude", cwd)?, "Claude · repo");
        assert_eq!(label(Some(&json!("  Task  ")), "codex", cwd)?, "Task");
        for invalid in [json!(null), json!("first\nsecond"), json!("x".repeat(129))] {
            assert!(label(Some(&invalid), "codex", cwd).is_err());
        }
        let title = "文".repeat(128);
        assert_eq!(label(Some(&json!(title)), "codex", cwd)?, title);
        Ok(())
    }
}
