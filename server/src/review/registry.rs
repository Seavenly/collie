//! Read the registry again when opening a saved review. The visible feed
//! may still describe an earlier generation of a manifest.
use crate::host;
use crate::{commands, git, provider};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(crate) async fn list(local: bool, pinned: bool) -> Result<Vec<Value>> {
    let (program, args): (&str, &[&str]) = if local {
        ("tuicr-reviews", &["list", "--json"])
    } else {
        ("tuicr", &["review", "list", "--all"])
    };
    let bytes = provider::read(
        program,
        args,
        None,
        2 * 1024 * 1024,
        if pinned { 4 } else { 15 },
        false,
    )
    .await?;
    let entries: Vec<Value> = serde_json::from_slice(&bytes)?;
    ensure!(
        entries.iter().all(Value::is_object),
        "Provider returned an invalid list."
    );
    Ok(entries)
}

pub(super) fn saved_key(slug: &str) -> Option<String> {
    slug.strip_prefix("gh:")
        .unwrap_or(slug)
        .split_once("/pr/")
        .and_then(|(repo, n)| commands::coordinate(&format!("{repo}#{n}")))
}

pub(crate) async fn saved_pull(slug: &str) -> Result<String> {
    let key = saved_key(slug).context("Select a registered tuicr review.")?;
    let entries = list(false, false)
        .await
        .context("Could not read the tuicr registry.")?;
    ensure!(
        entries
            .iter()
            .any(|entry| entry["slug"] == slug && entry["kind"] == "pr"),
        "This tuicr review is no longer in the registry. Refresh the feed."
    );
    Ok(key)
}

fn field<'a>(entry: &'a Value, key: &str) -> Option<&'a str> {
    entry[key]
        .as_str()
        .filter(|s| !s.is_empty() && !s.contains('\0'))
}

pub(crate) fn local_slug(entry: &Value) -> Option<String> {
    if matches!(entry["lifecycle"].as_str(), Some("archived" | "integrated")) {
        return None;
    }
    let cwd = field(entry, "worktree").filter(|s| Path::new(s).is_absolute())?;
    let base = field(entry, "base")?;
    let branch = field(entry, "branch")?;
    let identity = match entry["kind"].as_str()? {
        "manifest" => json!([
            "manifest",
            field(entry, "manifest").filter(|s| Path::new(s).is_absolute())?
        ]),
        "legacy" => json!(["legacy", cwd, base, branch]),
        _ => return None,
    };
    Some(format!(
        "local:{}",
        &host::legacy_digest(&identity).ok()?[..32]
    ))
}

pub(crate) struct Local {
    pub cwd: PathBuf,
    pub branch: String,
    pub revisions: String,
    pub range: Option<Value>,
}

pub(crate) async fn entry(slug: &str, data: &Value, pinned: bool) -> Result<Value> {
    ensure!(
        slug.strip_prefix("local:").is_some_and(commands::valid),
        "{}",
        if pinned {
            "Select a pinned agent review."
        } else {
            "Select a registered tuicr review."
        }
    );
    let entries = list(true, pinned).await.context(if pinned {
        "The local review registry could not be read."
    } else {
        "Could not read the tuicr registry."
    })?;
    let stale = "The pinned review changed. Refresh the queue and try again.";
    let entry = entries
        .into_iter()
        .rev()
        .find(|e| local_slug(e).as_deref() == Some(slug))
        .context(if pinned {
            stale
        } else {
            "This tuicr review is no longer in the registry. Refresh the feed."
        })?;
    let manifest = entry["kind"] == "manifest";
    if pinned {
        ensure!(
            manifest
                && data["base"] == entry["base_sha"]
                && data["head"] == entry["head_sha"]
                && ["base", "head"]
                    .iter()
                    .all(|k| data[*k].as_str().is_some_and(git::revision)),
            "{stale}"
        );
    }
    Ok(entry)
}

pub(crate) async fn local(slug: &str, data: &Value, pinned: bool, restore: bool) -> Result<Local> {
    let entry = entry(slug, data, pinned).await?;
    let manifest = entry["kind"] == "manifest";
    let health = field(&entry, "health").unwrap_or("unknown");
    ensure!(
        !restore || health == "current",
        "The saved Review worktree is no longer current."
    );
    ensure!(
        health == "current",
        "Review worktree is not current ({health})."
    );
    let missing = "The review worktree is missing.";
    let cwd = Path::new(field(&entry, "worktree").context(missing)?)
        .canonicalize()
        .context(missing)?;
    ensure!(cwd.is_dir(), "{missing}");
    let branch = field(&entry, "branch").context("Missing branch")?;
    let (first, last) = if manifest {
        let sha = |k| {
            field(&entry, k)
                .filter(|s| git::revision(s))
                .map(str::to_owned)
                .context("The review registry omitted its base or head commit.")
        };
        (sha("base_sha")?, sha("head_sha")?)
    } else {
        (
            git::commit(&cwd, field(&entry, "base").context("Missing base")?).await?,
            git::commit(&cwd, branch).await?,
        )
    };
    Ok(Local {
        cwd,
        branch: branch.into(),
        revisions: format!("{first}...{last}"),
        range: pinned.then(|| json!({"base":first,"head":last})),
    })
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct LocalReview {
    pub slug: String,
    pub revision: String,
    pub root: PathBuf,
    pub branch: String,
    pub title: String,
}

pub(crate) fn revision(entry: &Value) -> Result<String> {
    Ok(host::legacy_digest(entry)?[..32].to_owned())
}

pub(crate) async fn active() -> Result<Vec<LocalReview>> {
    if host::executable("tuicr-reviews").is_none() {
        return Ok(vec![]);
    }
    let mut reviews = Vec::new();
    for entry in list(true, true).await? {
        let Some(slug) = local_slug(&entry) else {
            continue;
        };
        let worktree = field(&entry, "worktree").context("Missing review checkout")?;
        let Ok(root) = Path::new(worktree).canonicalize() else {
            continue;
        };
        let branch = field(&entry, "branch")
            .context("Missing branch")?
            .to_owned();
        let title = field(&entry, "summary")
            .unwrap_or(&branch)
            .chars()
            .take(200)
            .collect();
        reviews.push(LocalReview {
            slug,
            revision: revision(&entry)?,
            root,
            branch,
            title,
        });
    }
    Ok(reviews)
}

pub(crate) async fn change(
    service: &crate::Service,
    slug: &str,
    expected: &str,
    operation: &str,
    lease: Option<&std::fs::File>,
) -> Result<()> {
    ensure!(
        slug.strip_prefix("local:").is_some_and(commands::valid),
        "Select a local agent review."
    );
    ensure!(
        matches!(operation, "approve" | "unapprove" | "remove"),
        "Choose a local review action."
    );
    let _guard = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        service.registry.writer.lock(),
    )
    .await
    .context("The local review registry is busy. Try again shortly.")?;
    let entries = list(true, true).await?;
    let changed = "The local review changed. Refresh the queue and try again.";
    let row = entries
        .iter()
        .rev()
        .find(|e| local_slug(e).as_deref() == Some(slug))
        .context(changed)?;
    ensure!(revision(row)? == expected, changed);
    let folder = field(row, "worktree").context(changed)?;
    let base = field(row, "base").context(changed)?;
    let branch = field(row, "branch").context(changed)?;
    let mut cmd = tokio::process::Command::new(
        host::executable("tuicr-reviews").context("Missing tuicr-reviews")?,
    );
    if let Some(lease) = lease {
        provider::inherit(&mut cmd, lease)?;
    }
    let deleting = operation == "remove";
    let approved = operation == "approve";
    if deleting {
        cmd.arg("rm");
        if row["kind"] == "legacy" {
            let canonical = Path::new(folder).canonicalize().ok();
            ensure!(
                !entries.iter().any(|other| other["kind"] == "manifest"
                    && other["base"] == base
                    && other["branch"] == branch
                    && field(other, "worktree").is_some_and(|path| path == folder
                        || canonical.as_ref().is_some_and(|f| Path::new(path)
                            .canonicalize()
                            .ok()
                            .as_ref()
                            == Some(f)))),
                "A pipeline review shares this worktree and branch range. Remove its projection first."
            );
        }
    } else {
        ensure!(
            row["kind"] == "legacy",
            "Pipeline reviews are approved through agent-flow."
        );
        ensure!(
            (row["lifecycle"] == "approved") != approved,
            "This review already has that approval state."
        );
        ensure!(
            !approved || row["health"] == "current",
            "Review worktree is not current ({}).",
            row["health"].as_str().unwrap_or("unknown")
        );
        cmd.arg("toggle-approved");
    }
    if row["kind"] == "manifest" {
        cmd.args(["--manifest", field(row, "manifest").context(changed)?]);
    } else {
        cmd.args(["--worktree", folder, "--base", base, "--branch", branch]);
    }
    provider::output(cmd, 16384, 4, false)
        .await
        .context("Could not update the local review registry.")?;
    let latest = list(true, true).await?;
    let current = latest
        .iter()
        .find(|e| local_slug(e).as_deref() == Some(slug));
    // Publish the same read used to verify the mutation while the writer
    // lock still excludes a concurrent registry poll.
    service.registry.publish_local(latest.clone()).await?;
    if deleting {
        ensure!(
            current.is_none(),
            "The registry still contains this review."
        );
    } else {
        ensure!(
            current.is_some_and(|r| (r["lifecycle"] == "approved") == approved),
            "The registry has a different approval state. Refresh and check the review."
        );
    }
    Ok(())
}
