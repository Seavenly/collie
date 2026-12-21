//! Discussion excerpts and unread human replies, including old-side anchors.
use super::{
    gh,
    pages::{self, Thread, nodes},
    text,
};
use crate::review::config;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::LazyLock};
use tokio::time::Instant;

fn author(entry: &Value) -> String {
    text(&entry["author"], "login").to_lowercase()
}
fn visible(entry: &Value, ignored: &HashSet<String>) -> bool {
    let name = author(entry);
    entry["author"]["__typename"] != "Bot" && !name.ends_with("[bot]") && !ignored.contains(&name)
}

fn baseline<'a>(pull: &'a Value, viewer: &str, threads: &'a [Thread<'_>]) -> &'a str {
    let mut latest = "";
    for (field, when) in [
        ("comments", "createdAt"),
        ("reviews", "submittedAt"),
        ("feedbackComments", "createdAt"),
        ("feedbackReviews", "submittedAt"),
    ] {
        for entry in nodes(pull, field) {
            if author(entry) == viewer {
                latest = latest.max(text(entry, when))
            }
        }
    }
    for thread in threads {
        for entry in &thread.comments {
            if author(entry) == viewer {
                latest = latest.max(text(entry, "createdAt"))
            }
        }
    }
    if author(pull) == viewer {
        for node in nodes(pull, "commits") {
            let commit = &node["commit"];
            if text(&commit["author"]["user"], "login").eq_ignore_ascii_case(viewer) {
                latest = latest.max(text(commit, "committedDate"));
            }
        }
    }
    latest
}

fn note(entry: &Value, when: &str, link: &str, copy: bool) -> Value {
    let body = text(entry, "bodyText");
    let mut preview = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if preview.chars().count() > 280 {
        let prefix = preview.chars().take(279).collect::<String>();
        preview = format!("{}…", prefix.trim_end());
    }
    let login = text(&entry["author"], "login");
    let url = text(entry, "url");
    let source = url
        .split_once('#')
        .filter(|(base, fragment)| {
            url.len() <= 512
                && !fragment.is_empty()
                && base.starts_with("https://github.com/")
                && base.eq_ignore_ascii_case(link)
        })
        .map(|_| url);
    let mut note = json!({
        "author": if login.is_empty() { "Unknown author" } else { login },
        "body": preview,
        "at": text(entry, when),
        "url": source,
    });
    if copy {
        note["_source"] = json!(entry["body"].as_str().unwrap_or(body))
    }
    note
}

fn apply_budget(note: &mut Value, remaining: &mut usize) {
    let source = note.as_object_mut().unwrap().remove("_source").unwrap();
    if source == note["body"] {
        note["copy_complete"] = json!(true);
        return;
    }
    let body = source.as_str().unwrap();
    let size = body.floor_char_boundary((*remaining).min(4096).min(body.len()));
    if size > 0 {
        note["copy_body"] = json!(&body[..size]);
        *remaining -= size;
    }
    note["copy_complete"] = json!(size == body.len());
}

fn copy_bodies(threads: &mut [Value]) {
    let mut remaining = 128 * 1024;
    for row in &mut *threads {
        apply_budget(row, &mut remaining);
    }
    for row in &mut *threads {
        if let Some(first) = row["feedback_notes"].get_mut(0) {
            apply_budget(first, &mut remaining);
        }
    }
    for row in threads {
        for reply in row["feedback_notes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .skip(1)
        {
            apply_budget(reply, &mut remaining);
        }
    }
}

fn line_context(thread: &Value) -> Value {
    let Some(hunk) = nodes(thread, "comments")
        .first()
        .and_then(|root| root.get("diffHunk"))
    else {
        return Value::Null;
    };
    json!({"text":line_text(hunk.as_str().unwrap_or_default(),thread)})
}

fn line_text<'a>(hunk: &'a str, thread: &Value) -> Option<&'a str> {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^@@ -([0-9]{1,10})(?:,[0-9]+)? \+([0-9]{1,10})(?:,[0-9]+)? @@").unwrap()
    });
    let number = thread["originalLine"]
        .as_u64()
        .filter(|n| (1..=u32::MAX as u64).contains(n))?;
    let left = match text(thread, "diffSide") {
        "LEFT" => true,
        "RIGHT" => false,
        _ => return None,
    };
    if hunk.chars().count() > 65536 {
        return None;
    }
    let (header, body) = hunk.split_once('\n')?;
    let captures = HEADER.captures(header)?;
    let mut line = captures[if left { 1 } else { 2 }].parse::<u64>().ok()?;
    for row in body.split('\n') {
        if row == r"\ No newline at end of file" {
            continue;
        }
        let (prefix, content) = row.split_at_checked(1)?;
        match prefix {
            "+" if left => continue,
            "-" if !left => continue,
            "+" | "-" | " " => {}
            _ => break,
        }
        if line == number {
            return (!content.trim().is_empty() && content.chars().count() <= 4096)
                .then_some(content);
        }
        line += 1;
    }
    None
}

pub(super) async fn read(repo: &str, n: &str) -> Result<Value> {
    let start = Instant::now();
    let (owner, name) = repo.split_once('/').context("Missing repository")?;
    let config = tokio::task::spawn_blocking(config::load);
    let raw = gh(
        &[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            &format!("query={}", include_str!("discussion.graphql")),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
            "-F",
            &format!("number={n}"),
        ],
        15,
    )
    .await?;
    let pull = &raw["data"]["repository"]["pullRequest"];
    ensure!(
        pull.is_object() && !raw["errors"].as_array().is_some_and(|e| !e.is_empty()),
        "Invalid discussion."
    );
    let ignored = config
        .await?
        .map(|s| s.ignored)
        .unwrap_or_else(|_| HashSet::from(["github-actions".into()]));
    let viewer = text(&raw["data"]["viewer"], "login").to_lowercase();
    let (threads, gaps) = pages::threads(pull, start).await;
    let last = baseline(pull, &viewer, &threads);
    let tracked = !gaps && !viewer.is_empty() && (!last.is_empty() || author(pull) == viewer);
    let fresh = |entry: &Value, at: &str| {
        let login = author(entry);
        tracked && at > last && !login.is_empty() && login != viewer
    };
    let link = format!("https://github.com/{repo}/pull/{n}");
    let mut open = vec![];
    for Thread { raw, comments } in &threads {
        if raw["isResolved"] == true {
            continue;
        }
        let mut entries: Vec<_> = comments.iter().filter(|v| visible(v, &ignored)).collect();
        entries.sort_by_key(|e| text(e, "createdAt"));
        let Some(first) = entries.first() else {
            continue;
        };
        let mut item = note(first, "createdAt", &link, true);
        let feedback: Vec<_> = entries
            .iter()
            .filter(|v| fresh(v, text(v, "createdAt")))
            .map(|v| note(v, "createdAt", &link, true))
            .collect();
        let line = raw["line"]
            .as_u64()
            .filter(|n| (1..=u32::MAX as u64).contains(n));
        let replies = raw["comments"]["totalCount"]
            .as_u64()
            .unwrap_or(1)
            .max(comments.len() as u64)
            .saturating_sub(1);
        let mut details = json!({
            "path": raw["path"].as_str().context("Missing path")?,
            "id": raw["id"].as_str().context("Missing thread")?,
            "outdated": raw["isOutdated"] == true,
            "line": line,
            "old": raw["diffSide"] == "LEFT",
            "context": line_context(raw),
            "replies": replies,
            "updated": text(entries.last().unwrap(), "createdAt"),
            "feedback_times": feedback.iter().map(|v| text(v, "at")).collect::<Vec<_>>(),
            "feedback_notes": feedback,
        });
        item.as_object_mut()
            .unwrap()
            .append(details.as_object_mut().unwrap());
        open.push(item);
    }
    let mut conversation = vec![];
    for (field, when) in [("comments", "createdAt"), ("reviews", "submittedAt")] {
        for entry in nodes(pull, field).iter().filter(|v| visible(v, &ignored)) {
            let mut item = note(entry, when, &link, false);
            if field == "reviews" {
                let state = text(entry, "state");
                if item["at"] == ""
                    || item["body"] == ""
                        && !matches!(state, "APPROVED" | "DISMISSED" | "CHANGES_REQUESTED")
                {
                    continue;
                }
                item["verdict"] = json!(state);
            }
            item["fresh"] = json!(fresh(entry, text(entry, when)));
            conversation.push(item);
        }
    }
    let count = open.len();
    open.sort_by(|a, b| {
        let unread = |v: &Value| v["feedback_times"].get(0).is_some();
        unread(b)
            .cmp(&unread(a))
            .then_with(|| text(b, "updated").cmp(text(a, "updated")))
    });
    open.truncate(8);
    copy_bodies(&mut open);
    conversation.sort_by(|a, b| text(b, "at").cmp(text(a, "at")));
    conversation.truncate(6);
    Ok(json!({
        "open_threads": count,
        "older_threads": pull["reviewThreads"]["pageInfo"]["hasPreviousPage"] == true,
        "feedback_incomplete": gaps,
        "threads": open,
        "conversation": conversation,
    }))
}
