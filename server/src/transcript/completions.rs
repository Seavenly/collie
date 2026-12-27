//! Discover on the verified task host. Never forward a draft, resume a
//! conversation, or take an executable, directory or arguments from the client.
use crate::{Service, database, host, provider, snapshot};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use collie_protocol::chat::{Completion, completion_name};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::{Mutex, Semaphore},
};

const LIMIT: u64 = 2 * 1024 * 1024;
const MAX: usize = 512;

struct Catalog {
    cwd: String,
    codex: bool,
    expires: Instant,
    items: Vec<Completion>,
}

// Serialize cold starts and coalesce simultaneous phone and desktop requests.
static CACHE: Mutex<VecDeque<Catalog>> = Mutex::const_new(VecDeque::new());

pub(crate) async fn get(
    service: &Service,
    headers: &HeaderMap,
    agent: &str,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    static READS: Semaphore = Semaphore::const_new(4);
    let _permit = READS
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let agent = agent.to_owned();
    let (codex, cwd) = database::with_connection(&service.root, move |db| {
        let super::chat::Verified { codex, cwd, .. } = super::chat::verified(db, &agent, true)?;
        ensure!(Path::new(&cwd).is_absolute(), "Invalid working directory");
        Ok((codex, cwd))
    })
    .await
    .map_err(|_| StatusCode::NOT_FOUND)?;
    let mut cache = tokio::time::timeout(Duration::from_secs(2), CACHE.lock())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    cache.retain(|c| c.expires > Instant::now());
    if let Some(c) = cache.iter().find(|c| c.codex == codex && c.cwd == cwd) {
        return Ok(Json(&c.items).into_response());
    }
    let dir = Path::new(&cwd);
    let active = host::setting("COLLIE_HQ_COMPLETION_PROBES").as_deref() != Some("0")
        && (codex || !managed());
    let result = if active {
        discover(codex, dir).await.ok()
    } else {
        None
    };
    let ttl = if result.is_some() { 60 } else { 15 };
    let items = match result {
        Some(items) => items,
        None => {
            let path = dir.to_owned();
            tokio::task::spawn_blocking(move || passive(codex, &path))
                .await
                .unwrap_or_default()
        }
    };
    let response = Json(&items).into_response();
    if cache.len() >= 16 {
        cache.pop_front();
    }
    cache.push_back(Catalog {
        codex,
        cwd,
        expires: Instant::now() + Duration::from_secs(ttl),
        items,
    });
    Ok(response)
}

fn config(codex: bool) -> Option<PathBuf> {
    let (key, default) = if codex {
        ("CODEX_HOME", ".codex")
    } else {
        ("CLAUDE_CONFIG_DIR", ".claude")
    };
    host::variable(key).or_else(|| Some(host::home().ok()?.join(default)))
}

// Per-run settings cannot override managed hooks. Err on the side of
// passive discovery when policy files exist or cannot be inspected.
fn managed() -> bool {
    let Some(root) = config(false) else {
        return true;
    };
    let present = |p: PathBuf| p.try_exists().unwrap_or(true);
    present(root.join("remote-settings.json"))
        || [
            "/etc/claude-code",
            "/Library/Application Support/ClaudeCode",
        ]
        .iter()
        .any(|dir| {
            [
                "managed-settings.json",
                "managed-settings.d",
                "managed-mcp.json",
            ]
            .iter()
            .any(|name| present(Path::new(dir).join(name)))
        })
        || present("/Library/Managed Preferences/com.anthropic.claudecode.plist".into())
        || host::setting("USER").is_some_and(|user| {
            present(
                Path::new("/Library/Managed Preferences")
                    .join(user)
                    .join("com.anthropic.claudecode.plist"),
            )
        })
}

async fn discover(codex: bool, cwd: &Path) -> Result<Vec<Completion>> {
    let mut cmd = Command::new(
        host::executable(if codex { "codex" } else { "claude" }).context("Missing provider")?,
    );
    cmd.current_dir(cwd);
    let response = if codex {
        cmd.arg("app-server");
        tokio::time::timeout(Duration::from_secs(5), skills(cmd, cwd)).await??
    } else {
        cmd.args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--settings",
            r#"{"disableAllHooks":true}"#,
        ])
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
        let input = json!({"type":"control_request","request_id":"catalog","request":{"subtype":"initialize"}});
        let bytes = provider::exchange(
            cmd,
            Some(format!("{input}\n").as_bytes()),
            LIMIT,
            5,
            |code| code == Some(0),
        )
        .await?;
        bytes
            .split(|b| *b == b'\n')
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .find(|v| v["type"] == "control_response" && v["response"]["request_id"] == "catalog")
            .context("No initialization response")?
    };
    parse(&response, codex, cwd)
}

// Codex cancels pending requests on stdin EOF. Hold the pipe open until
// skills/list replies and stop the isolated process group on every exit.
async fn skills(mut cmd: Command, cwd: &Path) -> Result<Value> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()?;
    let _group = provider::Group::new(&child);
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap().take(LIMIT)).lines();
    let init = json!({"method":"initialize","id":1,"params":{"clientInfo":{"name":"collie","version":env!("CARGO_PKG_VERSION")}}});
    input.write_all(format!("{init}\n").as_bytes()).await?;
    let list = json!({"method":"skills/list","id":2,"params":{"cwds":[cwd]}});
    while let Some(line) = lines.next_line().await? {
        let v: Value = serde_json::from_str(&line)?;
        if v["id"] == 1 {
            ensure!(v["result"].is_object(), "Initialization failed");
            input
                .write_all(format!("{{\"method\":\"initialized\"}}\n{list}\n").as_bytes())
                .await?;
        } else if v["id"] == 2 {
            return Ok(v);
        }
    }
    anyhow::bail!("Missing skills reply")
}

fn parse(response: &Value, codex: bool, cwd: &Path) -> Result<Vec<Completion>> {
    let rows = if codex {
        let data = &response["result"]["data"][0];
        ensure!(data["cwd"].as_str() == cwd.to_str(), "Wrong directory");
        &data["skills"]
    } else {
        &response["response"]["response"]["commands"]
    };
    let mut items: Vec<_> = rows
        .as_array()
        .context("Missing entries")?
        .iter()
        .filter_map(|v| {
            let name = v["name"].as_str()?;
            if !completion_name(name) || (codex && v["enabled"] != true) {
                return None;
            }
            let description = v["shortDescription"]
                .as_str()
                .or_else(|| v["description"].as_str())
                .unwrap_or("");
            let hint = v["argumentHint"].as_str().unwrap_or("");
            Some(Completion {
                name: name.into(),
                description: format!("{hint} {description}")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(180)
                    .collect(),
            })
        })
        .take(MAX)
        .collect();
    items.sort_by(|a, b| a.name.cmp(&b.name));
    items.dedup_by(|a, b| a.name == b.name);
    Ok(items)
}

// Deliberately limited to names from conventional user and project roots.
// Never send file contents as fallback descriptions.
fn passive(codex: bool, cwd: &Path) -> Vec<Completion> {
    use std::{fs, io::Read, os::unix::fs::OpenOptionsExt};
    let mut items = Vec::new();
    let project = if codex { ".agents" } else { ".claude" };
    let roots = [
        Some(cwd.join(project)),
        host::home().ok().map(|h| h.join(project)),
        config(codex),
    ];
    for root in roots.into_iter().flatten() {
        for folder in if codex {
            &["skills"][..]
        } else {
            &["skills", "commands"][..]
        } {
            let Ok(entries) = fs::read_dir(root.join(folder)) else {
                continue;
            };
            for entry in entries.take(MAX).flatten() {
                if items.len() >= MAX {
                    return items;
                }
                let path = entry.path();
                let (name, file) = if *folder == "skills" {
                    (path.file_name(), path.join("SKILL.md"))
                } else if path.extension().is_some_and(|x| x == "md") {
                    (path.file_stem(), path.clone())
                } else {
                    continue;
                };
                let Some(name) = name.and_then(|s| s.to_str()).filter(|n| completion_name(n))
                else {
                    continue;
                };
                if items.iter().any(|c: &Completion| c.name == name) {
                    continue;
                }
                let Ok(f) = fs::File::options()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(file)
                else {
                    continue;
                };
                let mut text = String::new();
                if !f.metadata().is_ok_and(|m| m.is_file())
                    || f.take(8192).read_to_string(&mut text).is_err()
                {
                    continue;
                }
                if text.lines().any(|l| {
                    l.split_once(':').is_some_and(|(k, v)| {
                        k.trim() == "user-invocable" && v.trim().starts_with("false")
                    })
                }) {
                    continue;
                }
                items.push(Completion {
                    name: name.into(),
                    description: "Local command".into(),
                });
            }
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_catalogs_filter_internal_disabled_and_unsafe_entries() {
        let cwd = Path::new("/project");
        let input = json!({"response":{"response":{"commands":[
            {"name":"hidden\n/new"}, {"name":"__private"}, {"name":"x/y"},
            {"name":"sample:custom","argumentHint":"[file]","description":"Check\n  the file"},
            {"name":"sample:custom"}
        ]}}});
        assert_eq!(
            parse(&input, false, cwd).unwrap(),
            vec![Completion {
                name: "sample:custom".into(),
                description: "[file] Check the file".into()
            }]
        );
        let input = json!({"result":{"data":[{"cwd":cwd,"skills":[
            {"name":"enabled","description":"One","enabled":true},
            {"name":"disabled","enabled":false}
        ]}]}});
        assert_eq!(parse(&input, true, cwd).unwrap().len(), 1);
        assert!(parse(&input, true, Path::new("/elsewhere")).is_err());
    }
}
