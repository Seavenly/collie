//! Restart an idle conversation in its old slot. Recheck turn state while
//! holding the close lock. Reserve the replacement before waiting for exit.
use super::{Agent, Inspection, launch, release, reserve, wait};
use crate::{commands, host, provider, rex, terminal::hooks};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use rustix::process::{Pid, test_kill_process};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn idle(db: &Connection, id: &str) -> Result<Agent> {
    let row = interactive(db, id)?;
    ensure!(
        !db.prepare("SELECT 1 FROM agent_activity WHERE agent=? AND phase='working'")?
            .exists([id])?,
        "This session is working. Restart it when its turn ends."
    );
    Ok(row)
}

pub(super) fn interactive(db: &Connection, id: &str) -> Result<Agent> {
    let row = Agent::get(db, id)?;
    ensure!(row.archived.is_none(), "This session isn't running.");
    ensure!(
        !row.viewer,
        "This terminal views a Claude background job. Restart the job in Claude."
    );
    hooks::require_idle(db, id)?;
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

// Codex can finish a turn while a command continues. The event stream
// does not report every local child, so an unrecognized child means wait.
fn codex_clear(pids: &HashSet<i32>, listing: &str) -> bool {
    let processes: Vec<_> = listing
        .lines()
        .filter_map(|line| {
            let mut cols = line.split_ascii_whitespace();
            Some((
                cols.next()?.parse::<i32>().ok()?,
                cols.next()?.parse::<i32>().ok()?,
                Path::new(cols.next()?).file_name()?.to_str()?,
            ))
        })
        .collect();
    let owners: HashSet<i32> = processes
        .iter()
        .filter_map(|&(pid, _, name)| (name == "codex" && pids.contains(&pid)).then_some(pid))
        .collect();
    owners.len() == 1
        && processes.iter().all(|&(_, parent, name)| {
            !owners.contains(&parent) || matches!(name, "node_repl" | "codex-code-mode-host")
        })
}

pub(super) fn running(row: &Agent, deferred: bool) -> Result<HashSet<i32>> {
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
    let listing = String::from_utf8_lossy(&bytes);
    let pids = descendants(&roots, &row.provider, &listing);
    if deferred && row.provider == "codex" {
        ensure!(
            codex_clear(&pids, &listing),
            "Waiting for Codex commands to finish."
        );
    }
    Ok(pids)
}

// Newer Claude versions also list interactive terminals in agents --json.
// Only disregard the exact idle process this restart will close. Never
// relax the independent ownership checks during archive resume or launch.
pub(super) fn check_interactive(
    jobs: &mut Vec<Value>,
    thread: &str,
    closing: &HashSet<i32>,
    purpose: Inspection,
) -> Result<()> {
    let mut matches = jobs
        .iter()
        .enumerate()
        .filter(|(_, j)| j["sessionId"] == thread);
    let Some((index, job)) = matches.next() else {
        return Ok(());
    };
    if job["kind"] != "interactive" {
        return Ok(());
    }
    ensure!(
        matches.next().is_none(),
        "More than one Claude session owns this conversation."
    );
    let pid = job["pid"].as_i64().and_then(|v| i32::try_from(v).ok());
    ensure!(
        pid.is_some_and(|p| p > 1 && closing.contains(&p)),
        "Claude is running in another terminal or its process could not be verified."
    );
    ensure!(
        purpose == Inspection::Message || job["status"] == "idle",
        "Claude has active work. Wait for its agents and shells to finish before restarting."
    );
    jobs.remove(index);
    Ok(())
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
    attempt(root, db, id, None)?.context("Restart was not attempted.")
}

pub(super) fn attempt(
    root: &Path,
    db: &mut Connection,
    id: &str,
    request: Option<(&str, i64, bool)>,
) -> Result<Option<Value>> {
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
    let pids = running(&initial, request.is_some())?;
    let purpose = if request.is_some() {
        Inspection::DeferredRestart
    } else {
        Inspection::Restart
    };
    match initial.inspect_for_restart(db, &config, None, Some(&pids), purpose)? {
        super::Evidence::Live(address) => ensure!(
            address == initial.address,
            "This conversation is running in another Rex terminal."
        ),
        super::Evidence::Viewer(_) => anyhow::bail!("Restart the background job in Claude."),
        super::Evidence::Resume => (),
    }
    if let Some((_, _, confirmed)) = request {
        super::deferred::prompt(&initial)?;
        if !confirmed {
            return Ok(None);
        }
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some((token, revision, _)) = request {
        super::deferred::current(&tx, id, token, revision)?;
    }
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
    let result = settle(pids).and_then(|_| launch(root, db, archived, &ticket, None));
    if result.is_err() {
        release(db, &ticket)?;
    }
    result.map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_only_accepts_its_own_idle_interactive_process() {
        let closing = HashSet::from([42]);
        let idle = json!({"sessionId":"s","kind":"interactive","pid":42,"status":"idle"});
        let different = json!({"sessionId":"other","kind":"interactive","pid":77,"status":"busy"});
        let mut rows = vec![idle.clone(), different.clone()];
        check_interactive(&mut rows, "s", &closing, Inspection::Restart).unwrap();
        assert_eq!(rows, vec![different]);
        let mut active = idle.clone();
        active["status"] = "busy".into();
        assert!(
            check_interactive(
                &mut vec![active.clone()],
                "s",
                &closing,
                Inspection::Message
            )
            .is_ok()
        );
        assert!(
            check_interactive(
                &mut vec![active],
                "s",
                &HashSet::from([7]),
                Inspection::Message
            )
            .is_err()
        );
        for status in ["busy", "shell", "unknown"] {
            let mut job = idle.clone();
            job["status"] = status.into();
            assert!(check_interactive(&mut vec![job], "s", &closing, Inspection::Restart).is_err());
        }
        assert!(
            check_interactive(
                &mut vec![idle.clone()],
                "s",
                &HashSet::from([7]),
                Inspection::Restart
            )
            .is_err()
        );
        assert!(
            check_interactive(
                &mut vec![idle.clone(), idle],
                "s",
                &closing,
                Inspection::Restart
            )
            .is_err()
        );
        let mut jobs = vec![json!({"sessionId":"s","kind":"background"})];
        check_interactive(&mut jobs, "s", &closing, Inspection::Restart).unwrap();
        assert_eq!(jobs.len(), 1);
    }

    #[test]
    fn defer_codex_with_unfinished_commands() {
        let pids = HashSet::from([10]);
        let idle = "10 1 /bin/codex resume id\n11 10 node_repl";
        assert!(codex_clear(&pids, idle));
        assert!(!codex_clear(&pids, &format!("{idle}\n13 10 /bin/zsh")));
        assert!(!codex_clear(&pids, ""));
    }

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
