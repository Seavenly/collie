//! Bounded, local Claude transcript excerpts for dismissed question examples.
pub(crate) mod chat;
pub(crate) mod completions;
pub(crate) mod lookup;
pub(crate) mod models;
pub(crate) mod recovery;
use serde_json::Value;
use std::{
    collections::VecDeque,
    env, fs,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

pub(crate) fn locate(id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.contains('/') {
        return None;
    }
    let projects = PathBuf::from(env::var_os("HOME")?).join(".claude/projects");
    latest(&projects, id)
}

pub(crate) fn latest(projects: &std::path::Path, id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.contains('/') {
        return None;
    }
    fs::read_dir(projects)
        .ok()?
        .flatten()
        .filter_map(|dir| {
            if !dir.file_type().ok()?.is_dir() {
                return None;
            }
            let path = dir.path().join(format!("{id}.jsonl"));
            let info = path.symlink_metadata().ok()?;
            info.is_file().then_some((info.modified().ok()?, path))
        })
        .max()
        .map(|(_, p)| p)
}

pub fn excerpt(path: Option<PathBuf>, id: &str) -> Option<String> {
    if id.is_empty() {
        return None;
    }
    let path = path.filter(|p| p.is_file()).or_else(|| locate(id))?;
    recent(&tail(&path, 4 * 1024 * 1024)?)
}

pub(crate) fn tail(path: &std::path::Path, limit: u64) -> Option<String> {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let offset = file.seek(SeekFrom::End(0)).ok()?.saturating_sub(limit);
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub(crate) fn prompt(record: &Value) -> Option<String> {
    typed(record).map(|(text, _)| text)
}

/// The engineer's text, and the slash command it ran as typed ("/name"), or "".
pub(crate) fn typed(record: &Value) -> Option<(String, String)> {
    if ["isMeta", "isCompactSummary", "isVisibleInTranscriptOnly"]
        .iter()
        .any(|k| record[*k] == true)
    {
        return None;
    }
    typed_content(&record["message"]["content"])
}

/// What the person typed in a prompt's content, as text and any slash
/// command's name. Messages sent mid-turn read the same way.
pub(crate) fn typed_content(content: &Value) -> Option<(String, String)> {
    let text = if let Some(text) = content.as_str() {
        text.to_owned()
    } else {
        let blocks = content.as_array()?;
        if blocks.iter().any(|b| b["type"] == "tool_result") {
            return None;
        }
        let text = blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .map(|b| b["text"].as_str().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n");
        if blocks.iter().any(|b| b["type"] == "image") {
            let text = if text.is_empty() { "[an image]".into() } else { text };
            return Some((text, String::new()));
        }
        text
    };
    if [
        "<task-notification",
        "<system-reminder",
        "<local-command-stdout",
        "<local-command-stderr",
        "<local-command-caveat",
        "<bash-stdout",
        "<bash-stderr",
        "<user-memory-input",
    ]
    .iter()
    .any(|p| text.trim_start().starts_with(p))
    {
        return None;
    }
    let (text, command) = slash_command(&text).unwrap_or((text, String::new()));
    Some((unwrap_pastes(&text), command))
}

/// Claude Code records a slash command as `<command-name>`, `<command-message>`
/// and `<command-args>` tags. Show the command as it was typed, with its name.
pub(crate) fn slash_command(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    if !text.starts_with("<command-") {
        return None;
    }
    let tag = |name: &str| {
        let (open, close) = (format!("<{name}>"), format!("</{name}>"));
        let start = text.find(&open)? + open.len();
        let end = start + text[start..].find(&close)?;
        Some(text[start..end].trim())
    };
    let name = tag("command-name").filter(|n| !n.is_empty())?;
    let name = match name.strip_prefix('/') {
        Some(_) => name.to_owned(),
        None => format!("/{name}"),
    };
    Some(match tag("command-args").unwrap_or_default() {
        "" => (name.clone(), name),
        args => (format!("{name} {args}"), name),
    })
}

/// Claude Code wraps pasted text as `<pasted_content id="…">` … `</pasted_content id="…">`.
/// Show the text as it was pasted, and leave a tag without its match as typed.
fn unwrap_pastes(text: &str) -> String {
    const OPEN: &str = "<pasted_content id=\"";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        let after = &rest[start + OPEN.len()..];
        let paste = after.split_once("\">").and_then(|(id, body)| {
            let id_ok = !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            id_ok.then(|| body.split_once(&format!("</pasted_content id=\"{id}\">")))?
        });
        match paste {
            Some((inner, tail)) => {
                out.push_str(&rest[..start]);
                let inner = inner.strip_prefix('\n').unwrap_or(inner);
                out.push_str(inner.strip_suffix('\n').unwrap_or(inner));
                rest = tail;
            }
            None => {
                out.push_str(&rest[..start + OPEN.len()]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn tool(block: &Value) -> String {
    let name = block["name"].as_str().unwrap_or_default();
    let detail = [
        "description",
        "command",
        "file_path",
        "notebook_path",
        "url",
        "pattern",
        "query",
        "prompt",
    ]
    .iter()
    .filter_map(|k| block["input"][*k].as_str())
    .find(|s| !s.trim().is_empty());
    let line = match detail {
        Some(detail) => format!(
            "{name}: {}",
            detail.split_whitespace().collect::<Vec<_>>().join(" ")
        ),
        None => name.into(),
    };
    line.chars().take(200).collect()
}

fn recent(text: &str) -> Option<String> {
    let mut entries = VecDeque::new();
    let mut note = |who: &str, value: &str| {
        let value = value.trim();
        if value.is_empty() {
            return;
        }
        let mut chars = value.chars();
        let mut line = format!("[{who}] {}", chars.by_ref().take(6000).collect::<String>());
        if chars.next().is_some() {
            line.push('…');
        }
        if entries.len() == 120 {
            entries.pop_front();
        }
        entries.push_back(line);
    };
    for line in text.lines().filter(|line| line.starts_with('{')) {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if record["isSidechain"] == true {
            continue;
        }
        match record["type"].as_str() {
            Some("user") => {
                if let Some(text) = prompt(&record) {
                    note("Engineer", &text)
                }
            }
            Some("assistant") => {
                for block in record["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    match block["type"].as_str() {
                        Some("text") => note("Agent", block["text"].as_str().unwrap_or_default()),
                        Some("tool_use") => note("Agent ran", &tool(block)),
                        _ => (),
                    }
                }
            }
            _ => (),
        }
    }
    let mut selected = Vec::new();
    let mut used = 0;
    for line in entries.iter().rev() {
        let len = line.chars().count();
        if used + len > 40000 {
            break;
        }
        selected.push(line.as_str());
        used += len + 2;
    }
    selected.reverse();
    (!selected.is_empty()).then(|| selected.join("\n\n"))
}
