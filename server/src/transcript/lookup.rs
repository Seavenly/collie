//! Resolve local transcripts only when their headers agree on provider and directory.
use crate::host;
use anyhow::{Result, ensure};
use regex::Regex;
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, ErrorKind, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const HEADER: u64 = 512 * 1024;

fn visit(
    path: &Path,
    deadline: Instant,
    mut handle: impl FnMut(fs::DirEntry) -> Result<()>,
) -> Result<()> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        ensure!(Instant::now() < deadline, "Transcript scan timed out");
        handle(entry?)?;
    }
    Ok(())
}

pub(crate) fn directory(path: &Path, id: &str, codex: bool) -> Result<Option<PathBuf>> {
    transcript_directory(path, id, codex, false)
}

#[cfg(target_os = "linux")]
pub(crate) fn interactive_codex(path: &Path, id: &str) -> Result<bool> {
    Ok(transcript_directory(path, id, true, true)?.is_some())
}

fn transcript_directory(
    path: &Path,
    id: &str,
    codex: bool,
    interactive: bool,
) -> Result<Option<PathBuf>> {
    let Some(file) = open_transcript(path)? else {
        return Ok(None);
    };
    opened_directory(file, id, codex, interactive)
}

fn open_transcript(path: &Path) -> Result<Option<fs::File>> {
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    };
    Ok(Some(file))
}

pub(super) fn opened_directory(
    file: fs::File,
    id: &str,
    codex: bool,
    interactive: bool,
) -> Result<Option<PathBuf>> {
    ensure!(file.metadata()?.is_file(), "Invalid transcript");
    let mut input = BufReader::new(file.take(HEADER));
    let mut line = Vec::new();
    loop {
        line.clear();
        input.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            return Ok(None);
        }
        let Ok(item) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let record = if codex {
            if item["type"] != "session_meta" {
                continue;
            }
            if item["payload"]["id"] != id || (interactive && item["payload"]["source"] != "cli") {
                return Ok(None);
            }
            &item["payload"]
        } else {
            if item["sessionId"] != id
                || !matches!(
                    item.get("isSidechain"),
                    None | Some(Value::Null | Value::Bool(false))
                )
            {
                continue;
            }
            &item
        };
        if let Some(cwd) = record["cwd"]
            .as_str()
            .filter(|s| s.starts_with('/') && !s.contains('\0'))
        {
            return Ok(Some(cwd.into()));
        }
        if codex {
            return Ok(None);
        }
    }
}

pub(crate) fn find(id: &str) -> Result<Vec<PathBuf>> {
    scan(id, None)
}

pub(super) fn scan(id: &str, provider: Option<&str>) -> Result<Vec<PathBuf>> {
    Ok(discover(id, provider, None)?
        .map(|source| source.files)
        .unwrap_or_default())
}

pub(crate) struct Transcript {
    pub provider: &'static str,
    pub cwd: PathBuf,
    pub files: Vec<PathBuf>,
}

pub(crate) fn discover(
    id: &str,
    provider: Option<&str>,
    base: Option<&Path>,
) -> Result<Option<Transcript>> {
    discover_source(id, provider, base, false)
}

// For a new Chat, distinguish absent or zero-byte logs from a nonempty
// file that failed identity checks. Only the former can mean "no turns yet".
pub(super) fn discover_source(
    id: &str,
    provider: Option<&str>,
    base: Option<&Path>,
    require_matching_header: bool,
) -> Result<Option<Transcript>> {
    ensure!(
        uuid::Uuid::parse_str(id)?.to_string() == id,
        "Invalid conversation ID"
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut origin: Option<Transcript> = None;
    let mut check = |path: PathBuf, codex: bool| -> Result<()> {
        let Some(file) = open_transcript(&path)? else {
            return Ok(());
        };
        let nonempty = require_matching_header && file.metadata()?.len() > 0;
        if let Some(cwd) = opened_directory(file, id, codex, false)? {
            let provider = if codex { "codex" } else { "claude" };
            let source = origin.get_or_insert_with(|| Transcript {
                provider,
                cwd: cwd.clone(),
                files: Vec::new(),
            });
            ensure!(
                source.provider == provider,
                "Both providers have this conversation ID. Open it from the provider directly."
            );
            ensure!(
                source.cwd == cwd,
                "The transcript has conflicting original folders."
            );
            source.files.push(path);
        } else {
            ensure!(!nonempty, "Unverified transcript header");
        }
        Ok(())
    };
    let home = host::home()?;
    let claude = host::variable("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude"));
    let codex = host::variable("CODEX_HOME").unwrap_or_else(|| home.join(".codex"));
    let config = |p: PathBuf| {
        base.map(Path::to_owned)
            .unwrap_or_else(|| p.canonicalize().unwrap_or(p))
    };
    if provider != Some("codex") {
        visit(&config(claude).join("projects"), deadline, |entry| {
            if entry.file_type()?.is_dir() {
                check(entry.path().join(format!("{id}.jsonl")), false)?
            }
            Ok(())
        })?;
    }
    if provider == Some("claude") {
        return Ok(origin);
    }
    let pattern = Regex::new(&format!(
        r"^rollout-.+-{id}(?:_[0-9a-f]{{8}}(?:-[0-9a-f]{{4}}){{3}}-[0-9a-f]{{12}})?\.jsonl$"
    ))?;
    let mut folders = vec![config(codex).join("sessions")];
    for _ in 0..3 {
        let mut next = Vec::new();
        for folder in folders {
            visit(&folder, deadline, |entry| {
                if entry
                    .file_name()
                    .as_encoded_bytes()
                    .iter()
                    .all(u8::is_ascii_digit)
                    && entry.file_type()?.is_dir()
                {
                    next.push(entry.path())
                }
                Ok(())
            })?;
        }
        folders = next;
    }
    for folder in folders {
        visit(&folder, deadline, |entry| {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|s| pattern.is_match(s))
            {
                check(entry.path(), true)?
            }
            Ok(())
        })?;
    }
    Ok(origin)
}
