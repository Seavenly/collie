use super::{MAX, seconds, window};
use crate::host;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdout, Command},
};

fn windows(result: &Value) -> Vec<Value> {
    let mut buckets: Vec<_> = match result["rateLimitsByLimitId"].as_object() {
        Some(map) if !map.is_empty() => map.iter().map(|(k, v)| (k.as_str(), v)).collect(),
        _ => vec![("codex", &result["rateLimits"])],
    };
    buckets.sort_by_key(|(key, _)| (*key != "codex", *key));
    let mut meters = Vec::new();
    for (key, limits) in buckets {
        let title = limits["limitName"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_else(|| key.to_owned());
        for (kind, label) in [("primary", "Primary"), ("secondary", "Secondary")] {
            let values = &limits[kind];
            let minutes = seconds(&values["windowDurationMins"]);
            let mut name = match minutes {
                Some(m) if m % 1440 == 0 => format!("{}d", m / 1440),
                Some(m) if m % 60 == 0 => format!("{}h", m / 60),
                Some(m) => format!("{m}m"),
                None => label.into(),
            };
            if key != "codex" {
                name = format!("{} · {name}", title.chars().take(80).collect::<String>());
            }
            if let Some(meter) = window(
                &name,
                &values["usedPercent"],
                &values["resetsAt"],
                minutes.and_then(|m| m.checked_mul(60)),
            ) {
                meters.push(meter);
                if meters.len() == 24 {
                    return meters;
                }
            }
        }
    }
    meters
}

async fn receive(stdout: &mut BufReader<ChildStdout>, id: i64) -> Result<Value> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = (&mut *stdout)
            .take(MAX + 1)
            .read_until(b'\n', &mut line)
            .await?;
        ensure!(
            size <= MAX as usize && line.last() == Some(&b'\n'),
            "Missing Codex response"
        );
        let mut message: Value = serde_json::from_slice(&line)?;
        if message["id"] == id {
            ensure!(message["result"].is_object(), "Invalid Codex response");
            return Ok(message["result"].take());
        }
    }
}

pub(super) async fn read(program: PathBuf) -> Result<Vec<Value>> {
    let mut process = Command::new(program)
        .args([
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            "features.daemon_auto_start=false",
        ])
        .current_dir(host::home()?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = process.stdin.take().context("Missing Codex input")?;
    let mut stdout = BufReader::new(process.stdout.take().context("Missing Codex output")?);
    let result=tokio::time::timeout(Duration::from_secs(7),async{
        let init=json!({"method":"initialize","id":1,"params":{"clientInfo":{"name":"collie","version":"1.0"}}});
        stdin.write_all(format!("{init}\n").as_bytes()).await?;
        receive(&mut stdout,1).await?;
        stdin.write_all(br#"{"method":"initialized"}
{"method":"account/rateLimits/read","id":2}
"#).await?;
        receive(&mut stdout,2).await
    }).await;
    let _ = process.kill().await;
    Ok(windows(&result??))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn buckets_keep_codex_first_and_limit_public_fields() {
        let rows = windows(&json!({"rateLimitsByLimitId":{
            "a":{"limitName":" Model   A ","primary":{"usedPercent":false},"secondary":{"usedPercent":12.5,"windowDurationMins":20,"resetsAt":-1}},
            "codex":{"primary":{"usedPercent":100,"windowDurationMins":1440,"private":"secret"},"secondary":{"usedPercent":101}}
        }}));
        assert_eq!(
            rows,
            vec![
                json!({"label":"1d","used":100,"duration_seconds":86400,"resets_at":null}),
                json!({"label":"Model A · 20m","used":12.5,"duration_seconds":1200,"resets_at":null})
            ]
        );
    }
}
