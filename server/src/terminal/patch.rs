//! Create review fragments without requiring a session, database or daemon.
use crate::{commands, git};
use anyhow::{Context, Result, ensure};
use clap::Args;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use std::{collections::HashSet, path::Path};

const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[derive(Args)]
pub(super) struct Patch {
    /// Pass OWNER/REPO#N and a path, or just a path with --worktree
    #[arg(required=true,num_args=1..=2,value_name="TARGET")]
    target: Vec<String>,
    /// Include another file from the patch
    #[arg(long)]
    also_file: Vec<String>,
    /// Include a hunk on the old or new side. Use empty text to skip verification
    #[arg(long, num_args = 4, value_names = ["FILE", "LINE", "SIDE", "TEXT"])]
    also_hunk: Vec<String>,
    #[arg(long,value_parser=["staged","unstaged","untracked","committed"])]
    worktree: Option<String>,
    /// Full branch ref for a committed patch
    #[arg(long)]
    base: Option<String>,
    #[arg(long, allow_negative_numbers = true)]
    line: Option<i64>,
    /// Select the old or new side of the diff
    #[arg(long)]
    side: Option<String>,
    /// Verify the selected code line
    #[arg(long)]
    line_text: Option<String>,
    /// Escape the link for an HTML href attribute
    #[arg(long)]
    html: bool,
}

fn validate(line: Option<i64>, side: Option<&str>, text: Option<&str>) -> Result<()> {
    ensure!(
        line.is_none_or(|n| (1..=u32::MAX as i64).contains(&n)),
        "Enter a positive diff line number."
    );
    ensure!(
        side.is_none_or(|s| line.is_some() && matches!(s, "old" | "new")),
        "Specify a line number when choosing an old or new side."
    );
    ensure!(
        text.is_none_or(|s| line.is_some()
            && !s.trim().is_empty()
            && s.len() <= 320
            && !s.chars().any(|c| c.is_control() && c != '\t')),
        "Supply a line number and one nonempty code line of up to 320 bytes."
    );
    Ok(())
}

impl Patch {
    pub(super) async fn link(&self) -> Result<String> {
        let scope = self.worktree.as_deref();
        ensure!(
            (scope == Some("committed")) == self.base.is_some(),
            "Use --base with --worktree committed."
        );
        let mut query = Vec::new();
        let mut add = |key: &str, value: &str| {
            query.push(format!("{key}={}", utf8_percent_encode(value, ESCAPE)))
        };
        let file = match (self.target.as_slice(), scope) {
            ([pr, file], None) => {
                let key = commands::coordinate(pr.trim())
                    .filter(|key| {
                        let (repo, n) = key.split_once('#').unwrap();
                        !matches!(repo.rsplit('/').next(), Some("." | ".."))
                            && n.parse::<i32>().is_ok()
                    })
                    .context("Enter a valid GitHub pull request.")?;
                add("pr", &key);
                file
            }
            ([file], Some(scope)) => {
                let checkout = git::Checkout::inspect(&std::env::current_dir()?).await;
                let root = checkout
                    .root
                    .filter(|s| !s.is_empty())
                    .context("Run this command from the report task's Git checkout.")?;
                ensure!(
                    root.len() <= 2048 && !root.chars().any(char::is_control),
                    "Choose a checkout with a shorter path and no control characters."
                );
                add("root", &root);
                add("scope", scope);
                if let Some(reference) = &self.base {
                    let (base, head) = git::comparison(Path::new(&root), reference).await?;
                    add("base", &base);
                    add("head", &head);
                }
                file
            }
            _ => anyhow::bail!("Choose a pull request or a working-copy patch."),
        };
        let (hunks, rest) = self.also_hunk.as_chunks::<4>();
        ensure!(
            rest.is_empty(),
            "Each hunk requires a file, line, side and text."
        );
        ensure!(
            scope != Some("untracked")
                || (self.side.as_deref() != Some("old") && !hunks.iter().any(|h| h[2] == "old")),
            "An untracked file has only a new side."
        );
        let whole: HashSet<_> = self.also_file.iter().collect();
        ensure!(
            1 + whole.len() + hunks.len() <= 16
                && whole.len() == self.also_file.len()
                && !whole.contains(file),
            "Choose up to 16 patch references, without repeating a whole file."
        );
        for path in std::iter::once(file)
            .chain(&self.also_file)
            .chain(hunks.iter().map(|h| &h[0]))
        {
            ensure!(
                path.len() <= 1024
                    && !path.chars().any(char::is_control)
                    && !path.split('/').any(|s| matches!(s, "" | "." | "..")),
                "Enter repository-relative file paths without control characters."
            );
        }
        validate(self.line, self.side.as_deref(), self.line_text.as_deref())?;
        add("file", file);
        for other in &self.also_file {
            add("also", other)
        }
        let mut seen = HashSet::new();
        if let Some(line) = self.line {
            add("line", &line.to_string());
            seen.insert((file, line, self.side.as_deref().unwrap_or("new")));
        }
        if let Some(side) = &self.side {
            add("side", side)
        }
        if let Some(text) = &self.line_text {
            add("text", text)
        }
        for [path, number, side, text] in hunks {
            ensure!(
                number.bytes().all(|b| b.is_ascii_digit()),
                "Enter a positive diff line number for each hunk."
            );
            let number = number
                .parse::<i64>()
                .context("Enter a positive diff line number for each hunk.")?;
            validate(Some(number), Some(side), (!text.is_empty()).then_some(text))?;
            ensure!(
                !whole.contains(path)
                    && (file != path || self.line.is_some())
                    && seen.insert((path, number, side)),
                "Choose a distinct line in a file that is not already shown in full."
            );
            add("hunk", &serde_json::to_string(&(path, number, side, text))?);
        }
        let fragment = format!("#collie-review?{}", query.join("&"));
        ensure!(
            fragment.len() <= 4097,
            "The patch reference is too long. Use a shorter line excerpt or file path."
        );
        Ok(if self.html {
            fragment.replace('&', "&amp;")
        } else {
            fragment
        })
    }
}
