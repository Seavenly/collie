//! Recover only a quiet Claude transcript with positive evidence of the
//! current turn ending. A duration by itself is insufficient.
use super::Hook;
use crate::{database, host, transcript};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    os::unix::fs::MetadataExt,
    path::Path,
    time::{Duration, SystemTime},
};

struct Ending {
    completed: bool,
    reply: String,
    at: jiff::Timestamp,
}

fn ending(text: &str) -> Option<Ending> {
    let mut at = None;
    let mut completed = false;
    let mut interrupted = false;
    let mut reply = String::new();
    for line in text.lines().filter(|s| s.starts_with('{')) {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if record["isSidechain"] == true {
            continue;
        }
        let content = &record["message"]["content"];
        let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
        let texts = blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str());
        match record["type"].as_str() {
            Some("system")
                if matches!(
                    record["subtype"].as_str(),
                    Some("stop_hook_summary" | "turn_duration")
                ) =>
            {
                completed |= record["subtype"] == "stop_hook_summary";
                at = record["timestamp"].as_str().and_then(|s| s.parse().ok());
            }
            Some("user") => {
                if content
                    .as_str()
                    .into_iter()
                    .chain(texts)
                    .any(|s| s.trim_start().starts_with("[Request interrupted by user"))
                {
                    interrupted = true;
                    at = None;
                } else if transcript::prompt(&record)
                    .is_some_and(|p| content.is_string() || !p.trim().is_empty())
                {
                    completed = false;
                    interrupted = false;
                    reply.clear();
                    at = None;
                } else if blocks.iter().any(|b| b["type"] == "tool_result") {
                    completed = false;
                    at = None;
                }
            }
            Some("assistant") => {
                let said = texts.collect::<Vec<_>>().join("\n");
                if !said.trim().is_empty() {
                    reply = said.trim().to_owned();
                }
                completed = false;
                interrupted = false;
                at = None;
            }
            _ => (),
        }
    }
    if !completed && !interrupted {
        return None;
    }
    if !completed {
        reply.clear();
    }
    Some(Ending {
        completed,
        reply,
        at: at?,
    })
}

struct Candidate {
    agent: String,
    conversation: String,
    address: [String; 2],
    revision: i64,
    started: i64,
}

fn candidates(db: &Connection, cutoff: i64) -> Result<Vec<Candidate>> {
    let mut statement = db.prepare(
        "SELECT a.id,a.agent_id,a.session,a.block,p.revision,p.changed_at
        FROM agent_sessions a JOIN agent_activity p ON p.agent=a.id
        WHERE a.archived_at IS NULL AND a.provider='claude' AND a.background_viewer=0
        AND p.phase='working' AND p.turn IS NULL AND p.changed_at<?",
    )?;
    Ok(statement
        .query_map([cutoff], |r| {
            Ok(Candidate {
                agent: r.get(0)?,
                conversation: r.get(1)?,
                address: [r.get(2)?, r.get(3)?],
                revision: r.get(4)?,
                started: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn check(
    root: &Path,
    db: &mut Connection,
    projects: &Path,
    candidate: Candidate,
    cutoff: SystemTime,
) -> Result<()> {
    let Candidate {
        agent,
        conversation,
        address,
        started,
        revision,
    } = candidate;
    let Some(path) = transcript::latest(projects, &conversation) else {
        return Ok(());
    };
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.modified()? > cutoff {
        return Ok(());
    }
    let Some(end) = transcript::tail(&path, 4 * 1024 * 1024).and_then(|s| ending(&s)) else {
        return Ok(());
    };
    if end.at.as_second() < started.saturating_sub(1) || SystemTime::from(end.at) > cutoff {
        return Ok(());
    }
    let payload = json!({"transcript_path":path,"last_assistant_message":end.reply});
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // A prompt or a different owner can arrive while reading the tail.
    if !tx
        .prepare(
            "SELECT 1 FROM agent_sessions a JOIN agent_activity p ON a.id=p.agent
        WHERE a.id=?1 AND a.agent_id=?2 AND a.provider='claude' AND a.background_viewer=0
        AND a.id=(SELECT id FROM agent_sessions WHERE session=?3 AND block=?4
                  AND archived_at IS NULL ORDER BY rowid DESC LIMIT 1)
        AND p.revision=?5 AND p.changed_at=?6 AND p.phase='working' AND p.turn IS NULL",
        )?
        .exists(params![
            agent,
            conversation,
            address[0],
            address[1],
            revision,
            started
        ])?
    {
        return Ok(());
    }
    let current = path.symlink_metadata()?;
    if meta.dev() != current.dev()
        || meta.ino() != current.ino()
        || meta.len() != current.len()
        || meta.modified()? != current.modified()?
    {
        return Ok(());
    }
    Hook {
        db: &tx,
        root,
        provider: "claude",
        conversation,
        turn: String::new(),
        child: None,
        address,
        agent: Some(agent.clone()),
        payload: &payload,
        event: if end.completed { "Stop" } else { "SessionEnd" },
        tool: "",
    }
    .complete(&agent, end.completed)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn recover(root: &Path) -> Result<()> {
    let mut db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    let projects = host::variable("CLAUDE_CONFIG_DIR")
        .unwrap_or(host::home()?.join(".claude"))
        .join("projects");
    let cutoff = SystemTime::now() - Duration::from_secs(15);
    for row in candidates(
        &db,
        cutoff.duration_since(SystemTime::UNIX_EPOCH)?.as_secs() as i64,
    )? {
        if let Err(error) = check(root, &mut db, &projects, row, cutoff) {
            eprintln!("Could not verify a stalled Claude turn: {error}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transcript_requires_a_confirmed_end_for_the_last_turn() {
        let at = "2026-01-02T03:04:05Z";
        let stop = json!({"type":"system","subtype":"stop_hook_summary","timestamp":at});
        let duration = json!({"type":"system","subtype":"turn_duration","timestamp":at});
        let interrupt = json!({"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]" }]}});
        let reply =
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"Yes."}]}});
        let side = json!({"type":"assistant","isSidechain":true});
        assert!(ending(&format!("{reply}\n{duration}")).is_none());
        assert!(ending(&format!("{reply}\n{stop}\n{reply}")).is_none());
        assert!(ending(&format!("{reply}\n{interrupt}")).is_none());
        let interrupted = ending(&format!("{reply}\n{interrupt}\n{duration}")).unwrap();
        assert!(!interrupted.completed && interrupted.reply.is_empty());
        let done = ending(&format!("{reply}\n{stop}\n{duration}\n{side}")).unwrap();
        assert!(done.completed);
        assert_eq!(done.reply, "Yes.");
        let next = json!({"type":"user","message":{"content":"next prompt"}});
        assert!(ending(&format!("{reply}\n{stop}\n{next}")).is_none());
    }
}
