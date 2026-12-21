//! Literal pathspecs only. Re-read the live status before accepting a
//! per-file change, including the other half of a rename.
use super::{FORMAT, PATCH, Patch, STATUS, Source, commits, decode, param, patch, relative, run};
use crate::{git, launch::worktree::location, provider, rex};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path, time::Duration};

async fn status(root: &Path, paths: &[&str]) -> Result<String> {
    let mut args = vec![
        "--literal-pathspecs",
        "status",
        "--porcelain=v2",
        "-z",
        "--untracked-files=all",
        "--ignore-submodules=none",
        "--",
    ];
    args.extend(paths);
    run(root, &args, STATUS, 3).await
}

async fn addition(root: &Path, path: &str, limit: u64, optional: bool) -> Result<String> {
    let file = root.join(path);
    let meta = match file.symlink_metadata() {
        Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        result => result?,
    };
    ensure!(
        meta.is_file() && file.canonicalize()?.starts_with(root.canonicalize()?),
        "Choose a regular file inside this checkout."
    );
    let mut git = git::command(root)?;
    let path = if path == "-" { "./-" } else { path };
    git.args(["diff", "--no-index"])
        .args(FORMAT)
        .args(["--", "/dev/null", path]);
    decode(&provider::bounded(git, limit, 8, |code| matches!(code, Some(0 | 1))).await?)
}

async fn untracked(root: &Path, paths: &[&str], report: bool) -> Result<String> {
    let current = status(root, paths).await?;
    let present: BTreeSet<_> = current
        .split('\0')
        .filter_map(|s| s.strip_prefix("? "))
        .collect();
    let mut result = String::new();
    for &path in paths {
        if !present.contains(path) {
            ensure!(
                report,
                "This file is no longer untracked. Refresh Git to review its current state."
            );
            continue;
        }
        let remaining = PATCH.saturating_sub(result.len() as u64);
        ensure!(
            remaining > 0,
            "The report patch exceeded its time or size limit."
        );
        result.push_str(&addition(root, path, remaining, report).await?);
        ensure!(
            result.len() <= PATCH as usize,
            "The report patch exceeds 8 MiB."
        );
    }
    Ok(result)
}

async fn conflict(root: &Path, path: &str, side: &str, context: Option<&str>) -> Result<String> {
    let stage = ["base", "ours", "theirs"]
        .iter()
        .position(|&s| s == side)
        .context("Choose the base, ours, or theirs for the comparison.")?;
    let current = status(root, &[path]).await?;
    let row = current
        .split('\0')
        .filter_map(|s| s.strip_prefix("u "))
        .map(|s| s.splitn(10, ' ').collect::<Vec<_>>())
        .find(|fields| fields.get(9) == Some(&path))
        .context("This file is no longer conflicted. Refresh Git to review its current state.")?;
    if row[stage + 2] == "000000" {
        return addition(root, path, PATCH, true).await;
    }
    let option = format!("--{side}");
    let mut args = vec!["--literal-pathspecs", "diff", &option];
    args.extend(FORMAT);
    args.extend(context);
    args.extend(["--", path]);
    let text = run(root, &args, PATCH, 8).await?;
    Ok(text
        .strip_prefix(&format!("* Unmerged path {path}\n"))
        .unwrap_or(&text)
        .to_owned())
}

async fn renames(root: &Path, staged: bool, revisions: &[&str]) -> Result<Vec<(String, String)>> {
    let mut args = vec!["diff"];
    if staged {
        args.push("--cached")
    }
    args.extend(["--name-status", "-z", "--find-renames", "--diff-filter=R"]);
    args.extend(FORMAT);
    args.extend(revisions);
    args.push("--");
    let raw = run(root, &args, STATUS, 3).await?;
    let mut fields = raw.split('\0');
    let mut result = Vec::new();
    while fields.next().is_some_and(|s| s.starts_with('R')) {
        if let (Some(a), Some(b)) = (fields.next(), fields.next()) {
            result.push((a.into(), b.into()))
        }
    }
    Ok(result)
}

async fn selected(
    root: &Path,
    paths: &[&str],
    staged: bool,
    revisions: &[&str],
) -> Result<Vec<String>> {
    let mut args = vec!["--literal-pathspecs", "diff"];
    if staged {
        args.push("--cached")
    }
    args.extend(["--name-status", "-z", "--no-renames", "--diff-filter=ACDMT"]);
    args.extend(FORMAT);
    args.extend(revisions);
    args.push("--");
    args.extend(paths);
    let raw = run(root, &args, STATUS, 3).await?;
    let mut fields = raw.split('\0');
    let mut result = BTreeSet::new();
    let mut check = false;
    while let (Some(code), Some(path)) = (fields.next(), fields.next()) {
        if paths.contains(&path) {
            result.insert(path.to_owned());
            check |= matches!(code, "A" | "D");
        }
    }
    if check {
        for (a, b) in renames(root, staged, revisions).await? {
            if result.contains(&a) || result.contains(&b) {
                result.extend([a, b]);
            }
        }
    }
    Ok(result.into_iter().collect())
}

async fn tracked(
    root: &Path,
    path: &str,
    original: Option<&str>,
    staged: bool,
) -> Result<Vec<String>> {
    let mut paths = vec![path];
    if let Some(name) = original
        && name != path
    {
        relative(name)?;
        paths.push(name)
    }
    let current = status(root, &paths).await?;
    let mut fields = current.split('\0');
    while let Some(item) = fields.next() {
        let Some((kind, data)) = item.split_once(' ') else {
            continue;
        };
        let n = match kind {
            "1" => 8,
            "2" => 9,
            _ => continue,
        };
        let prior = if kind == "2" { fields.next() } else { None };
        let parts = data.splitn(n, ' ').collect::<Vec<_>>();
        if parts.get(n - 1) != Some(&path) {
            continue;
        }
        match parts[0].as_bytes().get(usize::from(!staged)) {
            None | Some(b'.') => return Ok(vec![]),
            Some(b'R' | b'C') if prior.is_some() => {
                return Ok(vec![path.into(), prior.unwrap().into()]);
            }
            Some(b'A' | b'D') if staged => {
                for (a, b) in renames(root, true, &[]).await? {
                    if path == a || path == b {
                        return Ok(vec![a, b]);
                    }
                }
            }
            _ => (),
        }
        return Ok(vec![path.into()]);
    }
    Ok(vec![])
}

async fn comparison(
    root: &Path,
    data: &Value,
    scope: &str,
    context: Option<&str>,
) -> Result<Patch> {
    let base = param(data, "base");
    let (first, last) = if data.get("merge_base").is_some() || data.get("head").is_some() {
        commits(data, "merge_base")?
    } else if scope == "branch" {
        git::comparison(root, base).await?
    } else {
        let topic = param(data, "topic");
        ensure!(base != topic, "Choose different base and topic branches.");
        let a = git::branch(root, base, "base").await?;
        let b = git::branch(root, topic, "topic").await?;
        (git::branch_point(root, &a, &b).await?, b)
    };
    let mut result = patch(
        root,
        false,
        context,
        &[
            &format!("{first}^{{commit}}"),
            &format!("{last}^{{commit}}"),
        ],
        &[],
        false,
    )
    .await?;
    if !result.text.is_empty() {
        result.source = Some(Source::Commits(root.into(), first.clone(), last.clone()))
    }
    result.pinned = Some((first, last));
    Ok(result)
}

pub(super) async fn read(state: &Path, data: &Value, paths: &[String]) -> Result<Patch> {
    let address = (
        rex::target("session", data["session"].as_str())?,
        rex::target("block", data["block"].as_str())?,
    );
    let moved = "The terminal moved to a different checkout. Open Git again to read its changes.";
    let cwd = location(state, &address, false).await?.context(moved)?;
    let expected = param(data, "root");
    ensure!(
        Path::new(expected).is_absolute()
            && expected.chars().count() <= 4096
            && !expected.contains('\0'),
        "Choose the checkout you want to compare."
    );
    let [root, _, _] = git::paths(&cwd).await?.context(moved)?;
    let root = &root.canonicalize()?;
    ensure!(
        Path::new(expected).canonicalize().is_ok_and(|p| p == *root),
        "{moved}"
    );
    let context = data["context"]
        .as_str()
        .map(|s| {
            ensure!(
                s.len() <= 2
                    && s.bytes().all(|c| c.is_ascii_digit())
                    && s.parse::<u8>().is_ok_and(|n| n <= 80),
                "Choose 0 to 80 unchanged lines of Git context."
            );
            Ok::<_, anyhow::Error>(format!("--unified={}", s.parse::<u8>()?))
        })
        .transpose()?;
    let context = context.as_deref();
    let scope = param(data, "scope");
    match scope {
        "branch" | "branch-pair" => return comparison(root, data, scope, context).await,
        "staged" | "unstaged" => {
            return patch(root, scope == "staged", context, &[], &[], true).await;
        }
        "staged-file" | "unstaged-file" | "committed-file" | "staged-files" | "unstaged-files"
        | "committed-files" | "untracked-files" | "untracked" | "conflict" => (),
        _ => bail!("Choose staged, unstaged, committed branch changes, or a file to review."),
    }
    let report = scope.ends_with("-files");
    let path = param(data, "path");
    let paths = if report {
        let unique: BTreeSet<_> = paths.iter().map(String::as_str).collect();
        ensure!(
            (2..=16).contains(&paths.len()) && unique.len() == paths.len(),
            "Choose 2 to 16 distinct report files."
        );
        unique.into_iter().collect::<Vec<_>>()
    } else {
        vec![path]
    };
    for name in &paths {
        relative(name)?;
        ensure!(
            !report || (name.len() <= 1024 && !name.chars().any(char::is_control)),
            "Choose shorter file paths without control characters."
        );
    }
    if scope.starts_with("untracked") {
        return Ok(Patch::plain(
            tokio::time::timeout(Duration::from_secs(8), untracked(root, &paths, report)).await??,
        ));
    }
    if scope == "conflict" {
        return Ok(Patch::plain(
            conflict(root, path, param(data, "side"), context).await?,
        ));
    }
    let staged = scope.starts_with("staged");
    let fixed = scope.starts_with("committed");
    let mut revisions = vec![];
    let mut source = None;
    if fixed {
        let (base, head) = commits(data, "base")?;
        revisions.extend([format!("{base}^{{commit}}"), format!("{head}^{{commit}}")]);
        source = Some(Source::Commits(root.clone(), base, head));
    }
    let revisions = revisions.iter().map(String::as_str).collect::<Vec<_>>();
    let files = if fixed || report {
        selected(root, &paths, staged, &revisions).await?
    } else {
        tracked(root, path, data["original"].as_str(), staged).await?
    };
    if files.is_empty() {
        return Ok(Patch::plain(String::new()));
    }
    let names = files.iter().map(String::as_str).collect::<Vec<_>>();
    let mut result = patch(root, staged, context, &revisions, &names, !fixed).await?;
    if fixed && !result.text.is_empty() {
        result.source = source;
    }
    Ok(result)
}
