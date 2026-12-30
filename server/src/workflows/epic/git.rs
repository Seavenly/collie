//! All tree assembly uses immutable commit IDs. Working copies for research
//! and verification are detached from the user's index and branch.
use super::*;
use crate::{git::command, provider};
use std::os::unix::fs::MetadataExt;

pub(super) fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = command(cwd)?;
    cmd.arg("--no-replace-objects")
        .args(args)
        .env("GIT_LITERAL_PATHSPECS", "1");
    let bytes = service(provider::output(cmd, 4 * 1024 * 1024, 90, false))
        .with_context(|| format!("git {} failed in {}", args[0], cwd.display()))?;
    Ok(String::from_utf8(bytes)?.trim_end_matches('\n').to_owned())
}

pub(super) fn repository(path: &str) -> Result<PathBuf> {
    ensure!(
        Path::new(path).is_absolute(),
        "Select an absolute repository path on this host"
    );
    Ok(fs::canonicalize(git(
        Path::new(path),
        &["rev-parse", "--show-toplevel"],
    )?)?)
}

pub(super) fn validate_branch(repo: &Path, name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 240
            && !name.starts_with('-')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b)),
        "Invalid branch"
    );
    ensure!(
        git(repo, &["check-ref-format", "--branch", name])? == name,
        "Invalid branch"
    );
    Ok(())
}

pub(super) fn sha(repo: &Path, refname: &str) -> Result<String> {
    let rev = git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{refname}^{{commit}}"),
        ],
    )?;
    ensure!(crate::git::revision(&rev), "Invalid commit");
    Ok(rev)
}

pub(super) fn ancestor(repo: &Path, first: &str, second: &str) -> bool {
    crate::git::revision(first)
        && crate::git::revision(second)
        && git(repo, &["merge-base", first, second]).is_ok_and(|rev| rev == first)
}

fn identity(repo: &Path) -> Result<V> {
    let common = git(
        repo,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let meta = fs::metadata(common)?;
    let remote = git(repo, &["remote"])?.lines().any(|s| s == "origin");
    let urls = if remote {
        let fetch = git(repo, &["remote", "get-url", "--all", "origin"])?;
        let push = git(repo, &["remote", "get-url", "--push", "--all", "origin"])?;
        ensure!(
            fetch.lines().count() == 1 && push == fetch,
            "Epic delivery requires a single consistent origin"
        );
        Some(hash(&json!(fetch)))
    } else {
        None
    };
    Ok(json!({"device":meta.dev(),"inode":meta.ino(),"origin":urls}))
}

/// The same repository and origin. The device number changes across a
/// macOS restart while the Git directory keeps its inode.
pub(super) fn same_repository(saved: &V, actual: &V) -> bool {
    saved["inode"] == actual["inode"] && saved["origin"] == actual["origin"]
}

pub(super) fn check_repo(run: &V) -> Result<()> {
    let path = text(run, "repo")?;
    ensure!(
        repository(path)? == Path::new(path)
            && same_repository(&run["identity"], &identity(Path::new(path))?),
        "Repository or origin changed. Check the epic."
    );
    Ok(())
}

pub(super) fn remote(repo: &Path, branch: &str) -> Result<Option<String>> {
    let name = format!("refs/heads/{branch}");
    let result = git(repo, &["ls-remote", "--heads", "origin", &name])?;
    if result.is_empty() {
        return Ok(None);
    }
    let (sha, actual) = result
        .split_once('\t')
        .context("Invalid remote branch response")?;
    ensure!(
        actual == name && crate::git::revision(sha),
        "Unexpected remote branch response"
    );
    Ok(Some(sha.to_owned()))
}

fn tip(repo: &Path, branch: &str, origin: bool, fetch: bool) -> Result<Option<String>> {
    if !origin {
        let name = format!("refs/heads/{branch}");
        let found = git(repo, &["for-each-ref", "--format=%(refname)", &name])?
            .lines()
            .any(|s| s == name);
        return if found {
            Ok(Some(sha(repo, &name)?))
        } else {
            Ok(None)
        };
    }
    let Some(head) = remote(repo, branch)? else {
        return Ok(None);
    };
    if fetch && sha(repo, &head).is_err() {
        git(
            repo,
            &[
                "fetch",
                "--no-tags",
                "--no-write-fetch-head",
                "origin",
                &format!("refs/heads/{branch}"),
            ],
        )?;
        ensure!(
            remote(repo, branch)?.as_ref() == Some(&head) && sha(repo, &head)? == head,
            "Branch moved. Refresh the epic."
        );
    }
    Ok(Some(head))
}

pub(super) fn observe(run: &mut V, fetch: bool) -> Result<()> {
    let path = PathBuf::from(text(run, "repo")?);
    let repo = &path;
    let identity = identity(repo)?;
    if run["identity"].is_object() {
        ensure!(
            same_repository(&run["identity"], &identity),
            "Repository or origin changed"
        );
    }
    let origin = identity["origin"].is_string();
    let target =
        tip(repo, text(run, "target")?, origin, fetch)?.context("Target branch not found")?;
    let branch = if run["target"] == run["branch"] {
        Some(target.clone())
    } else {
        tip(repo, text(run, "branch")?, origin, fetch)?
    };
    let behind = branch.as_ref().and_then(|base| {
        git(repo, &["rev-list", "--count", &format!("{base}..{target}")])
            .ok()?
            .parse::<u64>()
            .ok()
    });
    run["identity"] = identity;
    run["targetTip"] = target.into();
    run["tip"] = branch.into();
    run["behind"] = behind.into();
    Ok(())
}

pub(super) enum Merge {
    Clean(String),
    Conflict(String),
}

pub(super) fn merge(repo: &Path, base: &str, other: &str, title: &str) -> Result<Merge> {
    ensure!(
        crate::git::revision(base) && crate::git::revision(other),
        "Invalid merge revision"
    );
    if ancestor(repo, other, base) {
        return Ok(Merge::Clean(base.into()));
    }
    let mut cmd = command(repo)?;
    cmd.args([
        "--no-replace-objects",
        "merge-tree",
        "--write-tree",
        base,
        other,
    ]);
    let out = service(provider::bounded(cmd, 512 * 1024, 90, |code| {
        matches!(code, Some(0 | 1))
    }))?;
    let result = String::from_utf8(out)?;
    let mut lines = result.lines();
    let tree = lines.next().context("Missing merge tree")?;
    ensure!(crate::git::revision(tree), "Invalid merge tree");
    let conflicts = lines
        .filter_map(|line| line.rsplit_once('\t').map(|(_, path)| path))
        .take(10)
        .collect::<std::collections::BTreeSet<_>>();
    if result.lines().count() != 1 {
        return Ok(Merge::Conflict(
            conflicts.into_iter().collect::<Vec<_>>().join(", "),
        ));
    }
    let commit = git(
        repo,
        &["commit-tree", tree, "-p", base, "-p", other, "-m", title],
    )?;
    ensure!(crate::git::revision(&commit), "Invalid candidate commit");
    Ok(Merge::Clean(commit))
}

// A process crash bypasses Detached::drop. Only remove a clean detached
// worktree that still points at the exact commit encoded by this controller.
pub(super) fn clean_interrupted(root: &Path, run: &V) -> Result<()> {
    let repo = Path::new(text(run, "repo")?);
    for entry in fs::read_dir(store::dir(root, text(run, "id")?)?)? {
        let entry = entry?;
        let Some((token, base)) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.strip_prefix("candidate-"))
            .and_then(|s| s.rsplit_once('-'))
            .map(|(id, sha)| (id.to_owned(), sha.to_owned()))
        else {
            continue;
        };
        if !entry.file_type()?.is_dir()
            || uuid::Uuid::parse_str(&token).is_err()
            || !crate::git::revision(&base)
        {
            continue;
        }
        let path = entry.path();
        if let Some(wt) = path.to_str()
            && sha(&path, "HEAD").as_deref().ok() == Some(base.as_str())
            && git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]).is_ok_and(|r| r == "HEAD")
            && git(
                &path,
                &[
                    "status",
                    "--porcelain",
                    "--ignored",
                    "--untracked-files=all",
                ],
            )
            .is_ok_and(|s| s.is_empty())
        {
            let _ = git(repo, &["worktree", "remove", wt]);
        }
    }
    Ok(())
}

pub(super) struct Detached {
    pub(super) path: PathBuf,
    repo: PathBuf,
}

impl Detached {
    pub(super) fn new(root: &Path, run: &V, base: &str) -> Result<Self> {
        let path = store::dir(root, text(run, "id")?)?
            .join(format!("candidate-{}-{base}", uuid::Uuid::new_v4()));
        let repo = PathBuf::from(text(run, "repo")?);
        let name = path.to_str().context("Invalid worktree path")?;
        ensure!(crate::git::revision(base), "Invalid pinned base");
        git(&repo, &["worktree", "add", "--detach", name, base])?;
        Ok(Self { path, repo })
    }
}

impl Drop for Detached {
    fn drop(&mut self) {
        if let Some(path) = self.path.to_str() {
            // Do not erase edits in a checkout that turned out to be dirty.
            let _ = git(&self.repo, &["worktree", "remove", path]);
        }
    }
}

pub(super) fn github(run: &V, args: &[&str]) -> Result<V> {
    let bytes = service(provider::read(
        "gh",
        args,
        Some(Path::new(text(run, "repo")?)),
        512 * 1024,
        45,
        false,
    ))?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{RENUMBERED, recreate, repository};

    fn run(main: &Path) -> V {
        let mut identity = identity(main).unwrap();
        identity["device"] = json!(identity["device"].as_u64().unwrap() + RENUMBERED);
        json!({"repo": main, "identity": identity})
    }

    #[test]
    fn an_epic_repository_survives_a_restart_that_renumbers_the_disk() {
        let (_dir, main) = repository();
        check_repo(&run(&main)).unwrap();
    }

    #[test]
    fn an_epic_repository_is_refused_once_it_is_replaced() {
        let (_dir, main) = repository();
        let saved = run(&main);
        recreate(&main);
        assert!(check_repo(&saved).is_err());
    }
}
