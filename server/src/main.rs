use anyhow::Result;
use collie_server::terminal::Dispatch;
use std::io::Read;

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
    // original bytes for approval identity and never echo them in errors.
    // A successful tool result can follow an arbitrarily long build log.
    let mut bytes = Vec::new();
    std::io::stdin().lock().read_to_end(&mut bytes)?;
    use collie_server::terminal::hooks::Outcome;
    match collie_server::terminal::hooks::record(provider, &bytes)? {
        Outcome::Permission(allowed) => {
            let decision = if allowed {
                serde_json::json!({"behavior":"allow"})
            } else {
                serde_json::json!({"behavior":"deny","message":"Denied in Collie Chat."})
            };
            let response = serde_json::json!({"hookSpecificOutput":{
                "hookEventName":"PermissionRequest","decision":decision
            }});
            println!("{response}");
            Ok(())
        }
        Outcome::Context { event, text } => {
            let response = serde_json::json!({"hookSpecificOutput": {
                "hookEventName": event,
                "additionalContext": text.trim()
            }});
            println!("{response}");
            Ok(())
        }
        Outcome::Handled => {
            if provider == "codex" {
                println!("{{}}");
            }
            Ok(())
        }
    }
}

fn main() -> Result<()> {
    match collie_server::terminal::run(std::env::args_os())? {
        Dispatch::Done => Ok(()),
        Dispatch::Serve(port) => serve(port),
        Dispatch::Hook(provider) => hook(provider),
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
    collie_server::drain_workflows().await;
    Ok(())
}
