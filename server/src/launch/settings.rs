//! Provider hook configuration and the launch identity shared with older
//! clients. Keep the Codex argument order stable across upgrades.
use super::login_shell;
use crate::host;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::Path,
};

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

fn hook(provider: &str) -> Result<(String, Option<String>)> {
    let exe = host::current_exe()?;
    let home = host::home()?.join(".local");
    let current = home.join("lib/collie-server");
    let action = format!("{provider}-hook");
    if !exe.parent().and_then(Path::parent).is_some_and(|folder| {
        current
            .join("releases")
            .canonicalize()
            .is_ok_and(|p| folder == p)
    }) {
        return Ok((
            format!(
                "{} {action}",
                quote(exe.to_str().context("Invalid binary path")?)
            ),
            None,
        ));
    }
    // Legacy rollback can restore an entry point that was invoked through
    // an explicit interpreter. Use the interpreter pinned by this release.
    let mut line = String::new();
    let legacy = File::open(exe.with_file_name("collie-hq-worker"))?;
    BufReader::new(legacy.take(4096)).read_line(&mut line)?;
    let interpreter = line
        .trim_end()
        .strip_prefix("#!")
        .filter(|p| Path::new(p).is_absolute())
        .context("Invalid compatibility interpreter")?;
    let native = current.join("current/collie-server");
    let fallback = home.join("bin/collie-hq");
    let argv = [
        "/bin/sh",
        "-c",
        r#"if [ -x "$1" ]; then exec "$1" "$4"; fi; exec "$2" "$3" "$4""#,
        "collie-hook",
        native.to_str().context("Invalid installation path")?,
        interpreter,
        fallback.to_str().context("Invalid installation path")?,
        &action,
    ];
    Ok((argv.map(quote).join(" "), Some(interpreter.to_owned())))
}

fn permissions(cmd: &str, provider: &str, root: &Path) -> Result<String> {
    // Match the absolute state directory passed to Rex launch tickets.
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let state = quote(root.to_str().context("Invalid state path")?);
    Ok(format!(
        concat!(
            r#"state="${{COLLIE_HQ_STATE:-}}"; [ -n "$state" ] || state={state}; "#,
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
            "PermissionRequest":[group(cmd,"",2)],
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
    let (cmd, _) = hook(provider)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&settings(provider, &cmd, &host::state()?)?)?
    );
    Ok(())
}

pub(crate) fn arguments(provider: &str, root: &Path) -> Result<(Vec<String>, String)> {
    let (cmd, interpreter) = hook(provider)?;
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
    let mut encoded = host::legacy_json(&json!([config, login]))?;
    if let Some(python) = interpreter {
        encoded = encoded.replace(&python, "python");
    }
    let stamp = format!("{:x}", Sha256::digest(encoded.as_bytes()));
    Ok((args, stamp[..16].into()))
}
