use super::{MAX, account, seconds, window};
use crate::host;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};
use tempfile::NamedTempFile;

const WINDOWS: [(&str, &str, i64); 2] = [("five_hour", "5h", 18000), ("seven_day", "7d", 604800)];

fn replace(path: &Path, data: &Value) -> Result<()> {
    let parent = path.parent().context("Missing destination directory")?;
    host::create(parent)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut temp, data)?;
    writeln!(temp)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

/// A status-line hook must remain silent even if the client is shutting down
/// or its input is truncated.
pub fn record(root: &Path) {
    let Ok(data) = serde_json::from_reader::<_, Value>(std::io::stdin().lock().take(MAX)) else {
        return;
    };
    let now = jiff::Timestamp::now().as_second();
    let meters: Vec<_> = WINDOWS
        .iter()
        .filter_map(|(key, label, duration)| {
            let quota = &data["rate_limits"][key];
            let reset = &quota["resets_at"];
            if seconds(reset)? <= now {
                return None;
            }
            window(label, &quota["used_percentage"], reset, Some(*duration))
        })
        .collect();
    if !meters.is_empty() {
        let _ = replace(
            &root.join("claude-usage.json"),
            &json!({"captured_at":now,"windows":meters}),
        );
    }
}

pub(super) fn read(root: &Path) -> Option<Value> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(root.join("claude-usage.json"))
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let data: Value = serde_json::from_reader(file.take(MAX)).ok()?;
    let now = jiff::Timestamp::now().as_second();
    let mut seen = [false; 2];
    let windows = data["windows"]
        .as_array()?
        .iter()
        .filter_map(|row| {
            let index = WINDOWS
                .iter()
                .position(|(_, label, _)| row["label"] == *label)?;
            if seen[index] || seconds(&row["resets_at"])? <= now {
                return None;
            }
            let (_, label, duration) = WINDOWS[index];
            let meter = window(label, &row["used"], &row["resets_at"], Some(duration))?;
            seen[index] = true;
            Some(meter)
        })
        .collect();
    account("claude", windows, seconds(&data["captured_at"]))
}

fn quote(path: &Path) -> Result<String> {
    let value = path.to_str().context("Expected UTF-8 path")?;
    Ok(format!("'{}'", value.replace('\'', "'\"'\"'")))
}

pub fn setup() -> Result<()> {
    let root = host::state()?;
    host::create(&root)?;
    let binary = crate::host::current_exe()?;
    let command = format!(
        "{} record-claude {}",
        quote(&binary)?,
        quote(&root.canonicalize()?)?
    );
    let path = host::variable("CLAUDE_CONFIG_DIR")
        .unwrap_or(host::home()?.join(".claude"))
        .join("settings.json");
    let path = match path.symlink_metadata() {
        Ok(_) => path.canonicalize()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => path,
        Err(e) => return Err(e.into()),
    };
    let mut settings: Value = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        settings.is_object(),
        "Claude settings are not a JSON object: {}",
        path.display()
    );
    let status = json!({"type":"command","command":command});
    if settings["statusLine"] == status {
        println!("Claude usage tracking is already enabled.");
        return Ok(());
    }
    ensure!(
        settings.get("statusLine").is_none(),
        "Claude already has a status line. Add this command to your status-line script: {command}"
    );
    settings["statusLine"] = status;
    replace(&path, &settings)?;
    println!(
        "Claude usage tracking is enabled. Open a Claude Code session and run a normal turn to populate it."
    );
    Ok(())
}
