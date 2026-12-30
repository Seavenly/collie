//! Prepare an inbox-only commit in a disposable index. Hold a Git reference
//! transaction across the two-tree index merge so a branch switch cannot
//! redirect the update. No checkout-wide reset is used in the user's tree.
use crate::{git, host, notes, provider};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    runtime::Handle,
    time::timeout,
};

const INBOX: &str = "wiki/inbox.md";
const CHANGED: &str = "The notes branch changed. Refresh Today and try again.";
const REPO: &str = "The notes repository changed. Refresh Today and try again.";
const LOCK: &str = "The notes branch changed or could not be locked.";
const FAILED: &str = "Git could not save the inbox. Check the notes checkout and Git identity.";

#[derive(Debug)]
pub(super) struct Branch {
    pub name: String,
    pub parent: String,
    pub repository: [u64; 2],
    pub scope: String,
    /// The key this branch had before it left out the device number, which
    /// changes across a macOS restart.
    legacy: String,
}

pub(super) struct Plan {
    pub branch: String,
    pub parent: String,
    pub oid: String,
    pub repository: Option<[u64; 2]>,
}

fn command(root: &Path, args: &[&str]) -> Result<Command> {
    let mut cmd = git::command(root)?;
    cmd.arg("--no-replace-objects").args(args);
    Ok(cmd)
}

fn run(
    root: &Path,
    args: &[&str],
    index: Option<&Path>,
    data: Option<&[u8]>,
    allow_one: bool,
) -> Result<(bool, String)> {
    let mut cmd = command(root, args)?;
    if let Some(path) = index {
        cmd.env("GIT_INDEX_FILE", path);
    }
    let mut child = cmd
        .stdin(if data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()?;
    let mut group = provider::Group::new(&child);
    let task = async {
        let mut out = Vec::new();
        let mut stdout = child
            .stdout
            .take()
            .context(FAILED)?
            .take(2 * 1024 * 1024 + 1);
        let input = async {
            if let Some(bytes) = data {
                child.stdin.take().unwrap().write_all(bytes).await?;
            }
            Ok::<_, std::io::Error>(())
        };
        tokio::try_join!(input, stdout.read_to_end(&mut out))?;
        ensure!(
            out.len() <= 2 * 1024 * 1024,
            "Git output exceeded the notes limit."
        );
        let result = child.wait().await?;
        group.finished();
        ensure!(
            result.success() || (allow_one && result.code() == Some(1)),
            FAILED
        );
        Ok((
            result.success(),
            String::from_utf8(out)?.trim_end_matches('\n').to_owned(),
        ))
    };
    Handle::current()
        .block_on(async { timeout(Duration::from_secs(4), task).await })
        .context("Git took too long in the notes checkout.")?
}

fn read(root: &Path, args: &[&str]) -> Result<String> {
    Ok(run(root, args, None, None, false)?.1)
}
fn test(root: &Path, args: &[&str]) -> Result<bool> {
    Ok(run(root, args, None, None, true)?.0)
}

fn repository(root: &Path) -> Result<[u64; 2]> {
    let path = read(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let meta = std::fs::metadata(path)?;
    Ok([meta.dev(), meta.ino()])
}
fn require_repository(root: &Path, expected: Option<[u64; 2]>) -> Result<()> {
    if let Some(expected) = expected {
        ensure!(git::same_inode(expected, repository(root)?), REPO);
    }
    Ok(())
}
fn checkout(root: &Path) -> Result<(String, String)> {
    let error = "The notes checkout needs a Git branch with an existing commit.";
    let top = read(root, &["rev-parse", "--show-toplevel"]).context(error)?;
    let branch = read(root, &["symbolic-ref", "-q", "HEAD"]).context(error)?;
    let parent = read(root, &["rev-parse", "--verify", "HEAD"]).context(error)?;
    ensure!(
        Path::new(&top).canonicalize()? == root
            && branch.starts_with("refs/heads/")
            && git::revision(&parent),
        "Use the root of a Git branch as the notes directory."
    );
    Ok((branch, parent))
}

impl Branch {
    pub fn current(root: &Path, scope: &str) -> Result<Self> {
        let (name, parent) = checkout(root)?;
        let repository = repository(root)?;
        let legacy = host::legacy_digest(&json!([scope, repository[0], repository[1], name]))?;
        let scope = host::legacy_digest(&json!([scope, {"inode": repository[1]}, name]))?;
        Ok(Self {
            name,
            parent,
            repository,
            scope,
            legacy,
        })
    }
    /// Move the day plans, actions and edits saved under this boot's older
    /// key to the key that survives a restart. Rows already under the new
    /// key win.
    pub fn adopt(&self, db: &rusqlite::Connection) -> Result<()> {
        for table in ["today_days", "today_actions", "today_note_edits"] {
            db.execute(
                &format!("UPDATE OR IGNORE {table} SET root=?1 WHERE root=?2"),
                [&self.scope, &self.legacy],
            )?;
        }
        Ok(())
    }
    pub fn revision(&self, body: Option<&str>, brief: &[Value]) -> Option<String> {
        let body = body.filter(|s| !s.contains('\0'))?;
        let mut hash = Sha256::new();
        hash.update(&self.scope);
        hash.update([0]);
        hash.update(body.as_bytes());
        hash.update([0]);
        hash.update(host::shape(&Value::Array(brief.to_vec())).as_bytes());
        Some(format!("{:x}", hash.finalize()))
    }
    pub fn check_undo(&self, root: &Path, oid: &str, original: Option<&str>) -> Result<()> {
        ensure!(
            git::revision(oid),
            "The original inbox commit could not be verified."
        );
        if let Some(name) = original {
            ensure!(
                name == self.name,
                "Switch back to {} to undo this inbox save.",
                name.trim_start_matches("refs/heads/")
            );
        } else {
            let log = read(
                root,
                &[
                    "reflog",
                    "show",
                    "-n",
                    "2000",
                    "--format=%H%x00%gs",
                    &self.name,
                ],
            )?;
            ensure!(
                ["Collie", "Rune"].iter().any(|name| log
                    .lines()
                    .any(|s| s == format!("{oid}\0inbox: {name} Today"))),
                "Switch back to the notes branch where this inbox change was saved."
            );
        }
        ensure!(
            test(root, &["merge-base", "--is-ancestor", oid, &self.parent])?,
            "The original inbox commit is no longer in this branch."
        );
        Ok(())
    }
    pub fn prepare(
        &self,
        root: &Path,
        original: &str,
        updated: &str,
        subject: &str,
    ) -> Result<Plan> {
        require_repository(root, Some(self.repository))?;
        ensure!(
            checkout(root)? == (self.name.clone(), self.parent.clone()),
            CHANGED
        );
        require_clean(root)?;
        let listing = read(root, &["ls-tree", &self.parent, "--", INBOX])?;
        let fields = listing.split_whitespace().collect::<Vec<_>>();
        ensure!(
            fields.len() == 4
                && matches!(fields[0], "100644" | "100755")
                && fields[1] == "blob"
                && fields[3] == INBOX,
            "Track wiki/inbox.md as a regular file before saving inbox commits."
        );
        let hash = |s: &str, write: bool| -> Result<String> {
            let mut args = vec!["hash-object", "--stdin", "--path=wiki/inbox.md"];
            if write {
                args.push("-w");
            }
            Ok(run(root, &args, None, Some(s.as_bytes()), false)?.1)
        };
        ensure!(
            hash(original, false)? == fields[2],
            "The inbox changed. Refresh Today and try again."
        );
        let blob = hash(updated, true)?;
        ensure!(
            blob != fields[2] && git::revision(&blob),
            "The inbox change did not produce a new Git version."
        );
        let scratch = tempfile::Builder::new()
            .prefix("collie-inbox-index-")
            .tempdir()?;
        let index = scratch.path().join("index");
        let stage = |args: &[&str]| run(root, args, Some(&index), None, false);
        stage(&["read-tree", &self.parent])?;
        stage(&[
            "update-index",
            "--cacheinfo",
            &format!("{},{blob},{INBOX}", fields[0]),
        ])?;
        let tree = stage(&["write-tree"])?.1;
        let message = hooks(root, &self.parent, &tree, subject, scratch.path())?;
        let signed = run(
            root,
            &["config", "--type=bool", "--get", "commit.gpgsign"],
            None,
            None,
            true,
        )?
        .1 == "true";
        let mut args = vec!["commit-tree", &tree, "-p", &self.parent];
        if signed {
            args.push("-S");
        }
        args.extend(["-F", "-"]);
        let oid = run(root, &args, None, Some(message.as_bytes()), false)?.1;
        ensure!(git::revision(&oid), "Git did not return the inbox commit.");
        Ok(Plan {
            branch: self.name.clone(),
            parent: self.parent.clone(),
            oid,
            repository: Some(self.repository),
        })
    }
}

fn status(root: &Path, only_inbox: bool) -> Result<String> {
    let mut args = vec![
        "status",
        "--porcelain=v1",
        "--untracked-files=normal",
        "--ignore-submodules=none",
        "--",
    ];
    if only_inbox {
        args.push(INBOX);
    }
    read(root, &args).context("The notes checkout status could not be read.")
}
fn require_clean(root: &Path) -> Result<()> {
    ensure!(
        status(root, true)?.is_empty(),
        "wiki/inbox.md has uncommitted changes."
    );
    for name in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
    ] {
        let path = read(
            root,
            &["rev-parse", "--path-format=absolute", "--git-path", name],
        )?;
        ensure!(
            !Path::new(&path).try_exists()?,
            "Finish the Git operation in the notes checkout before saving."
        );
    }
    Ok(())
}

fn hooks(root: &Path, parent: &str, tree: &str, subject: &str, scratch: &Path) -> Result<String> {
    let hooks = PathBuf::from(read(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
    )?);
    let names = ["pre-commit", "prepare-commit-msg", "commit-msg"];
    let enabled = names
        .into_iter()
        .filter(|name| {
            let path = hooks.join(name);
            path.is_file() && rustix::fs::access(&path, rustix::fs::Access::EXEC_OK).is_ok()
        })
        .collect::<Vec<_>>();
    let text = format!("{subject}\n");
    if enabled.is_empty() {
        return Ok(text);
    }
    let path = scratch.join("candidate");
    let target = path.to_str().context(FAILED)?;
    let message = scratch.join("commit-message");
    std::fs::write(&message, text)?;
    read(
        root,
        &[
            "worktree",
            "add",
            "--detach",
            "--no-checkout",
            target,
            parent,
        ],
    )?;
    let check = || -> Result<String> {
        read(&path, &["read-tree", "--reset", "-u", tree])?;
        let deadline = Instant::now() + Duration::from_secs(8);
        for name in enabled {
            let mut cmd = command(
                &path,
                &[
                    "-c",
                    &format!("core.hooksPath={}", hooks.display()),
                    "hook",
                    "run",
                    name,
                ],
            )?;
            if name != "pre-commit" {
                cmd.arg("--").arg(&message);
            }
            if name == "prepare-commit-msg" {
                cmd.arg("message");
            }
            cmd.env("GIT_EDITOR", ":");
            let limit = deadline.saturating_duration_since(Instant::now());
            Handle::current()
                .block_on(run_hook(cmd, limit))
                .map_err(|e| anyhow::anyhow!("Git {name} hook stopped the inbox update. {e}"))?;
        }
        ensure!(
            read(&path, &["write-tree"])? == tree
                && test(&path, &["diff", "--quiet", "--no-ext-diff", "--", INBOX])?,
            "A Git hook changed the candidate inbox files. Make the change in the notes checkout."
        );
        notes::read(&message, 1024 * 1024)
            .context("A Git hook produced an invalid inbox commit message.")
    };
    let result = check();
    read(root, &["worktree", "remove", "--force", target])?;
    result
}

async fn run_hook(mut command: Command, limit: Duration) -> Result<()> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()?;
    let mut group = provider::Group::new(&child);
    timeout(limit, async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut stdout = child.stdout.take().unwrap().take(1024 * 1024 + 1);
        let mut stderr = child.stderr.take().unwrap().take(1024 * 1024 + 1);
        tokio::try_join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err))?;
        ensure!(
            out.len() + err.len() <= 1024 * 1024,
            "Git hook output too large."
        );
        let status = child.wait().await?;
        group.finished();
        if !status.success() {
            let msg = String::from_utf8_lossy(if err.is_empty() { &out } else { &err });
            anyhow::bail!("{}", crate::notes::inbox::line(&msg, 512));
        }
        Ok(())
    })
    .await
    .context("Git hook timed out.")?
}

enum Operation {
    Publish,
    Finish,
    Rollback,
}

impl Plan {
    fn valid(&self, root: &Path) -> Result<()> {
        ensure!(
            git::revision(&self.parent)
                && git::revision(&self.oid)
                && self.branch.starts_with("refs/heads/"),
            "Invalid pending inbox save."
        );
        require_repository(root, self.repository)
    }
    fn check(&self, root: &Path) -> Result<bool> {
        let (name, parent) = checkout(root)?;
        Ok(name == self.branch && parent == self.parent)
    }
    fn staged(&self, root: &Path) -> Result<bool> {
        Ok(status(root, true)? == format!("M  {INBOX}")
            && test(
                root,
                &[
                    "diff",
                    "--cached",
                    "--quiet",
                    "--no-ext-diff",
                    &self.oid,
                    "--",
                    INBOX,
                ],
            )?
            && test(root, &["diff", "--quiet", "--no-ext-diff", "--", INBOX])?)
    }
    pub fn recover(&self, root: &Path, rollback: bool) -> Result<bool> {
        self.valid(root)?;
        // A damaged journal must never apply changes outside the inbox.
        let parent = read(root, &["show", "-s", "--format=%P", &self.oid])?;
        let changed = read(
            root,
            &[
                "diff-tree",
                "--no-renames",
                "--name-status",
                "-r",
                &self.parent,
                &self.oid,
            ],
        )?;
        ensure!(
            parent == self.parent && changed == format!("M\t{INBOX}"),
            "Invalid pending inbox commit."
        );
        if test(root, &["show-ref", "--verify", "--quiet", &self.branch])?
            && test(
                root,
                &["merge-base", "--is-ancestor", &self.oid, &self.branch],
            )?
        {
            return Ok(true);
        }
        let original = self.check(root).unwrap_or(false);
        if original && self.staged(root)? {
            if !rollback {
                self.apply(root, Operation::Finish)?;
                return Ok(true);
            }
            self.apply(root, Operation::Rollback)?;
        }
        ensure!(
            status(root, original)?.is_empty(),
            "An interrupted inbox save needs the original staged change or a clean notes checkout."
        );
        Ok(false)
    }
    pub fn publish(&self, root: &Path) -> Result<()> {
        self.apply(root, Operation::Publish)
    }

    fn apply(&self, root: &Path, operation: Operation) -> Result<()> {
        self.valid(root)?;
        let destination = if matches!(operation, Operation::Rollback) {
            &self.parent
        } else {
            &self.oid
        };
        let mut child = command(
            root,
            &["update-ref", "-m", "inbox: Collie Today", "--stdin"],
        )?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()?;
        let mut group = provider::Group::new(&child);
        let handle = Handle::current();
        let mut send = |input: &str, expected: &str| -> Result<()> {
            handle.block_on(async {
                timeout(Duration::from_secs(4), async {
                    let mut reply = vec![0; expected.len()];
                    child
                        .stdin
                        .as_mut()
                        .context(LOCK)?
                        .write_all(input.as_bytes())
                        .await
                        .context(LOCK)?;
                    child
                        .stdout
                        .as_mut()
                        .context(LOCK)?
                        .read_exact(&mut reply)
                        .await
                        .context(LOCK)?;
                    ensure!(reply == expected.as_bytes(), LOCK);
                    Ok(())
                })
                .await
                .context(LOCK)?
            })
        };
        let mut update = || -> Result<()> {
            send(
                &format!(
                    "start\nupdate HEAD {destination} {}\nprepare\n",
                    self.parent
                ),
                "start: ok\nprepare: ok\n",
            )?;
            self.valid(root)?;
            ensure!(self.check(root)?, CHANGED);
            // Read-only status uses --no-optional-locks. A file restored byte
            // for byte can still have stale stat data, which read-tree rejects.
            // With no paths, --refresh never stages working tree contents.
            if !matches!(operation, Operation::Finish) {
                read(root, &["update-index", "-q", "--refresh"])?;
            }
            if matches!(operation, Operation::Publish) {
                require_clean(root)?;
                read(root, &["read-tree", "-u", "-m", &self.parent, &self.oid])?;
            } else {
                ensure!(
                    self.staged(root)?,
                    "The pending notes update no longer matches the checkout."
                );
                if matches!(operation, Operation::Rollback) {
                    read(root, &["read-tree", "-u", "-m", &self.oid, &self.parent])?;
                    return Ok(());
                }
            }
            send("commit\n", "commit: ok\n")
        };
        let result = update();
        // EOF aborts an uncommitted transaction, including the lock-only
        // transaction that protected a rollback.
        drop(child.stdin.take());
        if let Ok(Ok(_)) =
            handle.block_on(async { timeout(Duration::from_secs(2), child.wait()).await })
        {
            group.finished();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{RENUMBERED, blocking, recreate, repository};

    #[test]
    fn a_pending_notes_write_survives_a_restart_that_renumbers_the_disk() {
        blocking(|| {
            let (_dir, main) = repository();
            let [device, inode] = super::repository(&main).unwrap();
            require_repository(&main, Some([device + RENUMBERED, inode])).unwrap();
            recreate(&main);
            assert!(require_repository(&main, Some([device, inode])).is_err());
        });
    }

    #[test]
    fn todays_plan_and_actions_move_to_the_key_that_survives_a_restart() {
        blocking(|| {
            let (_dir, main) = repository();
            let branch = Branch::current(&main, "scope").unwrap();
            let db = rusqlite::Connection::open_in_memory().unwrap();
            db.execute_batch(
                "CREATE TABLE today_days(root TEXT, day TEXT, slots TEXT, cap INTEGER, PRIMARY KEY(root, day));
                 CREATE TABLE today_actions(root TEXT, day TEXT, item TEXT, action TEXT, title TEXT,
                    snooze TEXT, token TEXT, at INTEGER, PRIMARY KEY(root, day, item));
                 CREATE TABLE today_note_edits(root TEXT, token TEXT, oid TEXT, edit TEXT, PRIMARY KEY(root, token));",
            )
            .unwrap();
            let legacy = &branch.legacy;
            db.execute("INSERT INTO today_days VALUES(?,'d','[]',3)", [legacy])
                .unwrap();
            db.execute(
                "INSERT INTO today_actions VALUES(?,'d','i','done','t',NULL,'k',1)",
                [legacy],
            )
            .unwrap();
            db.execute(
                "INSERT INTO today_note_edits VALUES(?,'k','o','{}')",
                [legacy],
            )
            .unwrap();
            branch.adopt(&db).unwrap();
            for table in ["today_days", "today_actions", "today_note_edits"] {
                let root: String = db
                    .query_row(&format!("SELECT root FROM {table}"), [], |r| r.get(0))
                    .unwrap();
                assert_eq!(root, branch.scope, "{table}");
            }
            assert_ne!(branch.scope, branch.legacy);
        });
    }
}
