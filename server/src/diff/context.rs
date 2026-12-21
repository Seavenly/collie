use super::{PATCH, STATUS, param, relative, run};
use crate::host;
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    response::{IntoResponse, Response},
};
use blake2::{Blake2s, Digest, digest::consts::U16};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::Semaphore;

pub(super) enum Source {
    Commits(PathBuf, String, String),
    Blobs(PathBuf, BTreeMap<String, String>),
}

impl Source {
    pub(super) fn headers(&self) -> Result<(&'static str, String)> {
        let (key, stamp) = match self {
            Self::Commits(_, base, head) => ("X-Collie-Diff-Context", format!("{base}:{head}")),
            Self::Blobs(_, blobs) => (
                "X-Collie-Diff-Old-Context",
                host::ascii_json(&serde_json::to_string(&blobs.iter().collect::<Vec<_>>())?)?,
            ),
        };
        Ok((
            key,
            format!("{:x}", Blake2s::<U16>::digest(stamp.as_bytes())),
        ))
    }

    async fn text(&self, path: &str, side: &str) -> Result<String> {
        let (root, blob) = match self {
            Self::Commits(root, base, head) => {
                ensure!(
                    matches!(side, "old" | "new"),
                    "Choose a side for unchanged lines."
                );
                let names = run(
                    root,
                    &[
                        "--literal-pathspecs",
                        "diff",
                        "--name-only",
                        "-z",
                        "--no-renames",
                        "--no-ext-diff",
                        "--no-textconv",
                        base,
                        head,
                        "--",
                        path,
                    ],
                    STATUS,
                    3,
                )
                .await?;
                ensure!(
                    names.split('\0').any(|name| name == path),
                    "This file is outside the open patch."
                );
                let sha = if side == "old" { base } else { head };
                (root, format!("{sha}:{path}"))
            }
            Self::Blobs(root, blobs) => {
                ensure!(
                    side == "old",
                    "Use the old side to read unchanged lines in this working-copy patch."
                );
                (
                    root,
                    blobs
                        .get(path)
                        .context("This file has no recorded unchanged source in the open patch.")?
                        .clone(),
                )
            }
        };
        run(root, &["cat-file", "blob", &blob], PATCH, 3).await
    }
}

#[derive(Default)]
pub(crate) struct Contexts(Mutex<VecDeque<(String, Arc<Source>)>>);
static READERS: Semaphore = Semaphore::const_new(2);
impl Contexts {
    pub(super) fn register(&self, source: Source) -> Result<String> {
        let ticket = host::random_hex::<16>()?;
        let mut entries = self.0.lock().unwrap();
        entries.push_back((ticket.clone(), Arc::new(source)));
        if entries.len() > 128 {
            entries.pop_front();
        }
        Ok(ticket)
    }
    fn lookup(&self, ticket: &str) -> Result<Arc<Source>> {
        let mut entries = self.0.lock().unwrap();
        let pos = entries
            .iter()
            .position(|(id, _)| id == ticket)
            .context("This patch's context expired. Refresh the patch and try again.")?;
        let entry = entries.remove(pos).unwrap();
        let source = entry.1.clone();
        entries.push_back(entry);
        Ok(source)
    }
    pub(super) async fn read(&self, data: &Value) -> Result<Response> {
        let source = self.lookup(param(data, "ticket"))?;
        let _permit = READERS
            .try_acquire()
            .context("Unchanged lines are already loading. Try again shortly.")?;
        let path = param(data, "path");
        relative(path)?;
        let take = param(data, "take");
        ensure!(
            matches!(take, "first" | "last" | "all"),
            "Choose a direction for unchanged lines."
        );
        let start = number(param(data, "start"))?;
        let end = data["end"]
            .as_str()
            .map(number)
            .transpose()?
            .unwrap_or(usize::MAX);
        ensure!(end >= start, "Choose an ordered range of unchanged lines.");
        let text = source.text(path, param(data, "side")).await?;
        let backwards = take == "last";
        let count = if take == "all" { 8192 } else { 20 };
        tokio::task::spawn_blocking(move || lines(&text, start, end, backwards, count)).await?
    }
}

fn number(raw: &str) -> Result<usize> {
    ensure!(
        (1..=7).contains(&raw.len())
            && !raw.starts_with('0')
            && raw.bytes().all(|c| c.is_ascii_digit()),
        "Choose a valid line number in this patch."
    );
    Ok(raw.parse()?)
}

fn lines(text: &str, start: usize, end: usize, backwards: bool, count: usize) -> Result<Response> {
    ensure!(
        !text.contains('\0'),
        "Unchanged lines are unavailable for binary files."
    );
    let total = text.split_terminator('\n').count();
    let last = end.min(total);
    let first = (start - 1).min(last).max(if backwards {
        last.saturating_sub(count)
    } else {
        0
    });
    let mut selected: Vec<_> = text
        .split_terminator('\n')
        .skip(first)
        .take((last - first).min(count))
        .collect();
    if backwards {
        selected.reverse()
    }
    let mut used = 256;
    let mut accepted = 0;
    for line in &selected {
        if line.len() > STATUS as usize - used {
            break;
        }
        used += host::ascii_json(&serde_json::to_string(line)?)?.len() + 2;
        if used > STATUS as usize {
            break;
        }
        accepted += 1;
    }
    ensure!(
        selected.is_empty() || accepted > 0,
        "An unchanged line is too large to display."
    );
    selected.truncate(accepted);
    if backwards {
        selected.reverse()
    }
    let first = if backwards { last - accepted } else { first };
    Ok(Json(json!({"start":first+1,"total":total,"lines":selected})).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recently_read_tickets_survive_capacity_eviction() {
        let contexts = Contexts::default();
        let register = || {
            contexts
                .register(Source::Blobs(PathBuf::new(), BTreeMap::new()))
                .unwrap()
        };
        let active = register();
        let oldest = register();
        for _ in 2..128 {
            register();
        }
        contexts.lookup(&active).unwrap();
        register();
        assert!(contexts.lookup(&oldest).is_err());
        contexts.lookup(&active).unwrap();
    }

    #[tokio::test]
    async fn reverse_selection_respects_encoded_size_and_line_endings() {
        let huge = "😀".repeat(STATUS as usize / 10);
        assert!(lines(&huge, 1, 1, false, 1).is_err());
        let text = format!("{huge}\nsecond\r\nthird\n");
        let response = lines(&text, 1, usize::MAX, true, 20).unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!({"start":2,"total":3,"lines":["second\r","third"]})
        );
        assert!(lines(&"x".repeat(PATCH as usize), 1, 1, true, 1).is_err());
    }
}
