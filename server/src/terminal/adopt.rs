//! An interactive Codex writer owns an exclusive lock named after the thread.
//! Match its device and inode, never a terminal title, cwd or command line.
use crate::{database, host, rex, terminal::hooks, transcript::lookup};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::json;
use std::{collections::HashMap, fs, os::unix::fs::MetadataExt, path::Path};
use uuid::Uuid;

type Address = [String; 2];
type Writers = HashMap<u32, Vec<String>>;

fn writers() -> Result<Writers> {
    let home = host::variable("CODEX_HOME").unwrap_or(host::home()?.join(".codex"));
    let dir = home.join("thread-writer-locks");
    if !dir.try_exists()? {
        return Ok(HashMap::new());
    }
    let mut owners = HashMap::new();
    let locks = fs::read_to_string("/proc/locks")?;
    for line in locks.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if let [_, "FLOCK", "ADVISORY", "WRITE", pid, key, "0", "EOF"] = fields.as_slice()
            && let Ok(pid) = pid.parse::<u32>()
        {
            owners.insert(*key, pid);
        }
    }
    let mut result = Writers::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".lock")) else {
            continue;
        };
        if !Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || meta.nlink() != 1 || meta.uid() != rustix::process::getuid().as_raw()
        {
            continue;
        }
        let key = format!(
            "{:02x}:{:02x}:{}",
            libc::major(meta.dev()),
            libc::minor(meta.dev()),
            meta.ino()
        );
        if let Some(&pid) = owners.get(key.as_str()) {
            result.entry(pid).or_default().push(id.to_owned());
        }
    }
    Ok(result)
}

fn available(db: &Connection, thread: &str, block: &str) -> Result<bool> {
    // A hook, resume ticket, move or cleanup may have won the race. Never
    // relocate an existing owner or resurrect an archived conversation.
    Ok(!db
        .prepare_cached(
            "SELECT 1 FROM agent_sessions WHERE (provider='codex' AND agent_id=?1)
        OR (block=?2 AND archived_at IS NULL)
        UNION ALL SELECT 1 FROM conversation_opens WHERE conversation=?1
        UNION ALL SELECT 1 FROM task_cleanups WHERE block=?2 AND completed IS NULL
        UNION ALL SELECT 1 FROM review_launches WHERE block=?2",
        )?
        .exists(params![thread, block])?)
}

async fn foreground([session, block]: &Address) -> Result<Option<u32>> {
    let target = json!({"session_id":session,"block_id":block,"args":{}});
    let process = rex::call("com.superlogical.terminal.process", target.clone()).await?;
    let fg = &process["foreground"];
    if fg["name"] != "codex" || !process["last_exit"].is_null() {
        return Ok(None);
    }
    let pid = u32::try_from(fg["pid"].as_u64().context("Missing foreground PID")?)?;
    let status = rex::call("com.superlogical.terminal.program_status", target).await?;
    let confirmed = status["records"].as_array().is_some_and(|records| {
        records.iter().any(|r| {
            r["owner"]["pid"] == pid
                && r["effective_app"] == "codex"
                && matches!(r["state"].as_str(), Some("idle" | "done"))
        })
    });
    Ok(confirmed.then_some(pid))
}

async fn candidate(
    root: &Path,
    address: Address,
    label: &str,
    active: &Writers,
    dry_run: bool,
) -> Result<Option<String>> {
    let Some(pid) = foreground(&address).await? else {
        return Ok(None);
    };
    let Some([id]) = active.get(&pid).map(Vec::as_slice) else {
        return Ok(None);
    };
    let thread = id.clone();
    let block = address[1].clone();
    let Some(cwd) = database::with_connection(root, move |db| {
        if !available(db, &thread, &block)? {
            return Ok(None);
        }
        let Some(source) = lookup::discover(&thread, Some("codex"), None)? else {
            return Ok(None);
        };
        if source.files.len() != 1
            || !source.cwd.is_dir()
            || !lookup::interactive_codex(&source.files[0], &thread)?
        {
            return Ok(None);
        }
        Ok(Some(source.cwd))
    })
    .await?
    else {
        return Ok(None);
    };
    // Keep the same label priority as the Sessions drawer.
    let fallback;
    let name = if matches!(label.trim(), "" | "shell") {
        fallback = rex::call(
            "com.superlogical.terminal.title",
            json!({"session_id":address[0],"block_id":address[1],"args":{}}),
        )
        .await?;
        fallback["title"].as_str().unwrap_or_default()
    } else {
        label
    };
    let mut title = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect::<String>();
    if title.is_empty() {
        title = "Codex".into();
    }
    if dry_run {
        return Ok(Some(title));
    }
    let import = hooks::Import::prepare(&cwd, &title, false).await?;
    if foreground(&address).await? != Some(pid) {
        return Ok(None);
    }
    let root = root.to_owned();
    let thread = id.clone();
    tokio::task::spawn_blocking(move || {
        let mut db = database::open(&root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        database::check(&tx)?;
        if !available(&tx, &thread, &address[1])?
            || writers()?.get(&pid).map(Vec::as_slice) != Some(std::slice::from_ref(&thread))
        {
            return Ok(None);
        }
        import.register(&tx, &root, "codex", &thread, &address)?;
        tx.commit()?;
        Ok(Some(title))
    })
    .await?
}

pub(crate) async fn scan(root: &Path, dry_run: bool) -> Result<Vec<String>> {
    let active = database::with_connection(root, |db| {
        let mut active = writers()?;
        let mut held =
            db.prepare("SELECT 1 FROM agent_sessions WHERE provider='codex' AND agent_id=?")?;
        active.retain(|_, ids| ids.len() == 1);
        for ids in active.values_mut() {
            if held.exists([&ids[0]])? {
                ids.clear()
            }
        }
        active.retain(|_, ids| !ids.is_empty());
        Ok(active)
    })
    .await?;
    let mut adopted = Vec::new();
    if active.is_empty() {
        return Ok(adopted);
    }
    let catalog = rex::call("session.list", json!({})).await?;
    for row in catalog["sessions"]
        .as_array()
        .context("Missing Rex sessions")?
    {
        let session = rex::target("session", row["session_id"].as_str())?;
        let listing = rex::call("session.list_blocks", json!({"session_id":session})).await?;
        for pane in listing["blocks"].as_array().context("Missing Rex blocks")? {
            if pane["creator_name"] != "com.superlogical.terminal" {
                continue;
            }
            let block = rex::target("block", pane["block_id"].as_str())?;
            let label = pane["label"].as_str().unwrap_or_default();
            if let Some(title) =
                candidate(root, [session.clone(), block], label, &active, dry_run).await?
            {
                adopted.push(title);
            }
        }
    }
    Ok(adopted)
}
