//! Resolve a GitHub repository using local metadata only.
use super::Index;
use crate::{commands, git, provider};
use anyhow::{Context, Result, bail, ensure};
use caseless::Caseless;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    task::JoinSet,
    time::{Instant, timeout_at},
};

pub(crate) fn github(remote: &str) -> Option<String> {
    const SSH: &str = "git@github.com:";
    let url;
    let path = if remote
        .get(..SSH.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(SSH))
    {
        &remote[SSH.len()..]
    } else {
        url = url::Url::parse(remote).ok()?;
        if !matches!(url.scheme(), "ssh" | "https" | "git")
            || !url.host_str()?.eq_ignore_ascii_case("github.com")
        {
            return None;
        }
        url.path()
    };
    let path = path.trim_matches('/');
    let repo = path.strip_suffix(".git").unwrap_or(path);
    commands::coordinate(&format!("{repo}#1")).map(|_| repo.to_ascii_lowercase())
}

pub(crate) async fn rank(directory: &Path, repo: &str) -> Option<usize> {
    if !directory.join(".git").exists() {
        return None;
    }
    let mut cmd = git::command(directory).ok()?;
    cmd.args(["remote", "-v"]);
    let output = provider::output(cmd, 16384, 2, false).await.ok()?;
    let mut remotes = [None, None];
    for line in String::from_utf8_lossy(&output).lines() {
        if let Some((name, url)) = line.split_once('\t')
            && let Some(i) = ["origin", "upstream"].iter().position(|&v| v == name)
            && remotes[i].is_none()
            && let Some(value) = url.strip_suffix(" (fetch)")
        {
            remotes[i] = github(value);
        }
    }
    remotes.iter().position(|r| r.as_deref() == Some(repo))
}

pub(crate) async fn validate(directory: &Path, repo: &str) -> Result<(PathBuf, PathBuf)> {
    let msg = format!("Choose a Git checkout of {repo} on the Rex host.");
    let [root, admin, _] = git::paths(directory).await?.context(msg.clone())?;
    ensure!(rank(&root, repo).await.is_some(), "{msg}");
    Ok((root.canonicalize()?, admin.canonicalize()?))
}

pub(crate) async fn find(index: &Arc<Index>, repo: &str) -> Result<PathBuf> {
    let (paths, scanning) = index.lookup().await?;
    let deadline = Instant::now() + Duration::from_secs(6);
    let name = repo.rsplit('/').next().unwrap_or_default();
    let (named, other): (Vec<_>, Vec<_>) = paths.into_iter().partition(|s| {
        s.rsplit('/')
            .next()
            .unwrap_or_default()
            .chars()
            .default_case_fold()
            .eq(name.chars())
    });
    let mut found = Vec::new();
    // Prefer a same-name origin. Only fan out to renamed clones if needed.
    for group in [named, other] {
        let mut work = JoinSet::new();
        let mut paths = group.into_iter();
        loop {
            while work.len() < 12 && Instant::now() < deadline {
                let Some(path) = paths.next() else { break };
                let repo = repo.to_owned();
                work.spawn(async move {
                    let dir = PathBuf::from(path);
                    let priority = timeout_at(deadline, rank(&dir, &repo)).await.ok()??;
                    Some((priority, dir.components().count(), dir))
                });
            }
            let Some(result) = work.join_next().await else {
                break;
            };
            if let Some(hit) = result? {
                found.push(hit);
            }
        }
        if found.iter().any(|v| v.0 == 0) {
            break;
        }
    }
    if let Some((_, _, path)) = found.into_iter().min() {
        return Ok(path);
    }
    ensure!(
        Instant::now() < deadline,
        "The Rex host's checkout lookup timed out. Try again shortly."
    );
    ensure!(
        !scanning,
        "The Rex host is scanning its projects. Try again shortly."
    );
    bail!("{repo} isn't cloned in the Rex host's projects directory.")
}

#[test]
fn fetch_urls() {
    for url in [
        "git@github.com:Org/Repo.git",
        "https://github.com/org/repo/",
        "ssh://git@github.com/org/repo.git",
        "git://github.com/org/repo",
    ] {
        assert_eq!(github(url).as_deref(), Some("org/repo"));
    }
    for url in [
        "https://github.com@other.com/org/repo",
        "git@other.com:org/repo",
        "http://github.com/org/repo",
        "git@github.com:org/repo/sub",
    ] {
        assert!(github(url).is_none());
    }
}
