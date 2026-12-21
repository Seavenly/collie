//! Resolve live authoring terminals and candidate PRs by exact GitHub head.
use crate::{
    Service, commands, database::with_connection, git, launch::worktree, provider, rex, snapshot,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{task::JoinSet, time::timeout};

pub(crate) enum Route<'a> {
    Agents,
    Pulls(&'a str),
}
impl<'a> Route<'a> {
    pub fn parse(path: &'a str) -> Option<Self> {
        if path == "/v1/review/authoring-agents" {
            return Some(Self::Agents);
        }
        let id = path
            .strip_prefix("/v1/agents/")?
            .strip_suffix("/pulls/branch")?;
        commands::valid(id).then_some(Self::Pulls(id))
    }
    pub async fn get(
        self,
        service: &Service,
        headers: &HeaderMap,
        query: &str,
    ) -> Result<Response, StatusCode> {
        if !snapshot::authorized(headers, &service.authorization) {
            return Err(StatusCode::NOT_FOUND);
        }
        let result = match self {
            Self::Agents => authors(service, query).await,
            Self::Pulls(id) => pulls(&service.root, id).await,
        };
        Ok(match result {
            Ok(value) => Json(value).into_response(),
            Err(err) => snapshot::error(StatusCode::CONFLICT, &err.to_string()),
        })
    }
}

#[derive(PartialEq)]
struct Checkout {
    git_dir: PathBuf,
    branch: String,
    head: String,
    origin: String,
    upstream: Option<String>,
    default: bool,
}

async fn symbolic(root: &Path, name: &str) -> Result<String> {
    let mut cmd = git::command(root)?;
    cmd.args(["symbolic-ref", "--quiet", name]);
    let bytes = provider::bounded(cmd, 8192, 2, |code| matches!(code, Some(0 | 1))).await?;
    Ok(String::from_utf8(bytes)?.trim_end_matches('\n').to_owned())
}

async fn checkout(directory: &Path) -> Result<Checkout> {
    let [root, git_dir, _] = git::paths(directory)
        .await?
        .context("The selected terminal is outside a live Git checkout.")?;
    let reference = symbolic(&root, "HEAD").await?;
    let branch = reference
        .strip_prefix("refs/heads/")
        .context("Switch the checkout to a branch or paste the PR URL.")?;
    let origin = git::remote(&root, "origin", false).await;
    let upstream = git::remote(&root, "upstream", false).await;
    let (push, head) = git::push_remote(&root, branch, origin.is_some())
        .await
        .context("This branch has no identifiable GitHub push remote. Paste the PR URL.")?;
    let origin = origin
        .or_else(|| upstream.clone())
        .context("This checkout needs a GitHub origin or upstream to find PRs by branch.")?;
    let upstream = upstream.filter(|repo| repo != &origin);
    let default = matches!(branch, "main" | "master" | "develop" | "trunk" | "HEAD")
        || symbolic(&root, &format!("refs/remotes/{push}/HEAD")).await?
            == format!("refs/remotes/{push}/{branch}");
    Ok(Checkout {
        git_dir,
        branch: branch.into(),
        head,
        origin,
        upstream,
        default,
    })
}

async fn source(root: &Path, id: &str) -> Result<((String, String), Checkout)> {
    let id = id.to_owned();
    let address = with_connection(root, move |db| {
        db.query_row(
            "SELECT session,block FROM agent_sessions WHERE id=? AND archived_at IS NULL",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .context("The selected terminal has no live Claude or Codex session.")
    })
    .await?;
    let directory = worktree::location(root, &address, true)
        .await?
        .context("The selected terminal is outside a live Git checkout.")?;
    Ok((address, checkout(&directory).await?))
}

async fn pulls(root: &Path, id: &str) -> Result<Value> {
    let before = source(root, id).await?;
    let target = &before.1;
    ensure!(
        !target.default,
        "Select a feature branch or paste the PR URL."
    );
    let (owner, name) = target.origin.split_once('/').context("Invalid origin")?;
    let (up_owner, up_name) = target
        .upstream
        .as_deref()
        .unwrap_or(&target.origin)
        .split_once('/')
        .context("Invalid upstream")?;
    let bytes = provider::read(
        "gh",
        &[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            &format!("query={}", include_str!("branches.graphql")),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
            "-f",
            &format!("branch={}", target.branch),
            "-f",
            &format!("upOwner={up_owner}"),
            "-f",
            &format!("upName={up_name}"),
            "-F",
            &format!("includeUpstream={}", target.upstream.is_some()),
        ],
        None,
        256 * 1024,
        8,
        true,
    )
    .await;
    let data = bytes
        .and_then(|b| Ok(serde_json::from_slice(&b)?))
        .context(
            "GitHub did not return pull requests for this branch. Try again or paste the PR URL.",
        )?;
    let result = matches(target, &data)?;
    ensure!(
        source(root, id).await.ok().as_ref() == Some(&before),
        "The terminal's checkout changed. Find by branch again."
    );
    Ok(result)
}

fn matches(target: &Checkout, raw: &Value) -> Result<Value> {
    let mut partial = raw["errors"].as_array().is_some_and(|e| !e.is_empty());
    let mut read = false;
    let mut pulls = vec![];
    let mut keys = HashSet::new();
    for (alias, expected) in [
        ("origin", Some(&target.origin)),
        ("upstream", target.upstream.as_ref()),
    ] {
        let Some(expected) = expected else { continue };
        let repo = &raw["data"][alias];
        let connection = &repo["pullRequests"];
        let Some(nodes) = connection["nodes"].as_array().filter(|_| {
            repo["nameWithOwner"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(expected))
        }) else {
            partial = true;
            continue;
        };
        read = true;
        partial |= connection["pageInfo"]["hasNextPage"] == true;
        for entry in nodes {
            let (Some(number @ 1..=9_999_999_999), Some(title)) =
                (entry["number"].as_u64(), entry["title"].as_str())
            else {
                continue;
            };
            if entry["state"] != "OPEN"
                || entry["headRefName"] != target.branch
                || !entry["headRepository"]["nameWithOwner"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&target.head))
            {
                continue;
            }
            let key = format!("{expected}#{number}");
            if keys.insert(key.clone()) {
                if pulls.len() == 12 {
                    partial = true;
                    break;
                }
                pulls.push(json!({"key":key,"title":title.chars().take(240).collect::<String>()}));
            }
        }
    }
    ensure!(
        read,
        "GitHub did not return pull requests for this checkout's repositories."
    );
    Ok(json!({"branch":target.branch,"pulls":pulls,"partial":partial}))
}

#[derive(Serialize, PartialEq, Eq, Hash)]
struct Agent {
    id: String,
    session: String,
    block: String,
}

async fn agents(root: &Path) -> Result<Vec<Agent>> {
    with_connection(root, |db| {
        let mut stmt = db.prepare(
            "SELECT id,session,block FROM agent_sessions
             WHERE archived_at IS NULL AND background_viewer=0 ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Agent {
                id: row.get(0)?,
                session: row.get(1)?,
                block: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })
    .await
}

async fn current(agent: &Agent) -> Result<Option<Checkout>> {
    let info = match rex::call(
        "com.superlogical.terminal.process",
        json!({"session_id":agent.session,"block_id":agent.block,"args":{}}),
    )
    .await
    {
        Ok(info) => info,
        Err(error) => {
            if rex::session_for(&agent.block).await?.as_ref() != Some(&agent.session) {
                return Ok(None);
            }
            return Err(error);
        }
    };
    if !info["last_exit"].is_null() {
        return Ok(None);
    }
    let Some(directory) = worktree::process_directory(&info) else {
        return Ok(None);
    };
    Ok(checkout(&directory).await.ok())
}

async fn authors(service: &Service, query: &str) -> Result<Value> {
    let key = url::form_urlencoded::parse(query.as_bytes())
        .find(|(k, _)| k == "key")
        .and_then(|(_, v)| commands::coordinate(&v))
        .context("Invalid pull request.")?;
    service.github.schedule(&service.root, false);
    let snapshot = service.github.snapshot().0;
    let head = tokio::task::spawn_blocking(move || snapshot.authoring(&key))
        .await?
        .context(
            "The PR's head repository and branch are unavailable. Refresh Review and try again.",
        )?;
    let rows = agents(&service.root).await?;
    if rows.is_empty() {
        return Ok(json!([]));
    }
    let candidates = timeout(Duration::from_secs(5), async {
        let list = rex::call("session.list", json!({})).await?;
        let sessions: HashSet<_> = list["sessions"]
            .as_array()
            .context("Missing Rex sessions.")?
            .iter()
            .filter_map(|s| s["session_id"].as_str())
            .collect();
        let mut tasks = JoinSet::new();
        let mut result = HashSet::new();
        let mut rows = rows
            .into_iter()
            .filter(|row| sessions.contains(row.session.as_str()));
        loop {
            while tasks.len() < 6
                && let Some(row) = rows.next()
            {
                tasks.spawn(async move { (current(&row).await, row) });
            }
            let Some(done) = tasks.join_next().await else {
                break;
            };
            let (found, row) = done?;
            if let Some(found) = found?
                && head.get("branch").and_then(Value::as_str) == Some(&found.branch)
                && head.get("repository").and_then(Value::as_str) == Some(&found.head)
            {
                result.insert(row);
            }
        }
        Ok::<_, anyhow::Error>(result)
    })
    .await
    .context("The Rex checkout lookup timed out. Try again shortly.")??;
    let mut rows = agents(&service.root).await?;
    rows.retain(|row| candidates.contains(row));
    Ok(serde_json::to_value(rows)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_results_require_verified_repositories_and_preserve_partial_results() {
        let mut target = Checkout {
            git_dir: "/repo/.git".into(),
            branch: "feature".into(),
            head: "me/fork".into(),
            origin: "team/repo".into(),
            upstream: None,
            default: false,
        };
        let entry = json!({"number":1,"state":"OPEN","title":"a".repeat(250),
            "headRefName":"feature","headRepository":{"nameWithOwner":"ME/Fork"}});
        let mut data = json!({"data":{"origin":{"nameWithOwner":"Team/Repo",
            "pullRequests":{"nodes":[entry,entry]}}}});
        let result = matches(&target, &data).unwrap();
        assert_eq!(result["partial"], false);
        assert_eq!(
            result["pulls"],
            json!([{"key":"team/repo#1","title":"a".repeat(240)}])
        );
        target.upstream = Some("up/repo".into());
        assert_eq!(matches(&target, &data).unwrap()["partial"], true);
        data["data"]["origin"]["nameWithOwner"] = json!("other/repo");
        assert!(matches(&target, &data).is_err());
        target.upstream = None;
        data["data"]["origin"]["nameWithOwner"] = json!("team/repo");
        let nodes = data["data"]["origin"]["pullRequests"]["nodes"]
            .as_array_mut()
            .unwrap();
        for number in 2..=13 {
            let mut extra = entry.clone();
            extra["number"] = json!(number);
            nodes.push(extra);
        }
        let result = matches(&target, &data).unwrap();
        assert_eq!(result["partial"], true);
        assert_eq!(result["pulls"].as_array().unwrap().len(), 12);
    }
}
