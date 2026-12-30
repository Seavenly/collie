//! Evidence for a linked worktree. The same checks run during preview, on
//! confirmation and again after moving the worktree into a private directory.
use super::{history::identity, merge};
use crate::{
    diff::{self, run, status},
    git,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Checkout {
    pub root: PathBuf,
    pub admin: PathBuf,
    pub common: PathBuf,
    pub main: Option<PathBuf>,
    pub identity: Vec<[u64; 2]>,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub outside: Option<String>,
    pub merged: Option<merge::Pull>,
    pub reasons: Vec<String>,
}

pub(super) fn administrative(admin: &Path) -> Result<Vec<String>> {
    let mut reasons = Vec::new();
    for (names, message) in [
        (
            &["rebase-apply", "rebase-merge", "REBASE_HEAD"][..],
            "A Git patch apply or rebase is in progress.",
        ),
        (
            &["MERGE_HEAD", "MERGE_AUTOSTASH"],
            "A Git merge is in progress.",
        ),
        (
            &["CHERRY_PICK_HEAD", "REVERT_HEAD", "sequencer"],
            "A Git cherry-pick or revert is in progress.",
        ),
        (
            &["BISECT_START", "BISECT_LOG"],
            "A Git bisect is in progress.",
        ),
        (
            &["index.lock", "HEAD.lock"],
            "Git has a pending index or HEAD write.",
        ),
        (
            &["config.worktree.lock"],
            "Git has a pending worktree configuration write.",
        ),
    ] {
        for name in names {
            match admin.join(name).symlink_metadata() {
                Ok(_) => {
                    reasons.push(message.to_owned());
                    break;
                }
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
    }
    match admin.join("config.worktree").symlink_metadata() {
        Ok(info) if !info.is_file() || info.len() != 0 => {
            reasons.push("Worktree-local Git configuration would be lost.".into())
        }
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
        _ => (),
    }
    Ok(reasons)
}

async fn private_history(root: &Path, main: &Path) -> Result<Option<&'static str>> {
    let refs = run(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/worktree",
            "refs/rewritten",
            "refs/bisect",
        ],
        16384,
        3,
    )
    .await?;
    if !refs.trim().is_empty() {
        return Ok(Some("Worktree-local Git references would be lost."));
    }
    let log = run(root, &["reflog", "show", "--format=%H", "HEAD"], 65536, 3).await?;
    let tips = log.lines().collect::<BTreeSet<_>>();
    ensure!(tips.iter().all(|s| git::revision(s)), "Invalid reflog");
    if !tips.is_empty() {
        let mut args = vec!["rev-list", "--single-worktree", "--max-count=1"];
        args.extend(tips);
        args.extend(["--not", "--all", "--reflog"]);
        if !run(main, &args, 1024, 4).await?.trim().is_empty() {
            return Ok(Some(
                "Its HEAD reflog is the only recorded history for local commits.",
            ));
        }
    }
    Ok(None)
}

async fn primary(list: &str, root: &Path, common: &Path) -> Option<PathBuf> {
    let first = status::records(list).next()?;
    let path = Path::new(first.get("worktree")?);
    if first.contains_key("bare") || !path.is_absolute() || path.to_str()?.contains('�') {
        return None;
    }
    let path = path.canonicalize().ok()?;
    if path == root {
        return None;
    }
    let [top, admin, shared] = git::paths(&path).await.ok()??;
    (top.canonicalize().ok()? == path
        && admin.canonicalize().ok()? == common
        && shared.canonicalize().ok()? == common)
        .then_some(path)
}

impl Checkout {
    pub fn stamp(&self) -> Option<String> {
        git::stamp(&self.root, &self.admin)
    }
    pub async fn inspect(
        directory: &Path,
        pulls: &[String],
        prior: Option<&merge::Pull>,
    ) -> Result<Option<Self>> {
        let Some([root, admin, common]) = git::paths(directory).await? else {
            return Ok(None);
        };
        let (root, admin, common) = (
            root.canonicalize()?,
            admin.canonicalize()?,
            common.canonicalize()?,
        );
        if admin == common {
            return Ok(None);
        }
        let mut reasons = administrative(&admin)?;
        let list = run(
            &root,
            &["worktree", "list", "--porcelain", "-z"],
            1024 * 1024,
            3,
        )
        .await?;
        let main = primary(&list, &root, &common).await;
        if main.is_none() {
            reasons.push("Its main checkout could not be verified.".into());
        }
        let entry = status::records(&list).skip(1).find(|e| {
            !e.contains_key("bare")
                && !e.contains_key("prunable")
                && e.get("worktree").copied() == root.to_str()
        });
        match entry {
            None => reasons.push("Git did not verify the linked worktree registration.".into()),
            Some(e) if e.contains_key("locked") => {
                reasons.push("Git has locked this worktree.".into())
            }
            _ => (),
        }
        let mut identity = vec![identity(&root)?, identity(&admin)?, identity(&common)?];
        if let Some(main) = &main {
            identity.push(super::history::identity(main)?);
        }
        let mut item = Self {
            root,
            admin,
            common,
            main,
            identity,
            branch: None,
            head: None,
            outside: None,
            merged: None,
            reasons,
        };
        if item.status(&list).await.is_err() {
            item.reasons
                .push("Git could not verify the working tree and branch history.".into());
        }
        if let Some(main) = &item.main
            && item.reasons.is_empty()
        {
            match private_history(&item.root, main).await {
                Ok(None) => (),
                Ok(Some(reason)) => item.reasons.push(reason.into()),
                Err(_) => item
                    .reasons
                    .push("Git could not verify the worktree's private history.".into()),
            }
        }
        if let (Some(reference), Some(branch), Some(head)) =
            (&item.outside, &item.branch, &item.head)
        {
            let base = reference
                .strip_prefix("refs/remotes/origin/")
                .or_else(|| reference.strip_prefix("refs/heads/"))
                .unwrap_or(reference);
            if item.reasons.is_empty() {
                item.merged =
                    merge::evidence(&item.root, branch, head, reference, base, pulls, prior).await;
            }
            if item.merged.is_none() {
                item.reasons
                    .push(format!("{branch} is outside {base} in local Git history."));
            }
        }
        Ok(Some(item))
    }

    async fn status(&mut self, list: &str) -> Result<()> {
        let raw = run(
            &self.root,
            &[
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--no-renames",
                "--untracked-files=all",
                "--ignore-submodules=none",
                "--ignored=matching",
            ],
            diff::STATUS,
            4,
        )
        .await?;
        let repo = status::parse(&raw, "")?;
        self.branch = repo["branch"].as_str().map(str::to_owned);
        self.head = repo["revision"].as_str().map(str::to_owned);
        let count = repo["total"].as_u64().context("Missing status")?;
        if count > 0 {
            self.reasons.push(format!(
                "{count} uncommitted {}.",
                if count == 1 { "change" } else { "changes" }
            ));
        }
        let ignored = raw.split('\0').filter(|s| s.starts_with("! ")).count();
        if ignored > 0 {
            self.reasons.push(format!(
                "{ignored} ignored {} would be lost.",
                if ignored == 1 { "entry" } else { "entries" }
            ));
        }
        let flags = run(&self.root, &["ls-files", "-v", "-z"], diff::STATUS, 4).await?;
        if flags.split('\0').any(|line| {
            line.as_bytes()
                .first()
                .is_some_and(|b| *b == b'S' || b.is_ascii_lowercase())
        }) {
            self.reasons
                .push("The index hides changes to one or more tracked files.".into());
        }
        if repo["detached"] == true {
            self.reasons.push("Detached HEAD.".into());
        } else if self.branch.is_none() || self.head.is_none() {
            self.reasons
                .push("The branch and its commit could not be verified.".into());
        } else {
            let refs = status::branches(&self.root, &repo).await?;
            let check = status::assess(&self.root, list, &repo, &refs["default"]).await?;
            match check["merged"].as_bool() {
                Some(true) => (),
                Some(false) => {
                    self.outside = Some(
                        check["base"]
                            .as_str()
                            .context("Missing default branch")?
                            .into(),
                    )
                }
                None => self
                    .reasons
                    .push("Git could not verify ancestry in the default branch.".into()),
            }
        }
        Ok(())
    }

    pub async fn unchanged(&self, stamp: Option<&str>, message: &'static str) -> Result<()> {
        let current = Self::inspect(&self.root, &[], self.merged.as_ref())
            .await
            .context(message)?;
        ensure!(
            self.reasons.is_empty()
                && current.as_ref() == Some(self)
                && stamp.is_none_or(|s| git::same_stamp(Some(s), self.stamp().as_deref())),
            "{message}"
        );
        Ok(())
    }
}
