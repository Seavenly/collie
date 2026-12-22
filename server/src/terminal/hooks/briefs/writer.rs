//! Constrained, ephemeral summary writers. Input stays on stdin, and provider
//! output and excerpts never appear in a process argument or diagnostic.
use crate::{host, provider};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, io::Read, os::unix::fs::OpenOptionsExt, path::Path};
use tokio::process::Command;

const PROMPT: &str = include_str!("prompt.txt");
const SCHEMA: &str = include_str!("schema.json");
const LIMIT: u64 = 1024 * 1024;

pub(super) struct Settings {
    writer: String,
    model: String,
    effort: String,
    pub claude: bool,
    pub codex: bool,
}

fn read(path: &Path) -> Result<Value> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && meta.len() <= LIMIT, "Invalid brief file");
    Ok(serde_json::from_reader(file.take(LIMIT + 1))?)
}

pub(super) fn configuration() -> Result<Value> {
    let config = host::variable("XDG_CONFIG_HOME").unwrap_or(host::home()?.join(".config"));
    let folder = if config.join("collie").exists() {
        "collie"
    } else {
        "rune-rex"
    };
    let path = config.join(folder).join("turn-briefs.json");
    if !path.try_exists()? {
        return Ok(Value::Null);
    }
    read(&path)
}

pub(super) fn settings() -> Result<Option<Settings>> {
    parse_settings(&configuration()?)
}
fn parse_settings(value: &Value) -> Result<Option<Settings>> {
    if value["enabled"] != true || value["decision_inbox"] == true {
        return Ok(None);
    }
    let option = |key: &str, fallback: &str| -> Result<String> {
        match value.get(key) {
            None if !fallback.is_empty() => Ok(fallback.to_owned()),
            other => Ok(other
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.contains('\0'))
                .context("Invalid brief setting")?
                .to_owned()),
        }
    };
    let writer = option("provider", "claude")?;
    ensure!(
        matches!(writer.as_str(), "claude" | "codex"),
        "Invalid writer"
    );
    let model = option(
        "model",
        if writer == "claude" {
            "claude-haiku-5-5"
        } else {
            ""
        },
    )?;
    let effort = option("effort", "low")?;
    let default = json!(["claude"]);
    let sources = value
        .get("sources")
        .unwrap_or(&default)
        .as_array()
        .context("Invalid brief sources")?;
    ensure!(
        sources.iter().all(|s| s == "claude" || s == "codex"),
        "Invalid source"
    );
    Ok(Some(Settings {
        writer,
        model,
        effort,
        claude: sources.iter().any(|s| s == "claude"),
        codex: sources.iter().any(|s| s == "codex"),
    }))
}

pub(super) async fn write(config: &Settings, title: &str, text: &str) -> Result<Value> {
    let prompt = format!(
        "Session: {}\n\nExcerpt:\n\n{text}",
        if title.is_empty() { "an agent" } else { title }
    );
    let state = host::home()?.join(".local/state");
    fs::create_dir_all(&state)?;
    let mut command = Command::new(host::executable(&config.writer).context("Missing provider")?);
    if config.writer == "claude" {
        command.current_dir(state).args([
            "-p",
            "--model",
            &config.model,
            "--effort",
            &config.effort,
            "--no-session-persistence",
            "--tools",
            "",
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--output-format",
            "json",
            "--json-schema",
            SCHEMA.trim_end(),
            "--system-prompt",
            PROMPT.trim_end(),
        ]);
        let bytes =
            provider::exchange(command, Some(prompt.as_bytes()), LIMIT, 120, |_| true).await?;
        let response: Value = serde_json::from_slice(&bytes)?;
        ensure!(response["is_error"] != true, "Brief writer failed");
        let raw = if response["structured_output"].is_null() {
            serde_json::from_str(response["result"].as_str().context("Missing result")?)?
        } else {
            response["structured_output"].clone()
        };
        parse(&raw, response["total_cost_usd"].as_f64())
    } else {
        let scratch = tempfile::tempdir_in(state)?;
        let schema = scratch.path().join("schema.json");
        let answer = scratch.path().join("brief.json");
        fs::write(&schema, SCHEMA)?;
        command
            .current_dir(scratch.path())
            .args([
                "exec",
                "--ephemeral",
                "--ignore-user-config",
                "--ignore-rules",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
                "--cd",
            ])
            .arg(scratch.path())
            .args([
                "--model",
                &config.model,
                "--config",
                &format!("model_reasoning_effort={}", config.effort),
                "--output-schema",
            ])
            .arg(schema)
            .arg("--output-last-message")
            .arg(&answer)
            .arg("-");
        let input = format!("{}\n\n{prompt}", PROMPT.trim_end());
        provider::exchange(command, Some(input.as_bytes()), LIMIT, 120, |code| {
            code == Some(0)
        })
        .await?;
        ensure!(answer.symlink_metadata()?.is_file(), "Invalid brief output");
        parse(&read(&answer)?, None)
    }
}

fn clean(value: &Value, limit: usize) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}
fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn parse(raw: &Value, cost: Option<f64>) -> Result<Value> {
    ensure!(raw["standing"].is_string(), "Missing brief");
    let asks=list(&raw["asks"]).filter(|a|!clean(&a["question"],1).is_empty()).take(6).map(|a|{
        let options=list(&a["options"]).filter(|o|!clean(&o["text"],1).is_empty()).take(8).map(|o|json!({"ref":clean(&o["ref"],24),"text":clean(&o["text"],320)})).collect::<Vec<_>>();
        json!({"ref":clean(&a["ref"],24),"question":clean(&a["question"],2000),"context":clean(&a["context"],2000),"options":options,"recommended":clean(&a["recommended"],320)})
    }).collect::<Vec<_>>();
    let decisions = list(&raw["decisions"])
        .map(|s| clean(s, 320))
        .filter(|s| !s.is_empty())
        .take(5)
        .collect::<Vec<_>>();
    Ok(
        json!({"standing":clean(&raw["standing"],800),"asks":asks,"decisions":decisions,"cost":cost}),
    )
}

pub(super) fn card(ask: &Value) -> (String, Value) {
    let label = clean(&ask["ref"], 24);
    let mut body = clean(&ask["question"], 2000);
    if !label.is_empty() {
        body = format!("{label}: {body}");
    }
    let recommended = &ask["recommended"];
    let has = recommended.as_str().is_some_and(|s| !s.is_empty());
    let mut selected = false;
    let options = list(&ask["options"])
        .enumerate()
        .map(|(index, o)| {
            let label = if o["ref"] == "" {
                (index + 1).to_string()
            } else {
                clean(&o["ref"], 24)
            };
            let pick = has && (o["ref"] == *recommended || o["text"] == *recommended);
            selected |= pick;
            json!({"label":label,"text":o["text"],"recommended":pick})
        })
        .collect::<Vec<_>>();
    let mut details = json!({"context":ask["context"],"groups":[]});
    if !options.is_empty() {
        details["groups"] = json!([{"heading":"","options":options}]);
    }
    if has && !selected {
        details["recommendation"] = recommended.clone();
    }
    (body, details)
}
