//! Noninteractive local commands with bounded output and time. A long
//! verification uses the same parent-watching supervisor as model workers.
use super::*;
use std::{
    io::{Seek, SeekFrom},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    time::Instant,
};

struct Group(Child);
impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: this group was created by this caller, never looked up in
        // stored state. A timeout must stop the runner and its children.
        unsafe {
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.wait();
    }
}

fn wait(mut cmd: Command, timeout: u64, run: Option<&Run>) -> Result<Option<i32>> {
    let start = Instant::now();
    let mut group = Group(cmd.stdin(Stdio::null()).process_group(0).spawn()?);
    let mut check = start;
    loop {
        if let Some(status) = group.0.try_wait()? {
            return Ok(Some(status.code().unwrap_or(128)));
        }
        if start.elapsed() >= Duration::from_secs(timeout) {
            return Ok(None);
        }
        if let Some(run) = run
            && check.elapsed() >= Duration::from_millis(200)
        {
            run.active()?;
            if shutdown::stop_check() && run["checking"].is_string() {
                return Err(shutdown::Paused.into());
            }
            check = Instant::now();
        }
        thread::sleep(if start.elapsed() < Duration::from_millis(50) {
            Duration::from_millis(3)
        } else {
            Duration::from_millis(50)
        });
    }
}
fn tail(file: &mut fs::File) -> Result<String> {
    file.seek(SeekFrom::Start(file.metadata()?.len().saturating_sub(2048)))?;
    let mut buf = Vec::new();
    file.take(2048).read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).trim().to_owned())
}
pub(super) fn output(cmd: Command) -> Result<String> {
    Ok(String::from_utf8(output_bytes(cmd)?)?
        .trim_end_matches('\n')
        .to_owned())
}

pub(super) fn output_bytes(mut cmd: Command) -> Result<Vec<u8>> {
    let mut out = tempfile::tempfile()?;
    let mut err = tempfile::tempfile()?;
    cmd.stdout(out.try_clone()?).stderr(err.try_clone()?);
    let code = wait(cmd, 60, None)?.context("Local command timed out")?;
    ensure!(
        code == 0,
        "Local command failed ({code}): {}",
        tail(&mut err)?
    );
    ensure!(
        out.metadata()?.len() <= 8 * 1024 * 1024,
        "Command returned too much data"
    );
    out.rewind()?;
    let mut data = Vec::new();
    out.read_to_end(&mut data)?;
    Ok(data)
}

pub(super) fn tool(program: &str, args: &[&str], cwd: &Path) -> Result<String> {
    let exe =
        host::executable(program).with_context(|| format!("Install {program} on this host"))?;
    let mut cmd = Command::new(exe);
    cmd.current_dir(cwd).args(args);
    output(cmd).with_context(|| format!("{program} failed"))
}

pub(super) fn check(run: Option<&Run>, cwd: &Path, shell: &str, timeout: u64) -> Result<V> {
    if let Some(run) = run {
        run.active()?;
    }
    let mut output = tempfile::tempfile()?;
    let mut cmd = Command::new(host::current_exe()?);
    cmd.args([
        "workflow-supervisor",
        &std::process::id().to_string(),
        "/bin/sh",
        "-c",
        shell,
    ])
    .current_dir(cwd)
    .env("CI", "1")
    .env("TURBO_FORCE", "true")
    .env("FORCE_COLOR", "0")
    .env("NO_COLOR", "1")
    .env("GIT_TERMINAL_PROMPT", "0")
    .env_remove("GIT_DIR")
    .env_remove("GIT_WORK_TREE")
    .env_remove("GIT_INDEX_FILE")
    .env_remove("GIT_COMMON_DIR")
    .stdout(output.try_clone()?)
    .stderr(output.try_clone()?);
    // Nested test runners can each default to all host CPUs. Respect
    // existing host overrides and leave the approved command untouched.
    for name in ["VITEST_MAX_WORKERS", "NODE_TEST_CONCURRENCY"] {
        if std::env::var_os(name).is_none() {
            cmd.env(name, "3");
        }
    }
    let started = Instant::now();
    let code = wait(cmd, timeout, run)?;
    let mut item = json!({"command":shell,"exit":code,"timedOut":code.is_none(),"durationMs":started.elapsed().as_millis(),"tail":tail(&mut output)?});
    if code != Some(0) {
        // Runner summaries can bury the actual error. Keep the stored tail
        // bounded and record only the recognized category from the larger log.
        output.seek(SeekFrom::Start(
            output.metadata()?.len().saturating_sub(65536),
        ))?;
        let mut buf = Vec::new();
        output.take(65536).read_to_end(&mut buf)?;
        item["transient"] = json!(transient(code, &String::from_utf8_lossy(&buf)));
    }
    Ok(item)
}

fn transient(code: Option<i32>, log: &str) -> Option<&'static str> {
    if code.is_none() {
        return Some("command timeout");
    }
    let log = log.to_ascii_lowercase();
    if [
        "test timed out in ",
        "hook timed out in ",
        "err_test_failure: test timed out",
        "testtimeoutfailure",
    ]
    .iter()
    .any(|s| log.contains(s))
    {
        Some("test timeout")
    } else if [
        "enotempty:",
        "eaddrinuse:",
        "resource temporarily unavailable",
        "emfile:",
    ]
    .iter()
    .any(|s| log.contains(s))
    {
        Some("resource contention")
    } else {
        None
    }
}
