//! Discover evidence by exact ownership. Never infer a session from its cwd,
//! a similarly named task, or the most recent run on the machine.
use crate::{
    database, host,
    projection::rows,
    rex,
    terminal::{active_agent, inspect},
};
use anyhow::{Context, Result, ensure};
use collie_protocol::reference::Entity;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

pub(super) async fn read(
    root: &Path,
    reference: Option<String>,
    days: Option<u8>,
    profile: Option<String>,
) -> Result<Value> {
    let mut db = database::open(root, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    database::check(&db)?;
    let host = host::reference_id(root)?;
    let source = match reference {
        Some(url) => url,
        None => {
            let [session, block] = rex::terminal().await?;
            let id = active_agent(&db, &session, &block)?
                .context("Start in a tracked Collie session or supply a Collie reference")?;
            Entity::Agent(&id)
                .url(&host)
                .context("Invalid agent reference")?
        }
    };
    let mut value = inspect::read(root, &mut db, &source).await?;
    if value["type"] == "agent" {
        let id = value["data"]["id"]
            .as_str()
            .context("Missing session")?
            .to_owned();
        // Include resolved questions. Private draft answers are deliberately
        // absent. Individual submitted threads are read via inspect.
        let mut decisions = rows(
            &db,
            "SELECT q.id,q.created,q.resolved,
            json_extract(d.value,'$.decision.state') AS state
            FROM questions q JOIN question_details d ON d.question=q.id
            WHERE q.agent=? AND json_extract(d.value,'$.decision') IS NOT NULL
            ORDER BY q.created DESC,q.id LIMIT 100",
            [&id],
        )?;
        for item in &mut decisions {
            item["reference"] = json!(Entity::Decision(item["id"].as_str().unwrap()).url(&host));
        }
        value["decisions"] = decisions.into();
        value["dismissals"] = rows(
            &db,
            "SELECT at,kind,source,substr(body,1,240) AS prompt
            FROM question_dismissals WHERE agent=? ORDER BY at DESC LIMIT 50",
            [&id],
        )?
        .into();
        match trails(root, &host, &id) {
            Ok(items) => value["trails"] = items.into(),
            Err(e) => value["trails_error"] = json!(e.to_string()),
        }
    }
    if let Some(days) = days {
        value["journal"] = journal(days, profile.as_deref())?;
    }
    Ok(value)
}

fn trails(root: &Path, host: &str, id: &str) -> Result<Vec<Value>> {
    let path = root.join("workflows.sqlite3");
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut items = rows(
        &c,
        "SELECT id,program,state,created FROM flock_history
        WHERE owner=? AND state!='invalid' ORDER BY seq DESC LIMIT 100",
        [id],
    )?;
    for item in &mut items {
        item["reference"] = json!(Entity::Trail(item["id"].as_str().unwrap(), None).url(host));
    }
    Ok(items)
}

// Keep the existing aggregate calculations and private profile notes usable
// outside a checkout. Only the optional journal mode requires Python.
fn journal(days: u8, profile: Option<&str>) -> Result<Value> {
    let dir = tempfile::tempdir()?;
    for (file, body) in [
        (
            "hq_legacy.py",
            include_str!("../../../../scripts/hq_legacy.py"),
        ),
        (
            "collie_state.py",
            include_str!("../../../../scripts/collie_state.py"),
        ),
        (
            "journal-summary.py",
            include_str!("../../../../scripts/journal-summary.py"),
        ),
        (
            "retro-notes.py",
            include_str!("../../../../scripts/retro-notes.py"),
        ),
    ] {
        fs::write(dir.path().join(file), body)?;
    }
    let run = |file: &str, args: &[&str]| -> Result<String> {
        let mut cmd = Command::new("python3");
        cmd.args(["-E", "-s", "-B"])
            .arg(dir.path().join(file))
            .args(args);
        if let Some(name) = profile {
            cmd.args(["--profile", name]);
        }
        let out = cmd
            .output()
            .context("Journal mode requires python3 on the task host")?;
        ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8(out.stdout)?)
    };
    let summary: Value = serde_json::from_str(&run(
        "journal-summary.py",
        &["--json", "--days", &days.to_string()],
    )?)?;
    Ok(
        json!({"summary":summary,"previous_notes":run("retro-notes.py",&["recent"])?,"profile":profile}),
    )
}
