//! Record the local example in the same transaction as the dismissal.
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{env, fs, io::Read, os::unix::fs::OpenOptionsExt, path::PathBuf};

pub(super) fn resolve(db: &Connection, id: &str, now: i64) -> Result<bool> {
    if db
        .prepare(
            "SELECT id FROM questions WHERE id=?1 AND id NOT IN
        (SELECT id FROM active_questions WHERE id=?1)",
        )?
        .exists([id])?
    {
        return Ok(false);
    }
    if db.execute(
        "UPDATE questions SET resolved=? WHERE id=? AND resolved IS NULL",
        params![now, id],
    )? == 0
    {
        return Ok(true);
    }
    let (kind, key, agent, provider, conversation, transcript) = db.query_row(
        "SELECT q.kind,q.event_key,q.agent,a.provider,a.agent_id,j.transcript
         FROM questions q LEFT JOIN agent_sessions a ON a.id=q.agent
         LEFT JOIN turn_brief_jobs j ON j.agent=q.agent WHERE q.id=?",
        [id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?.map(PathBuf::from),
            ))
        },
    )?;
    let source = if key.starts_with("reply:") {
        if key.contains(":brief:") {
            "brief"
        } else {
            "reply"
        }
    } else if kind == "approval" {
        "approval"
    } else if key.starts_with("manual:") || !key.contains(':') {
        "ask"
    } else {
        "tool"
    };
    let turn = if matches!(source, "brief" | "reply") && provider.as_deref() == Some("claude") {
        conversation
            .as_deref()
            .and_then(|id| crate::transcript::excerpt(transcript, id))
    } else {
        None
    };
    let brief = if source == "brief" {
        db.query_row(
            "SELECT standing,decisions,asks,written FROM turn_briefs WHERE agent=?",
            [agent],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?
        .map(|(standing, decisions, asks, written)| -> Result<String> {
            Ok(
                json!({"settings":writer(),"standing":standing,"written":written,
                     "decisions":serde_json::from_str::<Value>(&decisions)?,
                     "asks":serde_json::from_str::<Value>(&asks)?})
                .to_string(),
            )
        })
        .transpose()?
    } else {
        None
    };
    db.execute(
        "INSERT OR REPLACE INTO question_dismissals
        (question,at,agent,title,provider,conversation,kind,source,body,details,asked,turn,brief)
        SELECT q.id,?,q.agent,a.title,a.provider,a.agent_id,q.kind,?,q.body,d.value,q.created,?,?
        FROM questions q LEFT JOIN question_details d ON d.question=q.id
        LEFT JOIN agent_sessions a ON a.id=q.agent WHERE q.id=?",
        params![now, source, turn, brief, id],
    )?;
    db.execute(
        "DELETE FROM question_dismissals WHERE question IN
        (SELECT question FROM question_dismissals ORDER BY at DESC LIMIT -1 OFFSET 300)",
        [],
    )?;
    Ok(true)
}

fn writer() -> Option<Value> {
    let root = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))?;
    let dir = if root.join("collie").exists() {
        "collie"
    } else {
        "rune-rex"
    };
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(root.join(dir).join("turn-briefs.json"))
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let options: Value = serde_json::from_reader(file.take(65536)).ok()?;
    if options["enabled"] != true || crate::terminal::hooks::briefs::inbox_enabled(&options) {
        return None;
    }
    let setting = |name: &str, default: &str| {
        options
            .get(name)
            .map_or(Some(default), Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let provider = options
        .get("provider")
        .map_or(Some("claude"), Value::as_str)?;
    let default = match provider {
        "claude" => "claude-haiku-5-5",
        "codex" => "",
        _ => return None,
    };
    if let Some(sources) = options.get("sources")
        && !sources
            .as_array()?
            .iter()
            .all(|v| matches!(v.as_str(), Some("claude" | "codex")))
    {
        return None;
    }
    Some(
        json!({"provider":provider,"model":setting("model",default)?,"effort":setting("effort","low")?}),
    )
}
