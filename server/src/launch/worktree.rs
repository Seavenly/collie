//! Start tools only after checking the current Rex process and checkout.
use super::Destination;
use crate::{database::with_connection as query, git, host, rex, terminal};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

pub(super) async fn directory(root: &Path, address: &(String, String)) -> Result<Option<PathBuf>> {
    location(root, address, true).await
}

pub(crate) async fn location(
    root: &Path,
    address: &(String, String),
    live_only: bool,
) -> Result<Option<PathBuf>> {
    let (session, block) = address;
    let process = rex::call(
        "com.superlogical.terminal.process",
        json!({"session_id":session,"block_id":block,"args":{}}),
    )
    .await?;
    let exited = !process["last_exit"].is_null();
    if live_only && exited {
        return Ok(None);
    }
    let mut directory = process_directory(&process);
    if directory.is_none() && !exited {
        let address = address.clone();
        directory = query(root, move |db| {
            let sql = "SELECT cwd FROM agent_sessions WHERE session=? AND block=?
                       AND archived_at IS NULL ORDER BY rowid DESC LIMIT 1";
            Ok(db
                .query_row(sql, params![address.0, address.1], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?
                .map(PathBuf::from))
        })
        .await?;
    }
    Ok(directory.filter(|p| p.is_absolute() && p.is_dir()))
}

const MAX: u64 = 8 * 1024 * 1024;

fn check_line(root: &Path, name: &str, line: usize, text: &str) -> Result<()> {
    use rustix::fs::{Mode, OFlags, open, openat};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut fd = open(root, flags | OFlags::DIRECTORY, Mode::empty())?;
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        let mode = if parts.peek().is_some() {
            flags | OFlags::DIRECTORY
        } else {
            flags
        };
        fd = openat(&fd, part, mode, Mode::empty()).map_err(|e| match e {
            rustix::io::Errno::NOENT => {
                anyhow::anyhow!("The working-copy file is gone. Refresh the patch and try again.")
            }
            _ => anyhow::anyhow!("Choose a regular file inside this checkout."),
        })?;
    }
    let file = std::fs::File::from(fd);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX,
        "Choose a regular text file up to 8 MiB inside this checkout."
    );
    let mut read = BufReader::new(file.take(MAX + 1));
    let mut bytes = Vec::new();
    for _ in 0..line {
        bytes.clear();
        ensure!(
            read.read_until(b'\n', &mut bytes)? > 0,
            "The working-copy line changed. Refresh the patch and try again."
        );
    }
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    ensure!(
        String::from_utf8_lossy(bytes.strip_suffix(b"\r").unwrap_or(bytes)) == text,
        "The working-copy line changed. Refresh the patch and try again."
    );
    Ok(())
}

fn editor(checkout: &Path, data: &Value) -> Result<(String, Vec<String>)> {
    let name = data["file"]
        .as_str()
        .filter(|s| {
            s.chars().count() <= 4096
                && !s.contains('\0')
                && s.split('/').all(|p| !matches!(p, "" | "." | ".."))
        })
        .context("Choose a file in this checkout.")?;
    ensure!(
        name.split('/').next() != Some(".git"),
        "Choose a working-copy file in this checkout."
    );
    let message = "Choose one current text line from the patch.";
    let line = data["line"]
        .as_u64()
        .filter(|v| (1..=MAX).contains(v))
        .context(message)?;
    let text = data["text"]
        .as_str()
        .filter(|s| s.chars().count() <= 16384 && !s.contains(['\n', '\0']))
        .context(message)?;
    check_line(checkout, name, line as usize, text)?;
    let title = format!(
        "Edit {}",
        terminal::title_line(name.rsplit('/').next().unwrap_or(name), 90)
    );
    let path = checkout.join(name);
    Ok((
        title,
        editor_command(path.to_str().context("Invalid file path.")?, line as usize)?,
    ))
}

pub(super) fn editor_command(path: &str, line: usize) -> Result<Vec<String>> {
    let program = ["nvim", "vim", "vi"]
        .into_iter()
        .find_map(host::executable)
        .context("Install Neovim, Vim, or vi on the Rex host to open this line.")?;
    Ok(vec![
        program.to_string_lossy().into_owned(),
        format!("+{line}"),
        "--".into(),
        path.into(),
    ])
}

pub(super) async fn open(root: &Path, data: &Value, edit: bool) -> Result<Value> {
    let address = (
        rex::target("session", data["session"].as_str())?,
        rex::target("block", data["block"].as_str())?,
    );
    let cwd = directory(root, &address).await?;
    let moved = "The terminal moved to a different checkout. Open Git again to read its changes.";
    let directory = cwd.context(if edit {
        moved
    } else {
        "Choose a running terminal on the Rex host."
    })?;
    let [checkout, _, _] = git::paths(&directory).await?.context(if edit {
        moved
    } else {
        "This terminal is not in a Git checkout."
    })?;
    let (session, block) = address;
    if !edit {
        let program =
            host::executable("lazygit").context("lazygit is unavailable on the Rex host.")?;
        return Destination::Split { session, block }
            .program(
                "lazygit",
                &checkout,
                vec![program.to_string_lossy().into_owned()],
            )
            .await;
    }
    let expected = data["root"]
        .as_str()
        .filter(|s| Path::new(s).is_absolute() && !s.contains('\0') && s.chars().count() <= 4096)
        .context("Choose the checkout you want to compare.")?;
    let checkout = checkout.canonicalize()?;
    ensure!(
        Path::new(expected)
            .canonicalize()
            .is_ok_and(|p| p == checkout),
        "{moved}"
    );
    let input = data.clone();
    let path = checkout.clone();
    let (title, args) = tokio::task::spawn_blocking(move || editor(&path, &input)).await??;
    Destination::Window(session)
        .program(&title, &checkout, args)
        .await
}

pub(crate) fn process_directory(process: &Value) -> Option<PathBuf> {
    ["foreground", "child"]
        .iter()
        .filter_map(|k| process[*k]["cwd"].as_str().map(PathBuf::from))
        .find(|p| p.is_absolute() && p.is_dir())
}
