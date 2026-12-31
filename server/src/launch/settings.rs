//! Provider hook configuration and the launch identity shared with older
//! clients. Keep the Codex argument order stable across upgrades.
use super::login_shell;
use crate::host;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b))
    {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

fn hook(provider: &str) -> Result<String> {
    let exe = host::current_exe()?;
    let current = host::home()?.join(".local/lib/collie/server");
    let installed = current
        .join("releases")
        .canonicalize()
        .is_ok_and(|releases| exe.parent().and_then(Path::parent) == Some(releases.as_path()));
    let command = if installed {
        current.join("current/collie")
    } else {
        exe
    };
    Ok(format!(
        "{} {provider}-hook",
        quote(command.to_str().context("Invalid binary path")?)
    ))
}

fn permissions(cmd: &str, provider: &str, root: &Path) -> Result<String> {
    // Match the absolute state directory passed to Rex launch tickets.
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let state = quote(root.to_str().context("Invalid state path")?);
    Ok(format!(
        concat!(
            r#"state="${{COLLIE_SERVER_STATE:-}}"; [ -n "$state" ] || state={state}; "#,
            r#"block="${{REX_BLOCK:-}}"; [ -n "$block" ] || exit 0; "#,
            r#"if [ -n "${{REX_SESSION:-}}" ]; then "#,
            r#"if [ -f "$state/{provider}-permissions/${{REX_SESSION}}_$block" ]; then exec {cmd}; fi; "#,
            r#"else if [ -n "${{ZSH_VERSION:-}}" ]; then setopt NULL_GLOB; fi; "#,
            r#"for marker in "$state/{provider}-permissions/"session:*_"$block"; do "#,
            r#"if [ -f "$marker" ]; then exec {cmd}; fi; done; fi"#
        ),
        state = state,
        provider = provider,
        cmd = cmd
    ))
}

fn filter(cmd: &str, pattern: &str) -> String {
    format!(
        r#"[ -n "${{REX_BLOCK:-}}" ] || exit 0; payload="$(cat)"; case "$payload" in {pattern}) printf "%s" "$payload" | {cmd};; esac"#
    )
}

fn group(cmd: &str, matcher: &str, timeout: u32) -> Value {
    let mut value = json!({"hooks":[{"type":"command","command":cmd}]});
    if !matcher.is_empty() {
        value["matcher"] = matcher.into()
    }
    if timeout != 0 {
        value["hooks"][0]["timeout"] = timeout.into()
    }
    value
}

fn settings(provider: &str, cmd: &str, root: &Path) -> Result<Value> {
    let start = group(cmd, "startup|resume|clear|compact|fork", 0);
    let guarded = permissions(cmd, provider, root)?;
    let pulls = filter(cmd, r#"*"pr create"*|*"pr new"*"#);
    let pages = filter(cmd, "*.htm*|*.HTM*");
    let all = group(cmd, "", 0);
    let ask = group(cmd, "AskUserQuestion", 0);
    Ok(if provider == "claude" {
        json!({"hooks":{
            "SessionStart":[start],"PreToolUse":[ask],
            "PermissionRequest":[group(cmd,"",30)],
            "PostToolUse":[ask,group(&guarded,"",2),group(&pulls,"Bash",5),group(&pages,"Write|Edit|MultiEdit",5)],
            "PostToolUseFailure":[ask,group(&guarded,"",2),group(&pulls,"Bash",5)],
            "UserPromptSubmit":[group(cmd,"",5)],"Stop":[group(cmd,"",10)],"SessionEnd":[group(cmd,"",10)]
        }})
    } else {
        json!({"hooks":{
            "SessionStart":[start],"UserPromptSubmit":[all],
            "PreToolUse":[group(cmd,"^request_user_input(_async)?$",0)],
            "PostToolUse":[group(cmd,"^request_user_input$",0),group(&guarded,"^(Bash|apply_patch|mcp__.*)$",0),
                group(&pulls,"^Bash$",0),group(&pages,"^apply_patch$",0)],
            "PermissionRequest":[all],"Stop":[all],"SubagentStart":[all],"SubagentStop":[all],"Interrupt":[all]
        }})
    })
}

fn flags(settings: &Value) -> Vec<String> {
    let mut result = Vec::new();
    for event in [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "PermissionRequest",
        "Stop",
        "SubagentStart",
        "SubagentStop",
        "Interrupt",
    ] {
        let groups = settings["hooks"][event]
            .as_array()
            .unwrap()
            .iter()
            .map(|group| {
                let matcher = group
                    .get("matcher")
                    .map(|v| format!("matcher = {v}, "))
                    .unwrap_or_default();
                let command = &group["hooks"][0]["command"];
                format!(r#"{{{matcher}hooks = [{{type = "command", command = {command}}}]}}"#)
            })
            .collect::<Vec<_>>();
        result.extend([
            "-c".into(),
            format!("hooks.{event}=[{}]", groups.join(", ")),
        ]);
    }
    result
}

pub(crate) fn print(provider: &str) -> Result<()> {
    let cmd = hook(provider)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&settings(provider, &cmd, &host::state()?)?)?
    );
    Ok(())
}

pub(crate) fn arguments(provider: &str, root: &Path) -> Result<(Vec<String>, String)> {
    let cmd = hook(provider)?;
    let settings = settings(provider, &cmd, root)?;
    let (args, config) = if provider == "claude" {
        (vec!["--settings".into(), settings.to_string()], settings)
    } else {
        let args = flags(&settings);
        let config = json!(args);
        (args, config)
    };
    let login = login_shell()
        .map(|(shell, name)| vec![shell, "-l".into(), "-c".into(), "exec \"$@\"".into(), name])
        .unwrap_or_default();
    let encoded = host::legacy_json(&json!([config, login]))?;
    let stamp = format!("{:x}", Sha256::digest(encoded.as_bytes()));
    Ok((args, stamp[..16].into()))
}
