//! Stage an agent's first message outside Rex's terminal layout. The terminal
//! claims the file once, so reconnects and catalog snapshots carry only its ID.
mod editor;
mod http;
pub(crate) mod model_choice;
pub(crate) mod provider;
pub(crate) mod resume;
mod review;
mod tuicr;
pub(crate) mod worktree;
pub(crate) use http::handle;
pub(crate) mod settings;
use crate::{commands, host, rex};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    ffi::CStr,
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

fn login_shell() -> Option<(String, String)> {
    let mut buffer = vec![0u8; 16384];
    let mut account = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    // SAFETY: getpwuid_r stores the shell in buffer on success. Copy it
    // before dropping the buffer and never dereference an absent record.
    let shell = unsafe {
        if libc::getpwuid_r(
            libc::getuid(),
            account.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        ) != 0
            || result.is_null()
            || (*result).pw_shell.is_null()
        {
            return None;
        }
        CStr::from_ptr((*result).pw_shell).to_str().ok()?.to_owned()
    };
    let path = Path::new(&shell);
    let name = path.file_name()?.to_str()?.to_owned();
    if !matches!(name.as_str(), "bash" | "zsh" | "ksh" | "sh" | "dash")
        || rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_err()
    {
        return None;
    }
    Some((shell, name))
}

fn stage(root: &Path, prompt: &str) -> Result<PathBuf> {
    ensure!(
        prompt.len() <= 8192 && !prompt.contains('\0'),
        "The first message must be at most 8 KiB."
    );
    let dir = root.join("launch-prompts");
    host::create(&dir)?;
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "Invalid first message directory."
    );
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let valid = commands::valid(name)
            || name
                .split_once('.')
                .is_some_and(|(a, b)| commands::valid(a) && commands::valid(b));
        if valid
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age >= Duration::from_secs(120))
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    let path = dir.join(Uuid::new_v4().simple().to_string());
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    if let Err(err) = file.write_all(prompt.as_bytes()) {
        let _ = fs::remove_file(&path);
        return Err(err.into());
    }
    Ok(path)
}

pub async fn session_exists(id: &str) -> Result<bool> {
    let reply = rex::call("session.list", json!({})).await?;
    let sessions = reply["sessions"]
        .as_array()
        .context("Missing Rex sessions")?;
    Ok(sessions.iter().any(|s| s["session_id"] == id))
}

/// "standup · Tue Dec 22", so today's terminal stands out from an earlier one left open.
pub fn standup_title(day: jiff::civil::Date) -> String {
    format!("standup · {}", day.strftime("%a %b %-d"))
}

pub async fn standup(
    root: &Path,
    provider: &str,
    cwd: &Path,
    day: jiff::civil::Date,
    previous: Option<&str>,
    prompt: &str,
) -> Result<Value> {
    ensure!(
        host::executable(provider).is_some(),
        "{provider} is unavailable on the Rex host."
    );
    let destination = match previous {
        Some(id) if session_exists(id).await? => Destination::Window(id.into()),
        _ => Destination::Space("notes".into()),
    };
    Launch {
        review: None,
        provider: provider.into(),
        cwd: cwd.into(),
        title: standup_title(day),
        prompt: prompt.into(),
        destination,
    }
    .open(root)
    .await
}

enum Destination {
    Space(String),
    Window(String),
    Restore(String, usize),
    Split { session: String, block: String },
}

struct Launch {
    review: Option<review::Review>,
    provider: String,
    cwd: PathBuf,
    title: String,
    prompt: String,
    destination: Destination,
}

impl Launch {
    async fn open(self, root: &Path) -> Result<Value> {
        if self.review.as_ref().is_some_and(|r| r.reuse) {
            return review::open(root, self).await;
        }
        self.start(root).await
    }

    async fn start(self, root: &Path) -> Result<Value> {
        let Self {
            review,
            provider,
            cwd,
            title,
            prompt,
            destination,
        } = self;
        let mut command = Vec::new();
        let binary = crate::host::current_exe()?;
        command.extend([
            binary.to_str().context("Invalid server path")?.to_owned(),
            "launch-interactive".into(),
            provider,
            format!("--title={title}"),
            "--state".into(),
            root.canonicalize()?
                .to_str()
                .context("Invalid state path")?
                .to_owned(),
        ]);
        if let Some(review) = review {
            command.extend([
                format!("--review={}", review.key),
                format!("--review-depth={}", review.depth),
            ]);
        }
        let ticket = if prompt.trim().is_empty() {
            None
        } else {
            Some(stage(root, &prompt)?)
        };
        if let Some(ticket) = &ticket {
            command.push(format!(
                "--prompt-ticket={}",
                ticket.file_name().unwrap().to_string_lossy()
            ));
        }
        let result = destination.program(&title, &cwd, command).await;
        if result.is_err()
            && let Some(ticket) = ticket
        {
            let _ = fs::remove_file(ticket);
        }
        result
    }
}

impl Destination {
    async fn program(self, title: &str, cwd: &Path, args: Vec<String>) -> Result<Value> {
        let mut command = Vec::new();
        if let Some((shell, name)) = login_shell() {
            command.extend([shell, "-l".into(), "-c".into(), "exec \"$@\"".into(), name]);
        }
        command.extend(args);
        let layout = json!({"block":{
            "flavor":"com.superlogical.terminal.shell","label":title,
            "options":{"shell":"none","cwd":cwd,"command":command}
        }});
        self.open(title, layout).await
    }

    async fn open(self, title: &str, layout: Value) -> Result<Value> {
        let position = if let Self::Restore(_, position) = &self {
            Some(*position)
        } else {
            None
        };
        let (session, window) = match self {
            Self::Space(label) => {
                let reply = rex::call(
                    "session.create",
                    json!({"label":label,
                    "initial_windows":[{"window_label":title,"layout":layout}]}),
                )
                .await?;
                (
                    rex::target("session", reply["session_id"].as_str())?,
                    reply["initial_windows"][0].clone(),
                )
            }
            Self::Window(session) | Self::Restore(session, _) => {
                let window = rex::call(
                    "session.new_window",
                    json!({"session_id":session,
                    "window_label":title,"layout":layout}),
                )
                .await?;
                (session, window)
            }
            Self::Split { session, block } => {
                let window = rex::call(
                    "session.new_split",
                    json!({"session_id":session,"anchor_id":block,
                    "direction":"horizontal","side":"after","focus":false,"layout":layout}),
                )
                .await?;
                (session, window)
            }
        };
        if let (Some(slot), Some(id)) = (position, window["window_id"].as_str()) {
            resume::location::restore(&session, id, slot).await;
        }
        Ok(json!({"session":session,"block":rex::target("block",window["block_ids"][0].as_str())?}))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_standup_terminal_is_named_for_its_day() {
        let title = |y, m, d| super::standup_title(jiff::civil::date(y, m, d));
        assert_eq!(title(2026, 12, 2), "standup · Wed Dec 2");
        assert_eq!(title(2026, 11, 23), "standup · Mon Nov 23");
    }
}
