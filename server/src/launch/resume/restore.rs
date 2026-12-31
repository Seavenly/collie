//! Start a conversation again in the terminal Rex restored after a restart.
//! Rex runs `collie restore AGENT` from the record that the
//! terminal's Collie wrapper reported. Rex never retries a failed start and
//! may run a record more than once. So check that this terminal still owns
//! the conversation, retry transient failures here, and move a conversation
//! that can't start to Archive instead of leaving a shell that looks like it.
use super::{Agent, Evidence, config, location, record, ticket};
use crate::{commands, database, host, rex, terminal::hooks};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{path::Path, process::Command, time::Duration};

#[derive(clap::Args)]
pub(crate) struct Restore {
    agent: String,
}

enum Refusal {
    /// Another process runs the conversation. Leave it alone.
    Running,
    /// A later attempt may succeed, such as while the provider installs.
    Transient(anyhow::Error),
    Final(anyhow::Error),
}

struct Prepared {
    owner: record::Owner,
    command: Command,
    provider: String,
    config: std::path::PathBuf,
}

const ATTEMPTS: u32 = 5;

impl Restore {
    pub(crate) async fn run(self) -> Result<()> {
        ensure!(commands::valid(&self.agent), "Invalid conversation.");
        let root = host::state()?.canonicalize()?;
        let mut address = rex::terminal().await;
        for _ in 1..ATTEMPTS {
            if address.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            address = rex::terminal().await;
        }
        let address = address?;
        tokio::task::spawn_blocking(move || self.start(&root, &address)).await?
    }

    fn start(&self, root: &Path, address: &[String; 2]) -> Result<()> {
        let mut delay = Duration::from_secs(1);
        let mut attempt = 1;
        let error = loop {
            match self.prepare(root, address) {
                Ok(prepared) => {
                    let Prepared {
                        owner,
                        command,
                        provider,
                        config,
                    } = prepared;
                    record::Watch::new(root, &address[1], &provider, &config, Some(owner), None)
                        .start();
                    return ticket::run_provider(root, address, command);
                }
                Err(Refusal::Running) => {
                    record::discard_input();
                    eprintln!("This conversation is already running in another terminal.");
                    return Ok(());
                }
                Err(Refusal::Transient(_)) if attempt < ATTEMPTS => {
                    std::thread::sleep(delay);
                    delay *= 2;
                    attempt += 1;
                }
                Err(Refusal::Transient(error) | Refusal::Final(error)) => break error,
            }
        };
        let archived = self.give_up(root, address);
        // Last, so input typed while this waited can't reach the shell.
        record::discard_input();
        archived?;
        Err(error.context("Collie couldn't restore this conversation. Resume it from Archive."))
    }

    fn prepare(&self, root: &Path, address: &[String; 2]) -> Result<Prepared, Refusal> {
        let transient = Refusal::Transient;
        let mut db = database::initialize(root).map_err(transient)?;
        let id = &self.agent;
        let row = Agent::get(&db, id).map_err(Refusal::Final)?;
        owns(&row, address).map_err(Refusal::Final)?;
        hooks::require_idle(&db, id).map_err(transient)?;
        let owner = record::Owner::acquire(root, id, Duration::from_secs(3))
            .map_err(transient)?
            .ok_or(Refusal::Running)?;
        let provider = row.provider.clone();
        host::executable(&provider)
            .with_context(|| format!("{provider} is unavailable on the Rex host."))
            .map_err(transient)?;
        let config = match record::remembered(root, id, &provider) {
            Some(config) => config,
            None => config(&provider).map_err(Refusal::Final)?,
        };
        ensure_folder(&config).map_err(Refusal::Final)?;
        let (cwd, _) = location::select(&db, &row).map_err(Refusal::Final)?;
        std::env::set_current_dir(&cwd)
            .context("The conversation's folder is unavailable.")
            .map_err(Refusal::Final)?;
        let evidence = row.inspect(&db, &config, None).map_err(Refusal::Final)?;
        if let Evidence::Live(_) = evidence {
            return Err(Refusal::Running);
        }
        let (mut command, stamp) = ticket::program(root, &provider, Some(id), &row.thread, &config, evidence)
            .map_err(Refusal::Final)?;
        let title = commit(&mut db, &row, address, stamp.as_deref()).map_err(Refusal::Final)?;
        command.env("COLLIE_SERVER_TITLE", title);
        Ok(Prepared {
            owner,
            command,
            provider,
            config,
        })
    }

    /// Move the conversation to Archive when this terminal still owns it, so
    /// Collie stops treating the restored shell as the conversation. Either
    /// way, Rex must not start it here again.
    fn give_up(&self, root: &Path, address: &[String; 2]) -> Result<()> {
        let mut db = database::open(root, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        database::check(&tx)?;
        let mut archived = false;
        if let Some((id, address, _)) = record::active(&tx, &address[1])?
            && id == self.agent
        {
            archived = commands::close::archive(&tx, &id, &address, None)?;
            if archived {
                hooks::remove_markers(root, &address)?;
            }
        }
        tx.commit()?;
        if archived {
            record::forget(root, &self.agent);
        } else {
            record::clear_terminal(root);
        }
        Ok(())
    }
}

/// A terminal keeps its block when it moves to another Space. Collie
/// updates the session when it next looks.
fn owns(row: &Agent, address: &[String; 2]) -> Result<()> {
    ensure!(
        row.archived.is_none(),
        "This conversation was closed before the restart."
    );
    ensure!(
        row.address[1] == address[1],
        "This conversation moved to another terminal."
    );
    Ok(())
}

fn ensure_folder(config: &Path) -> Result<()> {
    ensure!(
        config.is_absolute(),
        "Invalid provider configuration folder."
    );
    Ok(())
}

/// Recheck under the write lock that this terminal still owns the
/// conversation, then record the launch for SessionStart.
fn commit(
    db: &mut Connection,
    initial: &Agent,
    address: &[String; 2],
    stamp: Option<&str>,
) -> Result<String> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = Agent::get(&tx, &initial.id)?;
    owns(&row, address)?;
    ensure!(
        row.thread == initial.thread && row.provider == initial.provider,
        "The conversation changed before it restarted."
    );
    hooks::require_idle(&tx, &row.id)?;
    tx.execute(
        "UPDATE agent_sessions SET launch_stamp=coalesce(?1,launch_stamp),background_viewer=?2 WHERE id=?3",
        params![stamp, stamp.is_none(), row.id],
    )?;
    if stamp.is_some() {
        super::attention::started(&tx, &row.id)?;
    }
    tx.commit()?;
    Ok(row.title)
}

/// Whether Rex would start each running conversation again after a
/// restart. Never shows a record's command or environment: either can hold
/// a secret.
pub(crate) async fn status(db: &Connection) -> Result<Vec<Value>> {
    let agents = db
        .prepare(
            "SELECT id,provider,title,session,block FROM agent_sessions
            WHERE archived_at IS NULL ORDER BY session,title",
        )?
        .query_map([], |r| {
            Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?])
        })?
        .collect::<rusqlite::Result<Vec<[String; 5]>>>()?;
    let mut rows = Vec::new();
    for [id, provider, title, session, block] in agents {
        let records = rex::call(
            "com.superlogical.terminal.program_resume_records",
            json!({"session_id":session,"block_id":block,"args":{}}),
        )
        .await;
        let (ready, reason) = match records {
            Ok(reply) => judge(&reply, &id),
            Err(_) => (false, "Rex could not read this terminal.".to_owned()),
        };
        rows.push(json!({"id":id,"provider":provider,"title":title,"ready":ready,"reason":reason}));
    }
    Ok(rows)
}

fn judge(reply: &Value, id: &str) -> (bool, String) {
    let records = reply["records"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let Some(chosen) = records.iter().find(|r| r["chosen"] == true) else {
        return (
            false,
            if records.is_empty() {
                "No restart record yet. Restart the conversation once with this Collie Server."
            } else {
                "Rex chose no restart record."
            }
            .to_owned(),
        );
    };
    if chosen["trusted"] != true {
        let reason = chosen["untrusted_reason"].as_str().unwrap_or("unknown");
        return (false, format!("Rex doesn't trust the record ({reason})."));
    }
    let names = chosen["command"]
        .as_array()
        .is_some_and(|c| c.len() == 3 && c[1] == record::RESTORE && c[2] == id);
    if chosen["rule"] != "collie" || !names {
        return (false, "Rex would start another command here.".to_owned());
    }
    (true, "Rex will start it again.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(db: &Connection) -> Result<Agent> {
        Agent::get(db, "a")
    }

    #[test]
    fn only_the_restored_terminal_may_start_its_conversation() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../schema.sql"))?;
        db.execute(
            "INSERT INTO agent_sessions (id,provider,agent_id,session,block,cwd,title)
            VALUES ('a','claude','t','s','b','/','title')",
            [],
        )?;
        let here = ["s".to_owned(), "b".to_owned()];
        let initial = agent(&db)?;
        owns(&initial, &here)?;
        owns(&initial, &["moved".to_owned(), "b".to_owned()])?;
        assert!(owns(&initial, &["s".to_owned(), "other".to_owned()]).is_err());
        assert_eq!(
            commit(&mut db, &initial, &here, Some("0123456789abcdef"))?,
            "title"
        );
        let stamp: String =
            db.query_row("SELECT launch_stamp FROM agent_sessions", [], |r| r.get(0))?;
        assert_eq!(stamp, "0123456789abcdef");
        db.execute("UPDATE agent_sessions SET agent_id='new'", [])?;
        assert!(commit(&mut db, &initial, &here, None).is_err());
        db.execute("UPDATE agent_sessions SET agent_id='t',archived_at=5", [])?;
        assert!(owns(&agent(&db)?, &here).is_err());
        assert!(commit(&mut db, &initial, &here, None).is_err());
        Ok(())
    }

    #[test]
    fn only_a_trusted_collie_record_for_the_same_conversation_is_ready() {
        let record = |rule: &str, id: &str| {
            json!({"records":[{"chosen":true,"trusted":true,"rule":rule,
                "command":["/home/.local/lib/collie/server/current/collie-server","restore",id]}]})
        };
        assert!(judge(&record("collie", "a"), "a").0);
        assert!(!judge(&record("collie", "b"), "a").0);
        assert!(!judge(&record("claude", "a"), "a").0);
        assert!(!judge(&json!({"records":[]}), "a").0);
        let untrusted = json!({"records":[{"chosen":true,"untrusted_reason":"no_rule"}]});
        let (ready, reason) = judge(&untrusted, "a");
        assert!(!ready && reason.contains("no_rule"));
    }
}
