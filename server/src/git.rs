//! Read Git metadata in the selected checkout, independent of the environment
//! of a hook launched inside a different repository.
use crate::{host, provider};
use anyhow::{Context, Result, ensure};
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tokio::process::Command;

pub(crate) fn command(directory: &Path) -> Result<Command> {
    let mut git = Command::new(host::executable("git").context("Git unavailable")?);
    git.current_dir(directory).args([
        "--no-pager",
        "--no-optional-locks",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.untrackedCache=false",
    ]);
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_PREFIX",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ] {
        git.env_remove(key);
    }
    git.env("LC_ALL", "C")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    Ok(git)
}

#[derive(Default)]
pub struct Checkout {
    pub root: Option<String>,
    pub main: Option<String>,
    pub identity: Option<String>,
    pub stamp: Option<String>,
    pub branch: Option<String>,
}

pub(crate) fn stamp(root: &Path, admin: &Path) -> Option<String> {
    let marker = root.join(".git").symlink_metadata().ok()?;
    let admin = admin.metadata().ok()?;
    if !marker.is_file() {
        return None;
    }
    let changed = marker.ctime() as i128 * 1_000_000_000 + marker.ctime_nsec() as i128;
    Some(format!(
        "{}:{}:{}:{}:{changed}",
        admin.dev(),
        admin.ino(),
        marker.dev(),
        marker.ino()
    ))
}

/// Whether a saved checkout identity or worktree stamp names the same files
/// as a fresh one. Compare only inode numbers and the change time: macOS
/// renumbers devices across a restart, and a moved device must not make a
/// conversation lose its folder.
pub(crate) fn same_files(saved: &str, actual: &str) -> bool {
    fn stable(key: &str) -> Option<Vec<&str>> {
        let fields: Vec<&str> = key.split(':').collect();
        match fields[..] {
            [_, ino] => Some(vec![ino]),
            [_, admin, _, marker, changed] => Some(vec![admin, marker, changed]),
            _ => None,
        }
    }
    saved == actual || stable(saved).is_some_and(|key| stable(actual) == Some(key))
}

/// Whether a saved worktree stamp still matches the checkout's current one.
pub(crate) fn same_stamp(saved: Option<&str>, actual: Option<&str>) -> bool {
    match (saved, actual) {
        (Some(saved), Some(actual)) => same_files(saved, actual),
        (saved, actual) => saved == actual,
    }
}

/// Whether a saved `[device, inode]` pair names the same file as a fresh
/// one, by the inode alone for the same reason as [`same_files`].
pub(crate) fn same_inode(saved: [u64; 2], actual: [u64; 2]) -> bool {
    saved[1] == actual[1]
}

fn field<'a>(record: &'a str, name: &str) -> Option<&'a str> {
    record.split('\0').find_map(|s| s.strip_prefix(name))
}

impl Checkout {
    pub async fn inspect(directory: &Path) -> Self {
        Self::read(directory).await.unwrap_or_default()
    }

    async fn read(directory: &Path) -> Result<Self> {
        let Some(fields) = paths(directory).await? else {
            // An empty root records a confirmed non-repository. A missing root
            // means discovery failed, so registration keeps existing metadata.

            return Ok(Self {
                root: Some(String::new()),
                ..Self::default()
            });
        };
        let root = fields[0].canonicalize()?;
        let exact = root.to_str().context("Invalid checkout path")?;
        let common = fields[2].metadata()?;
        let mut info = Self {
            root: Some(exact.into()),
            identity: Some(format!("{}:{}", common.dev(), common.ino())),
            ..Self::default()
        };
        if fields[1].canonicalize()? == fields[2].canonicalize()? {
            info.main = info.root.clone();
            return Ok(info);
        }
        info.stamp = stamp(&root, &fields[1]);
        let mut listing = command(&root)?;
        listing.args(["worktree", "list", "--porcelain", "-z"]);
        if let Ok(bytes) = provider::output(listing, 1024 * 1024, 3, false).await {
            let raw = String::from_utf8_lossy(&bytes);
            let mut records = raw.split("\0\0");
            let first = records.next().unwrap_or_default();
            if !first.split('\0').any(|v| v == "bare")
                && let Some(path) = field(first, "worktree ")
                && !path.contains('�')
                && Path::new(path).is_absolute()
                && Path::new(path).is_dir()
            {
                info.main = Path::new(path)
                    .canonicalize()
                    .ok()
                    .and_then(|p| p.into_os_string().into_string().ok());
            }
            if let Some(link) = records.find(|r| field(r, "worktree ") == Some(exact)) {
                info.branch = field(link, "branch refs/heads/").map(str::to_owned);
            }
        }
        Ok(info)
    }
}

// Keep the object IDs stable when refs change and ignore replacement refs.
async fn read(root: &Path, args: &[&str]) -> Result<String> {
    let mut git = command(root)?;
    git.arg("--no-replace-objects").args(args);
    Ok(String::from_utf8(
        provider::output(git, 64 * 1024, 3, true).await?,
    )?)
}
pub(crate) fn revision(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(crate) async fn branch(root: &Path, reference: &str, role: &str) -> Result<String> {
    ensure!(
        (reference.starts_with("refs/heads/") || reference.starts_with("refs/remotes/"))
            && reference.chars().count() <= 4096
            && !reference.contains('\0'),
        "Choose a local or remote-tracking {role} branch."
    );
    let base = read(root, &["show-ref", "--hash", "--verify", "--", reference]).await?;
    let base = base.trim();
    ensure!(
        revision(base),
        "The {role} branch is unavailable in this checkout."
    );

    Ok(base.to_owned())
}

pub(crate) async fn branch_point(root: &Path, base: &str, head: &str) -> Result<String> {
    let common = read(root, &["merge-base", "--all", base, head]).await?;
    ensure!(
        !common.is_empty(),
        "No shared history is available between these branches."
    );
    let common = common.trim_end();
    ensure!(
        revision(common),
        "Git found multiple possible branch points for this comparison."
    );

    Ok(common.to_owned())
}

pub(crate) async fn comparison(root: &Path, reference: &str) -> Result<(String, String)> {
    let base = branch(root, reference, "base").await?;
    let head = read(root, &["rev-parse", "--verify", "HEAD^{commit}"]).await?;
    let head = head.trim();
    ensure!(
        revision(head),
        "This checkout has no current commit to compare."
    );

    Ok((branch_point(root, &base, head).await?, head.to_owned()))
}

pub(crate) async fn pair(root: &Path, base: &str, topic: &str) -> Result<String> {
    ensure!(base != topic, "Choose different base and topic branches.");
    let first = branch(root, base, "base").await?;
    let last = branch(root, topic, "topic").await?;
    branch_point(root, &first, &last).await?;
    Ok(format!("{first}...{last}"))
}

pub(crate) async fn commit(root: &Path, reference: &str) -> Result<String> {
    ensure!(
        !reference.starts_with('-') && reference.chars().count() <= 500,
        "Invalid branch name in the review registry."
    );
    resolve(root, &format!("{reference}^{{commit}}")).await
}

pub(crate) async fn resolve(root: &Path, expression: &str) -> Result<String> {
    let value = read(
        root,
        &["rev-parse", "--verify", "--end-of-options", expression],
    )
    .await?;
    ensure!(
        revision(value.trim()),
        "The review registry omitted its base or head commit."
    );
    Ok(value.trim().to_owned())
}

pub(crate) async fn paths(directory: &Path) -> Result<Option<[PathBuf; 3]>> {
    let mut git = command(directory)?;
    git.args([
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--absolute-git-dir",
        "--git-common-dir",
    ]);
    let raw = String::from_utf8(provider::output(git, 16384, 2, true).await?)?;
    let fields: Vec<_> = raw
        .strip_suffix('\n')
        .unwrap_or(&raw)
        .split('\n')
        .map(PathBuf::from)
        .collect();

    Ok(if fields.iter().all(|p| p.is_absolute()) {
        fields.try_into().ok()
    } else {
        None
    })
}

impl Checkout {
    pub(crate) fn assign(&self, db: &rusqlite::Connection, agent: &str) -> Result<()> {
        if let Some(root) = self.root.as_ref().filter(|s| !s.is_empty()) {
            ensure!(
                !db.prepare(
                    "SELECT 1 FROM task_cleanups c,json_each(c.record,'$.protected_worktrees') root
                WHERE c.completed IS NULL AND root.value=?"
                )?
                .exists([root])?,
                "This worktree is finishing cleanup. Start the task again after it completes."
            );
        }
        if let Some(key) = &self.stamp {
            db.execute(
                "INSERT INTO task_worktree_assignments(stamp,agent,branch) VALUES(?,?,?)
                ON CONFLICT(stamp) DO UPDATE SET agent=excluded.agent,branch=excluded.branch",
                rusqlite::params![key, agent, self.branch],
            )?;
        }
        Ok(())
    }
}

pub(crate) async fn config(root: &Path, field: &str) -> Result<String> {
    let mut cmd = command(root)?;
    cmd.args(["config", "--get-all", field]);
    let bytes = provider::bounded(cmd, 8192, 2, |code| matches!(code, Some(0 | 1))).await?;
    let text = String::from_utf8(bytes)?;
    let value = text.strip_suffix('\n').unwrap_or(&text);
    ensure!(!value.contains('\n'), "Ambiguous tracking branch");
    Ok(value.into())
}

pub(crate) async fn remote(root: &Path, name: &str, push: bool) -> Option<String> {
    if !name
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"_./-".contains(&c))
    {
        return None;
    }
    let mut cmd = command(root).ok()?;
    cmd.args(["remote", "get-url"]);
    if push {
        cmd.arg("--push");
    }
    cmd.args(["--all", "--", name]);
    let bytes = provider::output(cmd, 8192, 2, false).await.ok()?;
    let text = std::str::from_utf8(&bytes).ok()?.strip_suffix('\n')?;
    if text.contains('\n') {
        return None;
    }
    crate::projects::checkout::github(text)
}

pub(crate) async fn push_remote(
    root: &Path,
    branch: &str,
    has_origin: bool,
) -> Option<(String, String)> {
    let mut push = String::new();
    for name in [
        format!("branch.{branch}.pushRemote"),
        "remote.pushDefault".to_owned(),
        format!("branch.{branch}.remote"),
    ] {
        push = config(root, &name).await.ok()?;
        if !push.is_empty() {
            break;
        }
    }
    if push.is_empty() || push == "." {
        push = if has_origin { "origin" } else { "upstream" }.into();
    }
    let repo = remote(root, &push, true).await?;
    Some((push, repo))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_identities_ignore_the_device_number() {
        assert!(same_files("16777232:3952707", "16777234:3952707"));
        assert!(!same_files("16777232:3952707", "16777232:3952708"));
        assert!(same_files("1:10:1:20:99", "3:10:3:20:99"));
        assert!(!same_files("1:10:1:20:99", "1:10:1:20:98"));
        assert!(!same_files("1:10", "1:10:1:20:99"));
        assert!(same_stamp(Some("1:10:1:20:99"), Some("4:10:4:20:99")));
        assert!(!same_stamp(Some("1:10:1:20:99"), None));
        assert!(same_stamp(None, None));
        assert!(same_inode([1, 10], [4, 10]));
        assert!(!same_inode([1, 10], [1, 11]));
    }
}
