//! One bounded subprocess invocation. Stop the whole process group if a
//! provider shim leaves a descendant holding its output pipe.
use crate::host;
use anyhow::{Context, Result, ensure};
use rustix::process::{Pid, Signal, kill_process_group};
use std::{env, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

pub(crate) struct Group(Option<Pid>);
impl Group {
    pub fn new(child: &tokio::process::Child) -> Self {
        Self(child.id().and_then(|pid| Pid::from_raw(pid as i32)))
    }
    pub fn finished(&mut self) {
        self.0 = None;
    }
}
impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }
}

pub async fn read(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    limit: u64,
    seconds: u64,
    partial: bool,
) -> Result<Vec<u8>> {
    let path = env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    let home = host::home()?;
    let path = env::join_paths(env::split_paths(&path).chain([
        home.join(".local/bin"),
        home.join(".local/share/mise/shims"),
    ]))?;
    let mut command = Command::new(host::executable(program).context("Provider unavailable")?);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command
        .args(args)
        .env("PATH", path)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1");
    output(command, limit, seconds, partial).await
}

pub(crate) async fn output(
    command: Command,
    limit: u64,
    seconds: u64,
    partial: bool,
) -> Result<Vec<u8>> {
    bounded(command, limit, seconds, |code| partial || code == Some(0)).await
}

pub(crate) async fn bounded(
    command: Command,
    limit: u64,
    seconds: u64,
    accepted: impl FnOnce(Option<i32>) -> bool,
) -> Result<Vec<u8>> {
    exchange(command, None, limit, seconds, accepted).await
}

pub(crate) async fn exchange(
    mut command: Command,
    input: Option<&[u8]>,
    limit: u64,
    seconds: u64,
    accepted: impl FnOnce(Option<i32>) -> bool,
) -> Result<Vec<u8>> {
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()?;
    let mut group = Group::new(&child);
    tokio::time::timeout(Duration::from_secs(seconds), async {
        let mut bytes = Vec::new();
        let write = async {
            if let Some(input) = input {
                child.stdin.take().unwrap().write_all(input).await?;
            }
            Ok::<_, std::io::Error>(())
        };
        let mut stdout = child
            .stdout
            .take()
            .context("Missing output")?
            .take(limit + 1);
        tokio::try_join!(write, stdout.read_to_end(&mut bytes))?;
        ensure!(
            bytes.len() as u64 <= limit,
            "Response exceeds {} MiB.",
            limit / (1024 * 1024)
        );
        let status = child.wait().await?;
        group.finished();
        if !accepted(status.code()) {
            let name = Path::new(command.as_std().get_program())
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|name| {
                    name.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                })
                .unwrap_or("Provider");
            anyhow::bail!("{name} returned an error.");
        }
        Ok(bytes)
    })
    .await?
}

/// Keep the cleanup flock alive in just this child. Clearing CLOEXEC in
/// the multithreaded parent would leak the lock to unrelated commands.
pub(crate) fn inherit(cmd: &mut Command, lease: &std::fs::File) -> Result<()> {
    let file = lease.try_clone()?;
    // SAFETY: only fcntl runs between fork and exec. The closure owns the
    // duplicate until spawn, so its descriptor cannot be reused meanwhile.
    unsafe {
        cmd.pre_exec(move || {
            rustix::io::fcntl_setfd(&file, rustix::io::FdFlags::empty()).map_err(Into::into)
        });
    }
    Ok(())
}
