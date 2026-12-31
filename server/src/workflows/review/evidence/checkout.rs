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
            let mut args = vec![
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "-M",
                &from,
                &self.head,
                "--",
                path,
            ];
            if old != path {
                args.push(old);
            }
            let raw = git(here, &args, (limit + 4096) as u64).await?;
            let data = std::str::from_utf8(&raw)
                .ok()
                .and_then(|s| s.find("\n@@ ").map(|i| &s[i + 1..]));
            size += data.map_or(0, str::len);
            ensure!(
                size <= limit,
                "Comparison exceeds the review size limit ({size} bytes, limit {limit})"
            );
            patch.push(json!({"path":path,"old_path":old,"status":status,"patch":data}));
        }
        ensure!(!patch.is_empty(), "Nothing changed between these revisions");
        Ok((patch, Some(from)))
    }

    pub(super) async fn rules(&self, paths: &BTreeSet<&str>) -> Result<V> {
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
                32768,
            )
            .await?;
            size += body.len();
            ensure!(size <= 48000, "Base guidance exceeds the evidence budget");
            entries[file] = json!(String::from_utf8(body)?);
        }
        Ok(entries)
    }

    // Read objects, never follow a symlink checked out from the PR. A
    // changed rule file can be inspected in the diff, never as policy.
    pub(super) async fn context(&self, revision: &str, paths: &BTreeSet<&str>) -> V {
        let mut context = json!({});
        let mut remaining = 48000;
        for path in paths.iter().take(24) {
            if matches!(
                path.rsplit('/').next(),
                Some("AGENTS.md" | "CLAUDE.md" | "REVIEW.md")
            ) {
                continue;
            }
            if let Ok(body) = git(
                self.dir.path(),
                &["cat-file", "blob", &format!("{revision}:{path}")],
                16000,
            )
            .await
                && body.len() <= remaining
                && !body.contains(&0)
                && let Ok(text) = std::str::from_utf8(&body)
            {
                remaining -= body.len();
                context[*path] = json!(text);
            }
        }
        context
    }
}
