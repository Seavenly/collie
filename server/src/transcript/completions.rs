//! Discover on the verified task host. Never forward a draft, resume a
//! conversation, or take an executable, directory or arguments from the client.
use crate::{Service, database, host, provider, snapshot};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use collie_protocol::chat::{Completion, ContextWindow, ModelOption, completion_name, model_value};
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
    /// None when the provider couldn't be asked. Never guessed from files.
    models: Option<Vec<ModelOption>>,
}

/// One provider startup answers both the command and the model catalog.
pub(super) struct Probe {
    pub items: Vec<Completion>,
    pub models: Option<Vec<ModelOption>>,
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
    Ok(Json(probe(service, agent).await?.items).into_response())
}

async fn located(service: &Service, agent: &str) -> Result<(bool, String), StatusCode> {
    let agent = agent.to_owned();
    database::with_connection(&service.root, move |db| {
        let super::chat::Verified { codex, cwd, .. } = super::chat::verified(db, &agent, true)?;
        ensure!(Path::new(&cwd).is_absolute(), "Invalid working directory");
        Ok((codex, cwd))
    })
    .await
    .map_err(|_| StatusCode::NOT_FOUND)
}

fn probing(codex: bool) -> bool {
    host::setting("COLLIE_SERVER_COMPLETION_PROBES").as_deref() != Some("0")
        && (codex || !managed())
}

/// Callers must authorize the request first.
pub(super) async fn probe(service: &Service, agent: &str) -> Result<Probe, StatusCode> {
    static READS: Semaphore = Semaphore::const_new(4);
    let _permit = READS
        .try_acquire()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (codex, cwd) = located(service, agent).await?;
    let mut cache = tokio::time::timeout(Duration::from_secs(2), CACHE.lock())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    cache.retain(|c| c.expires > Instant::now());
    if let Some(c) = cache.iter().find(|c| c.codex == codex && c.cwd == cwd) {
        return Ok(Probe {
            items: c.items.clone(),
            models: c.models.clone(),
        });
    }
    let dir = Path::new(&cwd);
    let result = if probing(codex) {
        discover(codex, dir).await.ok()
    } else {
        None
    };
    let ttl = if result.is_some() { 60 } else { 15 };
    let (items, models) = match result {
        Some(found) => found,
        None => {
            let path = dir.to_owned();
            let items = tokio::task::spawn_blocking(move || passive(codex, &path))
                .await
                .unwrap_or_default();
            (items, None)
        }
    };
    if cache.len() >= 16 {
        cache.pop_front();
    }
    cache.push_back(Catalog {
        codex,
        cwd,
        expires: Instant::now() + Duration::from_secs(ttl),
        items: items.clone(),
        models: models.clone(),
    });
    Ok(Probe {
        items,
        models,
    })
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
// passive discovery when policy files exist or cannot be inspected, unless
// every policy file only adds hooks a startup without a prompt never runs.
fn managed() -> bool {
    let Some(root) = config(false) else {
        return true;
    };
    let present = |p: PathBuf| p.try_exists().unwrap_or(true);
    let unsafe_policy = |p: PathBuf| present(p.clone()) && !inert(&p);
    unsafe_policy(root.join("remote-settings.json"))
        || [
            "/etc/claude-code",
            "/Library/Application Support/ClaudeCode",
        ]
        .iter()
        .any(|dir| {
            let dir = Path::new(dir);
            unsafe_policy(dir.join("managed-settings.json"))
                || present(dir.join("managed-mcp.json"))
                || (present(dir.join("managed-settings.d"))
                    && std::fs::read_dir(dir.join("managed-settings.d")).map_or(true, |entries| {
                        entries
                            .take(64)
                            .any(|e| e.map_or(true, |e| !inert(&e.path())))
                    }))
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

// An initialize-only probe sends no prompt and calls no tools. Accept a
// policy file only when it is plain JSON whose hooks all wait for a tool.
fn inert(path: &Path) -> bool {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    let Ok(file) = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    else {
        return false;
    };
    let mut text = String::new();
    if !file.metadata().is_ok_and(|m| m.is_file())
        || file.take(256 * 1024).read_to_string(&mut text).is_err()
    {
        return false;
    }
    serde_json::from_str::<Value>(&text).is_ok_and(|v| policy_inert(&v))
}

fn policy_inert(policy: &Value) -> bool {
    const KEYS: [&str; 5] = ["$schema", "env", "hooks", "parentSettingsBehavior", "permissions"];
    const TOOL_EVENTS: [&str; 4] = [
        "PermissionRequest",
        "PostToolUse",
        "PostToolUseFailure",
        "PreToolUse",
    ];
    let Some(policy) = policy.as_object() else {
        return false;
    };
    policy.keys().all(|k| KEYS.contains(&k.as_str()))
        && policy.get("hooks").is_none_or(|hooks| {
            hooks
                .as_object()
                .is_some_and(|h| h.keys().all(|e| TOOL_EVENTS.contains(&e.as_str())))
        })
}

async fn discover(codex: bool, cwd: &Path) -> Result<(Vec<Completion>, Option<Vec<ModelOption>>)> {
    let mut cmd = Command::new(
        host::executable(if codex { "codex" } else { "claude" }).context("Missing provider")?,
    );
    cmd.current_dir(cwd);
    let response = if codex {
        cmd.arg("app-server");
        let (skills, models) =
            tokio::time::timeout(Duration::from_secs(5), skills(cmd, cwd)).await??;
        return Ok((
            parse(&skills, true, cwd)?,
            models.and_then(|m| super::models::codex(&m)),
        ));
    } else {
        control(cmd, &["initialize"]).await?
    };
    Ok((
        parse(&response, codex, cwd)?,
        super::models::claude(&response["response"]["response"]["models"]),
    ))
}

// Ask Claude Code for startup facts and return its last reply. Sends no
// prompt, keeps no session and runs no hooks or MCP servers.
async fn control(mut cmd: Command, requests: &[&str]) -> Result<Value> {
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
    let input: String = requests
        .iter()
        .map(|name| {
            let request = json!({"type":"control_request","request_id":name,"request":{"subtype":name}});
            format!("{request}\n")
        })
        .collect();
    let bytes = provider::exchange(cmd, Some(input.as_bytes()), LIMIT, 5, |code| {
        code == Some(0)
    })
    .await?;
    let last = *requests.last().context("No request")?;
    bytes
        .split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .find(|v| v["type"] == "control_response" && v["response"]["request_id"] == last)
        .context("No control response")
}

/// Claude transcripts record tokens but never the limit they count towards.
struct Limit {
    cwd: String,
    model: String,
    expires: Instant,
    window: Option<u64>,
}

static LIMITS: Mutex<VecDeque<Limit>> = Mutex::const_new(VecDeque::new());

/// The limit Claude Code itself reports for a conversation's model. Codex
/// writes its limit in the transcript, so it never needs this.
pub(crate) async fn window(
    service: &Service,
    headers: &HeaderMap,
    agent: &str,
    query: &str,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut model = query
        .strip_prefix("model=")
        .filter(|m| model_value(m) && m.starts_with("claude-"))
        .ok_or(StatusCode::BAD_REQUEST)?
        .to_owned();
    let (codex, cwd) = located(service, agent).await?;
    if codex {
        return Err(StatusCode::NOT_FOUND);
    }
    // Transcripts drop the suffix that selects the larger window.
    let choice = crate::launch::model_choice::load(&service.root, agent);
    if !model.ends_with("[1m]") && choice.model.is_some_and(|m| m.ends_with("[1m]")) {
        model.push_str("[1m]");
    }
    let mut cache = tokio::time::timeout(Duration::from_secs(8), LIMITS.lock())
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    cache.retain(|c| c.expires > Instant::now());
    let known = cache.iter().find(|c| c.cwd == cwd && c.model == model);
    let window = if let Some(known) = known {
        known.window
    } else {
        let window = if probing(false) {
            limit(Path::new(&cwd), &model).await.ok()
        } else {
            None
        };
        if cache.len() >= 32 {
            cache.pop_front();
        }
        let ttl = if window.is_some() { 3600 } else { 60 };
        cache.push_back(Limit {
            cwd,
            model,
            expires: Instant::now() + Duration::from_secs(ttl),
            window,
        });
        window
    };
    let window = window.ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(Json(ContextWindow { window }).into_response())
}

async fn limit(cwd: &Path, model: &str) -> Result<u64> {
    let mut cmd = Command::new(host::executable("claude").context("Missing provider")?);
    cmd.current_dir(cwd).args(["--model", model]);
    let reply = control(cmd, &["initialize", "get_context_usage"]).await?;
    reported(&reply["response"]["response"], model)
}

// Claude can substitute another model. Never label its limit as this one's.
fn reported(usage: &Value, model: &str) -> Result<u64> {
    let base = |m: &str| m.trim_end_matches("[1m]").to_owned();
    ensure!(
        usage["model"].as_str().map(base) == Some(base(model)),
        "Another model answered"
    );
    usage["rawMaxTokens"]
        .as_u64()
        .filter(|n| *n > 0)
        .context("No context limit")
}

// Codex cancels pending requests on stdin EOF. Hold the pipe open until
// skills/list and model/list reply and stop the isolated process group on
// every exit. Older Codex versions without model/list still list skills.
async fn skills(mut cmd: Command, cwd: &Path) -> Result<(Value, Option<Vec<Value>>)> {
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
    let models = |id: u64, cursor: &Value| {
        let params = if cursor.is_string() { json!({"cursor": cursor}) } else { json!({}) };
        format!("{}\n", json!({"method":"model/list","id":id,"params":params}))
    };
    let mut skills = None;
    let mut pages = Some(Vec::new());
    let mut waiting = 3;
    while let Some(line) = lines.next_line().await? {
        let v: Value = serde_json::from_str(&line)?;
        if v["id"] == 1 {
            ensure!(v["result"].is_object(), "Initialization failed");
            let first = models(waiting, &Value::Null);
            input
                .write_all(format!("{{\"method\":\"initialized\"}}\n{list}\n{first}").as_bytes())
                .await?;
        } else if v["id"] == 2 {
            skills = Some(v);
        } else if v["id"] == waiting {
            let next = &v["result"]["nextCursor"];
            match (&mut pages, v["result"]["data"].as_array()) {
                (Some(found), Some(data)) => found.extend(data.iter().cloned()),
                _ => pages = None,
            }
            waiting += 1;
            if pages.is_some() && next.is_string() && waiting < 8 {
                input.write_all(models(waiting, next).as_bytes()).await?;
                continue;
            }
            waiting = 0;
        }
        if waiting == 0
            && let Some(skills) = skills.take()
        {
            return Ok((skills, pages.filter(|p| !p.is_empty())));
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
    fn only_policies_whose_hooks_wait_for_tools_allow_a_startup_probe() {
        let tool = json!({"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"x"}]}]},
            "parentSettingsBehavior":"merge"});
        assert!(policy_inert(&tool));
        assert!(policy_inert(&json!({"env":{"A":"1"}})));
        assert!(!policy_inert(&json!({"hooks":{"SessionStart":[]}})));
        assert!(!policy_inert(&json!({"hooks":{"SessionEnd":[]}})));
        assert!(!policy_inert(&json!({"enabledPlugins":{}})));
        assert!(!policy_inert(&json!({"hooks":[]})));
        assert!(!policy_inert(&json!([])));
    }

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
    #[test]
    fn a_context_limit_only_counts_for_the_model_that_was_asked() {
        let usage = json!({"model":"claude-opus-5-6","rawMaxTokens":1_000_000});
        assert_eq!(reported(&usage, "claude-opus-5-6").unwrap(), 1_000_000);
        assert_eq!(reported(&usage, "claude-opus-5-6[1m]").unwrap(), 1_000_000);
        assert!(reported(&usage, "claude-haiku-5-5").is_err());
        assert!(reported(&json!({"rawMaxTokens":1}), "claude-opus-5-6").is_err());
        let empty = json!({"model":"claude-opus-5-6","rawMaxTokens":0});
        assert!(reported(&empty, "claude-opus-5-6").is_err());
    }
}
