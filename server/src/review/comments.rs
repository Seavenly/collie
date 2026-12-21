//! A tuicr session names an inclusive range, in either order. Check both
//! ends against the requested manifest before exposing any saved comments.
use super::registry;
use crate::{Service, git, provider, snapshot};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path, sync::LazyLock};
use tokio::sync::Semaphore;

static SLOTS: Semaphore = Semaphore::const_new(2);
static HIDDEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{C}\p{Z}]").unwrap());
pub(super) fn printable(c: char) -> bool {
    c == ' ' || !HIDDEN.is_match(c.encode_utf8(&mut [0; 4]))
}

pub(super) fn session_id(value: &Value) -> Option<&str> {
    let s = value
        .as_str()
        .filter(|s| s.chars().count() <= 500 && s.chars().all(printable))?;
    let (prefix, range) = s.rsplit_once("/commits/")?;
    if !prefix.contains('@')
        || prefix.starts_with('-')
        || prefix
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
    {
        return None;
    }
    let (a, b) = range.split_once("..")?;
    [a, b]
        .iter()
        .all(|id| {
            (7..=64).contains(&id.len())
                && id
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        })
        .then_some(s)
}

async fn matches(cwd: &Path, session: &str, base: &str, head: &str) -> Result<bool> {
    let Some([root, _, _]) = git::paths(cwd).await? else {
        return Ok(false);
    };
    if root.canonicalize()? != cwd.canonicalize()? {
        return Ok(false);
    }
    let (first, last) = session
        .rsplit('/')
        .next()
        .and_then(|s| s.split_once(".."))
        .context("Invalid comment session")?;
    let mut a = git::commit(cwd, first).await?;
    let mut b = git::commit(cwd, last).await?;
    if a == head {
        std::mem::swap(&mut a, &mut b)
    }
    if b != head {
        return Ok(false);
    }
    let parent = git::resolve(cwd, &format!("{a}^1")).await?;
    Ok(parent == git::branch_point(cwd, base, head).await?
        && git::branch_point(cwd, &a, head).await? == a)
}

fn normalize(raw: &Value) -> Result<Value> {
    let entries = raw
        .get("comments")
        .unwrap_or(raw)
        .as_array()
        .context("Tuicr did not return a comment list.")?;
    let mut notes = Vec::new();
    let mut seen = HashSet::new();
    for item in entries.iter().take(80) {
        let Some(id) = item["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.chars().count() <= 96 && s.chars().all(printable))
        else {
            continue;
        };
        let Some(body) = item["content"].as_str() else {
            continue;
        };
        let body: String = body
            .chars()
            .filter(|&c| matches!(c, '\n' | '\t') || printable(c))
            .collect();
        if body.trim().is_empty() || !seen.insert(id) {
            continue;
        }
        let path = item["path"].as_str().filter(|s| {
            s.chars().count() <= 1024
                && s.chars().all(printable)
                && !s.split('/').any(|p| matches!(p, "" | "." | ".."))
        });
        let side = item["side"].as_str();
        let start = item["start_line"].as_u64().filter(|v| {
            path.is_some()
                && matches!(side, Some("old" | "new"))
                && (1..=u32::MAX as u64).contains(v)
        });
        let end = start.map(|n| {
            item["end_line"]
                .as_u64()
                .filter(|e| (n..=u32::MAX as u64).contains(e))
                .unwrap_or(n)
        });
        let kind = item["comment_type"]
            .as_str()
            .filter(|s| matches!(*s, "issue" | "suggestion" | "note" | "praise"))
            .unwrap_or("note");
        let author: String = item["author"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .filter(|c| printable(*c))
            .collect();
        let author: String = author.trim().chars().take(80).collect();
        let excerpt = &body[..body.floor_char_boundary(4096)];
        notes.push(
            json!({"id":id,"path":path,"start":start,"end":end,"old":side==Some("old"),
            "kind":kind,"author":author,"body":excerpt,"truncated":excerpt.len()<body.len()}),
        );
    }
    Ok(json!({"comments":notes,"limited":entries.len()>80}))
}

async fn read(query: &str) -> Result<Value> {
    let _slot = SLOTS
        .try_acquire()
        .context("Tuicr comments are busy. Try again shortly.")?;
    let mut data = json!({});
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        if matches!(k.as_ref(), "slug" | "base" | "head")
            && !v.is_empty()
            && data[k.as_ref()].is_null()
        {
            data[k.as_ref()] = json!(v);
        }
    }
    let slug = data["slug"].as_str().unwrap_or_default();
    let entry = registry::entry(slug, &data, true).await?;
    let Some(session) = session_id(&entry["session_slug"]) else {
        return Ok(json!({"session":null,"comments":[],"limited":false}));
    };
    let worktree = entry["worktree"]
        .as_str()
        .context("Missing review checkout")?;
    let base = data["base"].as_str().context("Missing base")?;
    let head = data["head"].as_str().context("Missing head")?;
    ensure!(
        matches(Path::new(worktree), session, base, head)
            .await
            .unwrap_or(false),
        "These saved tuicr comments belong to another commit range."
    );
    let root = Path::new("/");
    ensure!(
        !root.join(session).exists(),
        "The registered tuicr session is not a local range identifier."
    );
    let bytes = provider::read(
        "tuicr",
        &[
            "review",
            "comments",
            "--repo",
            worktree,
            "--session",
            session,
        ],
        Some(root),
        1024 * 1024,
        3,
        false,
    )
    .await
    .context("Could not read the saved tuicr comments.")?;
    let mut result =
        tokio::task::spawn_blocking(move || normalize(&serde_json::from_slice(&bytes)?)).await??;
    result["session"] = json!(session);
    Ok(result)
}

pub(crate) async fn get(
    service: &Service,
    headers: &HeaderMap,
    query: &str,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(match read(query).await {
        Ok(value) => Json(value).into_response(),
        Err(err) => snapshot::error(StatusCode::CONFLICT, &err.to_string()),
    })
}
