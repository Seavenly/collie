//! A squash merge can justify keeping only the branch when local Git
//! ancestry is inconclusive. Bind evidence to both remotes and the exact tip.
use crate::{
    commands,
    git::{self, config, remote},
    provider,
};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Pull {
    pub key: String,
    repo: String,
    source: String,
    branch: String,
    head: String,
    base: String,
    commit: String,
}

async fn read(key: &str) -> Option<Pull> {
    let key = commands::coordinate(key)?;
    let (repo, n) = key.split_once('#')?;
    let data = provider::read(
        "gh",
        &[
            "api",
            "--hostname",
            "github.com",
            "--method",
            "GET",
            &format!("repos/{repo}/pulls/{n}"),
        ],
        None,
        256 * 1024,
        3,
        false,
    )
    .await
    .ok()?;
    let item: Value = serde_json::from_slice(&data).ok()?;
    let head = &item["head"];
    let base = &item["base"];
    if item["number"].as_u64()? != n.parse::<u64>().ok()?
        || item["merged"] != true
        || item["state"] != "closed"
        || !base["repo"]["full_name"]
            .as_str()?
            .eq_ignore_ascii_case(repo)
        || base["repo"]["default_branch"] != base["ref"]
    {
        return None;
    }
    item["merged_at"]
        .as_str()?
        .parse::<jiff::Timestamp>()
        .ok()?;
    let source = head["repo"]["full_name"].as_str()?.to_ascii_lowercase();
    let branch = head["ref"].as_str()?.to_owned();
    let base = base["ref"].as_str()?.to_owned();
    let head = head["sha"].as_str()?.to_owned();
    let commit = item["merge_commit_sha"].as_str()?.to_owned();
    if !git::revision(&head)
        || !git::revision(&commit)
        || source.is_empty()
        || base.is_empty()
        || branch.is_empty()
    {
        return None;
    }
    Some(Pull {
        repo: repo.into(),
        key,
        source,
        branch,
        base,
        head,
        commit,
    })
}

async fn repositories(root: &Path, branch: &str, reference: &str) -> Option<(String, String)> {
    let origin = remote(root, "origin", false).await;
    let repo = if reference.starts_with("refs/remotes/origin/") {
        origin.clone()?
    } else {
        let local = reference.strip_prefix("refs/heads/")?;
        let upstream = config(root, &format!("branch.{local}.remote")).await.ok()?;
        let merge = config(root, &format!("branch.{local}.merge")).await.ok()?;
        if upstream.is_empty() && merge.is_empty() {
            origin.clone()?
        } else if !upstream.is_empty() && upstream != "." && merge == reference {
            remote(root, &upstream, false).await?
        } else {
            return None;
        }
    };
    let (_, head) = git::push_remote(root, branch, origin.is_some()).await?;
    Some((repo, head))
}

pub(super) async fn evidence(
    root: &Path,
    branch: &str,
    head: &str,
    reference: &str,
    base: &str,
    keys: &[String],
    prior: Option<&Pull>,
) -> Option<Pull> {
    if keys.is_empty() && prior.is_none() {
        return None;
    }
    let (repo, source) = repositories(root, branch, reference).await?;
    let matches = |p: &Pull| {
        p.head == head
            && p.branch == branch
            && p.base == base
            && p.repo == repo
            && p.source == source
    };
    if let Some(pull) = prior {
        return matches(pull).then(|| pull.clone());
    }
    for key in keys {
        if key
            .split_once('#')
            .is_some_and(|(name, _)| name.eq_ignore_ascii_case(&repo))
            && let Some(pull) = read(key).await.filter(matches)
        {
            return Some(pull);
        }
    }
    None
}
