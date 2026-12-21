//! Restart an idle conversation in its old slot. Recheck turn state while
//! holding the close lock. Reserve the replacement before waiting for exit.
use super::{Agent, launch, release, reserve, wait};
use crate::{commands, host, provider, rex, terminal::hooks};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use rustix::process::{Pid, test_kill_process};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::{Duration, Instant},
};

fn idle(db: &Connection, id: &str) -> Result<Agent> {
    let row = Agent::get(db, id)?;
    ensure!(row.archived.is_none(), "This session isn't running.");
    ensure!(
        !row.viewer,
        "This terminal views a Claude background job. Restart the job in Claude."
    );
    hooks::require_idle(db, id)?;
    ensure!(
        !db.prepare("SELECT 1 FROM agent_activity WHERE agent=? AND phase='working'")?
            .exists([id])?,
        "This session is working. Restart it when its turn ends."
    );
    let prefix = format!("{}:", row.provider);
    ensure!(!db.prepare("SELECT 1 FROM questions WHERE agent=?1 AND session=?2 AND block=?3 AND resolved IS NULL
        AND (kind='approval' OR substr(event_key,1,length(?4))=?4)")?
        .exists(params![id,row.address[0],row.address[1],prefix])?,
        "This session is asking something. Answer it before restarting.");
    Ok(row)
}

// Wait for provider descendants and the foreground shell. Other helpers
// may outlive the terminal and are never signaled by a restart.
fn descendants(roots: &HashSet<i32>, program: &str, listing: &str) -> HashSet<i32> {
    let mut children: HashMap<i32, Vec<(i32, bool)>> = HashMap::new();
    for line in listing.lines() {
        let mut fields = line.split_ascii_whitespace();
        if let (Some(pid), Some(parent), Some(arg)) = (
            fields.next().and_then(|s| s.parse::<i32>().ok()),
            fields.next().and_then(|s| s.parse::<i32>().ok()),
            fields.next(),
        ) {
            children.entry(parent).or_default().push((
                pid,
                Path::new(arg).file_name().is_some_and(|v| v == program),
            ));
        }
    }
    let mut result = roots.clone();
    let mut pending: Vec<_> = roots.iter().copied().collect();
    while let Some(parent) = pending.pop() {
        if let Some(list) = children.remove(&parent) {
            for (pid, provider) in list {
                pending.push(pid);
                if provider {
                    result.insert(pid);
                }
            }
        }
    }
    result
}

fn running(row: &Agent) -> Result<HashSet<i32>> {
    let info = wait(rex::call(
        "com.superlogical.terminal.process",
        json!({
            "session_id":row.address[0],"block_id":row.address[1],"args":{}
        }),
    ))?;
    ensure!(
        info["last_exit"].is_null(),
        "This session's program has already exited."
    );
    let roots: HashSet<_> = ["child", "foreground"]
        .iter()
        .filter_map(|k| i32::try_from(info[*k]["pid"].as_i64()?).ok())
        .filter(|pid| *pid > 1)
        .collect();
    ensure!(
        !roots.is_empty(),
        "Rex could not verify the running provider terminal."
    );
    let mut cmd = tokio::process::Command::new("/bin/ps");
    cmd.args(["-axo", "pid=,ppid=,args="]);
    let bytes = wait(provider::output(cmd, 16 * 1024 * 1024, 5, false)).unwrap_or_default();
    Ok(descendants(
        &roots,
        &row.provider,
        &String::from_utf8_lossy(&bytes),
    ))
}

fn settle(mut running: HashSet<i32>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        running.retain(|&pid| {
            Pid::from_raw(pid)
                .is_some_and(|pid| test_kill_process(pid) != Err(rustix::io::Errno::SRCH))
        });
        if running.is_empty() {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "The session is still closing. Resume it from Archive once it exits."
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub(super) fn restart(root: &Path, db: &mut Connection, id: &str) -> Result<Value> {
    let initial = idle(db, id)?;
    ensure!(
        host::executable(&initial.provider).is_some(),
        "{} is unavailable on the Rex host.",
        initial.provider
    );
    ensure!(
        std::env::var("REX_SESSION").ok().as_ref() != Some(&initial.address[0])
            || std::env::var("REX_BLOCK").ok().as_ref() != Some(&initial.address[1]),
        "A session can't restart itself. Restart it from Collie or another terminal."
    );
    // Refuse to close the old terminal if we already know the replacement
    // would be unsafe. Launch and claim must still check for later changes.
    let config = super::config(&initial.provider)?;
    match initial.inspect(db, &config, None)? {
        super::Evidence::Live(address) => ensure!(
            address == initial.address,
            "This conversation is running in another Rex terminal."
        ),
        super::Evidence::Viewer(_) => anyhow::bail!("Restart the background job in Claude."),
        super::Evidence::Resume => (),
    }
    let pids = running(&initial)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row = idle(&tx, id)?;
    ensure!(
        initial.address == row.address && initial.last == row.last,
        "The conversation changed. Check its terminal before restarting."
    );
    let mut data = row.target();
    data["agent"] = json!(id);
    data["background_viewer"] = false.into();
    commands::close::apply(&tx, root, &data)?;
    let ticket = reserve(&tx, id)?;
    let archived = Agent::get(&tx, id)?;
    tx.commit()?;
    let result = settle(pids).and_then(|_| launch(root, db, archived, &ticket));
    if result.is_err() {
        release(db, &ticket)?;
    }
    result
}

pub(crate) fn cli(root: &Path, db: &mut Connection, conversation: &str) -> Result<Value> {
    let id: String = db
        .query_row(
            "SELECT id FROM agent_sessions WHERE agent_id=? AND archived_at IS NULL",
            [conversation],
            |r| r.get(0),
        )
        .optional()?
        .with_context(|| {
            format!("No live Claude or Codex session runs conversation {conversation}.")
        })?;
    restart(root, db, &id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_wait_for_roots_and_their_provider_descendants() {
        let listing = "2 1 zsh\n3 2 wrapper\n4 3 /bin/codex resume id\n5 4 helper\n6 1 codex";
        assert_eq!(
            descendants(&HashSet::from([2]), "codex", listing),
            HashSet::from([2, 4])
        );
    }

    #[test]
    fn provider_prompts_and_viewers_block_restart() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../../schema.sql"))?;
        db.execute_batch(
            "INSERT INTO agent_sessions (id,provider,agent_id,session,block,cwd,title)
            VALUES ('a','claude','t','s','b','/','title');
            INSERT INTO questions (id,session,block,event_key,body,created,agent)
            VALUES ('q','s','b','claude:prompt','question',1,'a');",
        )?;
        assert!(idle(&db, "a").is_err());
        db.execute("UPDATE questions SET resolved=2", [])?;
        idle(&db, "a")?;
        db.execute("UPDATE agent_sessions SET background_viewer=1", [])?;
        assert!(idle(&db, "a").is_err());
        Ok(())
    }
}
