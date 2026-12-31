//! Short-lived snapshot in a private directory. No checkout from a user's
//! working tree. The provider only receives selected, bounded object contents.
use super::*;
use std::collections::BTreeSet;
use tokio::process::Command;

pub(super) struct Checkout {
    dir: tempfile::TempDir,
    pub head: String,
    base: String,
}

async fn git(dir: &Path, args: &[&str], limit: u64) -> Result<Vec<u8>> {
    let mut child = Command::new(host::executable("git").context("Git unavailable")?);
    child.current_dir(dir).env_clear();
    for key in [
        "HOME",
        "PATH",
        "LANG",
        "GH_CONFIG_DIR",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "XDG_CONFIG_HOME",
        "TMPDIR",
        "HTTPS_PROXY",
        "NO_PROXY",
        "SSL_CERT_FILE",
    ] {
        if let Some(value) = std::env::var_os(key) {
            child.env(key, value);
        }
    }
    child
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .args([
            "--literal-pathspecs",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "credential.helper=!gh auth git-credential",
        ])
        .args(args);
    provider::output(child, limit, 75, false).await
}

impl Checkout {
    pub(super) async fn fetch(repo: &str, base: &str, head: &str, replay: bool) -> Result<Self> {
        let dir = tempfile::Builder::new().prefix("flock-review-").tempdir()?;
        let here = dir.path();
        git(here, &["init", "--quiet", "--template=", "."], 2048).await?;
        let remote = format!("https://github.com/{repo}.git");
        git(
            here,
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                if replay { "--depth=1" } else { "--depth=50" },
                &remote,
                base,
                head,
            ],
            4096,
        )
        .await?;
        git(
            here,
            &[
                "checkout",
                "--quiet",
                "--no-recurse-submodules",
                "--detach",
                head,
            ],
            4096,
        )
        .await?;
        let actual = git(here, &["rev-parse", "HEAD"], 128).await?;
        ensure!(
            std::str::from_utf8(&actual)?.trim() == head,
            "Checkout did not match the approved head"
        );
        git(
            here,
            &["cat-file", "-e", &format!("{base}^{{commit}}")],
            128,
        )
        .await?;
        Ok(Self {
            dir,
            base: base.into(),
            head: head.into(),
        })
    }

    /// Replay compares the literal pair of revisions. A live review always
    /// compares the PR's merge base to the head, including when gh is down.
    pub(super) async fn local_diff(
        &self,
        replay: bool,
        limit: usize,
    ) -> Result<(Vec<V>, Option<String>)> {
        let here = self.dir.path();
        let from = if replay {
            self.base.clone()
        } else {
            String::from_utf8(git(here, &["merge-base", &self.base, &self.head], 128).await?)?
                .trim()
                .to_owned()
        };
        let raw = String::from_utf8(
            git(
                here,
                &[
                    "diff",
                    "--name-status",
                    "--no-ext-diff",
                    "--no-textconv",
                    "-M",
                    "-z",
                    &from,
                    &self.head,
                ],
                1 << 20,
            )
            .await?,
        )?;
        let mut fields = raw.split_terminator('\0');
        let mut patch = Vec::new();
        let mut size = 0;
        while let Some(status) = fields.next() {
            let old = fields.next().context("Missing changed filename")?;
            let path = if status.starts_with('R') {
                fields.next().context("Missing rename destination")?
            } else {
                old
            };
            ensure!(
                valid_path(path) && valid_path(old),
                "Unsupported changed filename"
            );
            ensure!(patch.len() < 300, "Comparison exceeds the local file limit");
            let mut file = json!({"path":path,"old_path":old,"status":status,"patch":null});
            self.recover(&from, &mut file, limit).await;
            size += file.to_string().len();
            ensure!(
                size <= limit,
                "Comparison exceeds the review size limit ({size} bytes, limit {limit})"
            );
            patch.push(file);
        }
        ensure!(!patch.is_empty(), "Nothing changed between these revisions");
        Ok((patch, Some(from)))
    }

    // Read pinned objects only. A failed recovery leaves the file in the
    // unreviewable census. Never use a working tree or invent a line number.
    pub(super) async fn recover(&self, from: &str, file: &mut V, limit: usize) {
        let Some(path) = file["path"].as_str().filter(|p| valid_path(p)) else {
            return;
        };
        let old = file["old_path"].as_str().unwrap_or(path);
        if !valid_path(old) {
            return;
        }
        let here = self.dir.path();
        if matches!(file["status"].as_str(), Some("added" | "A"))
            && let Some(previous) = snapshot::previous(path)
        {
            // Local parsing has a separate memory ceiling. Only the bounded
            // semantic delta crosses the worker boundary.
            let old_blob = format!("{from}:{previous}");
            let new_blob = format!("{}:{path}", self.head);
            if let Ok(before) = git(here, &["cat-file", "blob", &old_blob], 8 << 20).await
                && let Ok(after) = git(here, &["cat-file", "blob", &new_blob], 8 << 20).await
                && let Some(delta) = snapshot::compare(&previous, &before, &after, limit)
            {
                file["snapshot_delta"] = delta;
                return;
            }
        }
        let mut args = vec![
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            from,
            &self.head,
            "--",
            path,
        ];
        if old != path {
            args.push(old);
        }
        if let Ok(raw) = git(here, &args, (limit + 4096) as u64).await
            && let Ok(text) = std::str::from_utf8(&raw)
            && !text.contains("\ndiff --git ")
            && let Some(start) = text.find("\n@@ ")
            && text.len() - start - 1 <= limit
        {
            file["patch"] = json!(&text[start + 1..]);
        }
    }

    pub(super) async fn rules(&self, paths: &BTreeSet<&str>, limit: usize) -> Result<V> {
        let mut selected = BTreeSet::from(["REVIEW.md".to_owned(), ".github/REVIEW.md".to_owned()]);
        for file in paths {
            for dir in Path::new(file).ancestors().skip(1) {
                for name in ["CLAUDE.md", "AGENTS.md"] {
                    selected.insert(dir.join(name).to_string_lossy().into_owned());
                }
            }
        }
        let here = self.dir.path();
        let tree = git(
            here,
            &["ls-tree", "-r", "--name-only", "-z", &self.base],
            16 << 20,
        )
        .await?;
        let mut entries = json!({});
        let mut size = 0;
        for file in tree
            .split(|b| *b == 0)
            .filter_map(|s| std::str::from_utf8(s).ok())
            .filter(|p| selected.contains(*p))
        {
            let body = git(
                here,
                &["cat-file", "blob", &format!("{}:{file}", self.base)],
                limit as u64,
            )
            .await?;
            size += body.len();
            ensure!(size <= limit, "Base guidance exceeds the evidence budget");
            entries[file] = json!(String::from_utf8(body)?);
        }
        Ok(entries)
    }

    // Read objects, never follow a symlink checked out from the PR. A
    // changed rule file can be inspected in the diff, never as policy.
    pub(super) async fn context<'a>(
        &self,
        revision: &str,
        paths: impl Iterator<Item = &'a str>,
        mut remaining: usize,
    ) -> V {
        let mut context = json!({});
        for path in paths {
            if remaining == 0 {
                break;
            }
            if matches!(
                path.rsplit('/').next(),
                Some("AGENTS.md" | "CLAUDE.md" | "REVIEW.md")
            ) {
                continue;
            }
            if let Ok(body) = git(
                self.dir.path(),
                &["cat-file", "blob", &format!("{revision}:{path}")],
                remaining as u64,
            )
            .await
                && !body.contains(&0)
                && let Ok(text) = std::str::from_utf8(&body)
            {
                // Charge the serialized key, separator, escaped value and comma.
                let cost = json!({(path):text}).to_string().len() - 1;
                if cost <= remaining {
                    remaining -= cost;
                    context[path] = json!(text);
                }
            }
        }
        context
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn context_uses_serialized_space_and_prioritizes_removed_behavior() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let here = dir.path();
        git(here, &["init", "--quiet", "--template="], 2048).await?;
        for i in 0..26 {
            std::fs::write(here.join(format!("{i}.rs")), "x".repeat(2048))?;
        }
        std::fs::write(here.join("required.rs"), "\"".repeat(16096))?;
        git(here, &["add", "."], 2048).await?;
        let tree_id = String::from_utf8(git(here, &["write-tree"], 128).await?)?
            .trim()
            .to_owned();
        let checkout = Checkout {
            dir,
            head: tree_id.clone(),
            base: tree_id.clone(),
        };
        let mut evidence = json!({"diff_base":tree_id,"gaps":[],"old_file_context":null,"changed_file_context":null,
            "removed_candidates":{"items":[{"path":"required.rs"}]},
            "patch":(0..26).map(|i|json!({"path":format!("{i}.rs"),"patch":"changed"})).collect::<Vec<_>>()});
        let mut small = evidence.clone();
        add_context(&checkout, &mut evidence, 100_000).await?;
        assert_eq!(evidence["gaps"], json!([]));
        assert_eq!(
            evidence["changed_file_context"].as_object().unwrap().len(),
            26
        );
        assert_eq!(
            evidence["old_file_context"]["required.rs"]
                .as_str()
                .unwrap()
                .len(),
            16096
        );
        let mut tight = small.clone();
        add_context(&checkout, &mut small, 36_000).await?;
        assert_eq!(small["gaps"], json!([]));
        assert!(small.to_string().len() <= 36_000);
        add_context(&checkout, &mut tight, 24_000).await?;
        assert_eq!(tight["gaps"].as_array().unwrap().len(), 1);
        assert!(tight.to_string().len() <= 24_000);
        Ok(())
    }
}
