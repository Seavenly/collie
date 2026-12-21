//! Local Rex commands stay on the native CLI. Terminal IDs are canonicalized
//! before looking up an owner or writing any task state.
use crate::host;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

pub(crate) fn target(kind: &str, value: Option<&str>) -> Result<String> {
    let raw = value.context("A Rex session and block are required.")?;
    let id = raw
        .strip_prefix(&format!("{kind}:"))
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .context("Invalid Rex session or block ID.")?;
    Ok(format!("{kind}:{id}"))
}

pub async fn call(method: &str, payload: Value) -> Result<Value> {
    with_lease(method, payload, None).await
}

pub(crate) async fn with_lease(
    method: &str,
    payload: Value,
    lease: Option<&std::fs::File>,
) -> Result<Value> {
    let program = host::executable("rex").context("rex is unavailable on the Rex host.")?;
    let mut command = Command::new(program);
    if let Some(lease) = lease {
        crate::provider::inherit(&mut command, lease)?;
    }
    let mut child = command
        .args([
            "--autostart=false",
            "--timeout",
            "4s",
            "api",
            "call",
            method,
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let operation = async {
        let mut stdin = child.stdin.take().context("Missing Rex input")?;
        stdin.write_all(payload.to_string().as_bytes()).await?;
        drop(stdin);
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .context("Missing Rex output")?
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .await?;
        ensure!(
            bytes.len() <= 16 * 1024 * 1024 && child.wait().await?.success(),
            "Rex command failed"
        );
        Ok::<Value, anyhow::Error>(serde_json::from_slice(&bytes)?)
    };
    tokio::time::timeout(Duration::from_secs(5), operation)
        .await
        .unwrap_or_else(|e| Err(e.into()))
        .with_context(|| format!("Rex could not complete {method}."))
}

pub async fn terminal() -> Result<[String; 2]> {
    let block = target("block", env::var("REX_BLOCK").ok().as_deref())?;
    if let Ok(value) = env::var("REX_SESSION")
        && !value.is_empty()
    {
        return Ok([target("session", Some(&value))?, block]);
    }
    let session = session_for(&block)
        .await?
        .context("Rex could not find the session for this terminal.")?;
    Ok([session, block])
}

pub(crate) async fn session_for(block: &str) -> Result<Option<String>> {
    let reply = call(
        "target.resolve",
        json!({"kinds":["session"],"queries":[block]}),
    )
    .await?;
    let results = reply["results"]
        .as_array()
        .context("Rex could not verify terminal sessions.")?;
    ensure!(
        results.len() == 1 && results[0]["query"] == block,
        "Rex could not verify terminal sessions."
    );
    let result = &results[0];
    if result["status"] == "not_found" {
        return Ok(None);
    }
    ensure!(
        result["status"] == "resolved" && result["target"]["kind"] == "session",
        "Rex could not verify a unique terminal session."
    );
    Ok(Some(target(
        "session",
        result["target"]["session_id"].as_str(),
    )?))
}
