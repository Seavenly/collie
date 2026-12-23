use anyhow::{Context, Result, ensure};
use collie_server::terminal::Dispatch;
use std::{
    io::{Read, Write},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command as Process, Stdio},
};

// An installed executable always uses the compatibility script from its
// own release. A concurrent upgrade cannot mix the old service and new modules.
fn compatibility_script() -> Result<Process> {
    let script = collie_server::current_exe()?.with_file_name("collie-hq-worker");
    let installed = script
        .parent()
        .and_then(|p| p.parent())
        .is_some_and(|p| p.ends_with("releases"));
    if installed {
        ensure!(
            script.is_file() && !script.is_symlink(),
            "Missing compatibility script in this Collie Server release"
        );
        return Ok(Process::new(script));
    }
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../scripts/hq-host.py");
    ensure!(
        script.is_file(),
        "Missing compatibility script. Install the complete Collie Server release."
    );
    let mut command = Process::new("python3");
    command
        .arg(script)
        .env("COLLIE_PRIVATE_NATIVE_EXE", collie_server::current_exe()?);
    Ok(command)
}

// Compatibility events are forwarded exactly once through a private pipe.
// Provider arguments may contain secrets. Never put the payload in argv,
// a temporary file, or an error message.
fn hook(provider: &str) -> Result<()> {
    let detached = std::env::var_os("REX_BLOCK").is_none_or(|v| v.is_empty());
    if detached {
        if provider == "codex" {
            // Acknowledge even large events outside Rex without opening
            // workspace state. Drain stdin so the writer can finish.
            std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink())?;
            println!("{{}}");
        }
        return Ok(());
    }
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    // Local providers send one JSON document per invocation. Keep its
    // original bytes for approval identity and compatibility dispatch.
    // A successful tool result can follow an arbitrarily long build log.
    let mut bytes = Vec::new();
    std::io::stdin().lock().read_to_end(&mut bytes)?;
    use collie_server::terminal::hooks::Outcome;
    match collie_server::terminal::hooks::record(provider, &bytes)? {
        Outcome::Handoff => {
            let response = serde_json::json!({"hookSpecificOutput": {
                "hookEventName": "SessionStart",
                "additionalContext": if collie_server::terminal::hooks::briefs::explicit_only() {
                    concat!(include_str!("terminal/hooks/handoff.txt"),include_str!("terminal/hooks/inbox.txt")).trim()
                } else {include_str!("terminal/hooks/handoff.txt").trim()}
            }});
            println!("{response}");
            return Ok(());
        }
        Outcome::Pending(items) => {
            let response = serde_json::json!({"hookSpecificOutput":{
                "hookEventName":"UserPromptSubmit",
                "additionalContext":format!("Collie decisions here: {items}. Read each with collie-hq decision ID. For state answered, read and acknowledge with collie-hq decision ID --revision N --ack. For follow_up, use --revision N --reply TEXT. If the user clearly answered in this chat, record --revision N --answer TEXT. A clarification is not an answer. Never resolve unrelated questions.")
            }});
            println!("{response}");
            return Ok(());
        }
        Outcome::Handled => {
            if provider == "codex" {
                println!("{{}}");
            }
            return Ok(());
        }
        Outcome::Legacy => {}
    }
    let mut child = compatibility_script()?
        .arg(format!("{provider}-hook"))
        .env("COLLIE_PRIVATE_HOOK_WORKER", "1")
        .stdin(Stdio::piped())
        .spawn()?;
    let copied = child.stdin.take().unwrap().write_all(&bytes);
    let status = child.wait()?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1))
    }
    copied?;
    Ok(())
}

fn main() -> Result<()> {
    match collie_server::terminal::run(std::env::args_os())? {
        Dispatch::Done => Ok(()),
        Dispatch::Serve(port) => serve(port),
        Dispatch::Hook(provider) => hook(provider),
        Dispatch::Compatibility => {
            // Preserve stdin, exit codes and signals across the handoff.
            let mut command = compatibility_script()?;
            command.env("COLLIE_PRIVATE_COMMAND_PID", std::process::id().to_string());
            command.args(std::env::args_os().skip(1));
            Err(command.exec()).context("Could not start the Collie host command")
        }
    }
}

#[tokio::main]
async fn serve(port: u16) -> Result<()> {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let root = collie_server::prepare()?;
    let app = collie_server::router(root)?;
    println!("Collie Server listening on {}", listener.local_addr()?);
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        result = axum::serve(listener, app) => result?,
        _ = terminate.recv() => (),
        _ = tokio::signal::ctrl_c() => (),
    }
    Ok(())
}
