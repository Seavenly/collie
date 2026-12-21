use super::{PATCH, Patch, Source, commits, decode, param, patch, run};
use crate::{Service, commands, git, projects::checkout, provider, review::registry};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::path::Path;
use tokio::sync::Semaphore;

static DIFFS: Semaphore = Semaphore::const_new(2);

async fn checked_root(directory: &Path) -> Result<()> {
    let [root, _, _] = git::paths(directory).await?.context("No Git checkout")?;
    ensure!(
        root.canonicalize()? == directory.canonicalize()?,
        "The checkout changed."
    );
    Ok(())
}

async fn pinned(data: &Value) -> Result<Patch> {
    let entry = registry::entry(param(data, "slug"), data, true).await?;
    let root = Path::new(param(&entry, "worktree"));
    let (base, head) = commits(data, "base")?;
    let missing = "The pinned commits could not be read in this review checkout.";
    checked_root(root).await.context(missing)?;
    let common = git::branch_point(root, &base, &head)
        .await
        .context(missing)?;
    let mut result = patch(root, false, None, &[&common, &head], &[], false)
        .await
        .context(missing)?;
    result.source = Some(Source::Commits(root.canonicalize()?, common, head));
    Ok(result)
}

async fn local(service: &Service, repo: &str, number: &str) -> Result<Patch> {
    let root = checkout::find(&service.projects, repo).await?;
    let remote = checkout::rank(&root, repo)
        .await
        .context("The pull request checkout changed.")?;
    let remote = ["origin", "upstream"][remote];
    let raw = provider::read(
        "gh",
        &[
            "api",
            "--hostname",
            "github.com",
            "--method",
            "GET",
            &format!("repos/{repo}/pulls/{number}"),
        ],
        None,
        256 * 1024,
        4,
        false,
    )
    .await?;
    let pull: Value = serde_json::from_slice(&raw)?;
    ensure!(
        pull["number"] == number.parse::<u64>()?
            && pull["base"]["repo"]["full_name"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(repo)),
        "GitHub returned a different pull request."
    );
    let sha = |key: &str| {
        pull[key]["sha"]
            .as_str()
            .filter(|s| git::revision(s))
            .context("Missing pull request commit")
    };
    let base = sha("base")?;
    let head = sha("head")?;
    let mut missing = Vec::new();
    for (name, id) in [("base", base), ("head", head)] {
        if run(
            &root,
            &["cat-file", "-e", &format!("{id}^{{commit}}")],
            1024,
            2,
        )
        .await
        .is_err()
        {
            missing.push(format!("+{id}:refs/collie/review/{repo}/{number}/{name}"));
        }
    }
    if !missing.is_empty() {
        let mut args = vec![
            "fetch",
            "--no-prune",
            "--no-prune-tags",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-auto-maintenance",
            "--no-recurse-submodules",
            "--refmap=",
            "--",
            remote,
        ];
        args.extend(missing.iter().map(String::as_str));
        run(&root, &args, 16384, 12).await?;
    }
    checked_root(&root).await?;
    let common = git::branch_point(&root, base, head).await?;
    let mut result = patch(
        &root,
        false,
        Some("--unified=3"),
        &[&common, head],
        &[],
        false,
    )
    .await?;
    result.source = Some(Source::Commits(root.canonicalize()?, common, head.into()));
    Ok(result)
}

pub(super) async fn read(
    service: &Service,
    path: &str,
    query: &str,
    data: &Value,
) -> Result<Patch> {
    let _permit = DIFFS
        .try_acquire()
        .context("Two diffs are already loading. Try again shortly.")?;
    if path.ends_with("/agent-patch") {
        return pinned(data).await;
    }
    let raw = percent_encoding::percent_decode_str(query).decode_utf8_lossy();
    let key = commands::coordinate(&raw)
        .filter(|_| !raw.contains("://"))
        .context("Enter a pull request as owner/repository#number.")?;
    let (repo, number) = key.split_once('#').context("Invalid pull request")?;
    if let Ok(result) = local(service, repo, number).await {
        return Ok(result);
    }
    // A clone and its history are optional. A GitHub-only patch has no
    // context ticket since we cannot prove its exact underlying objects.
    let bytes = provider::read(
        "gh",
        &["pr", "diff", number, "--repo", repo, "--color", "never"],
        None,
        PATCH,
        25,
        false,
    )
    .await?;
    Ok(Patch::plain(decode(&bytes)?))
}
