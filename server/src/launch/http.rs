//! Validate each launch before creating a terminal or staging a draft.
use super::{Destination, Launch, session_exists};
use crate::{Service, commands, host, projects::checkout, rex, snapshot};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::path::PathBuf;

async fn prepare(service: &Service, data: &Value, split: bool) -> Result<Launch> {
    let provider = data["provider"]
        .as_str()
        .filter(|s| matches!(*s, "claude" | "codex"))
        .context("Choose Claude or Codex.")?;
    ensure!(
        host::executable(provider).is_some(),
        "{provider} is unavailable on the Rex host."
    );
    let anchor = &data["split_anchor"];
    if split {
        ensure!(
            anchor.is_object()
                && ["session", "review", "workspace_label"]
                    .iter()
                    .all(|key| data[*key].is_null()),
            "Choose a single Rex pane as the split destination."
        );
    } else {
        ensure!(
            anchor.is_null(),
            "Use the split launch endpoint for a pane destination."
        );
    }
    let raw = data["cwd"]
        .as_str()
        .filter(|v| !v.contains('\0'))
        .context("Enter a working directory on the Rex host.")?
        .trim();
    let key = if data["review"].is_null() {
        None
    } else {
        Some(
            data["review"]
                .as_str()
                .filter(|s| !s.contains("://"))
                .and_then(commands::coordinate)
                .context("Enter a pull request as owner/repository#number.")?,
        )
    };
    let depth = match data["review_depth"].as_str() {
        None if data["review_depth"].is_null() => "walkthrough",
        Some(v @ ("walkthrough" | "quick" | "detailed" | "feedback")) if key.is_some() => v,
        _ => {
            anyhow::bail!("Choose a walkthrough, quick review, detailed review, or feedback draft.")
        }
    };
    let reuse = data
        .get("reuse_review")
        .map_or(Some(false), Value::as_bool)
        .filter(|v| !*v || key.is_some())
        .context("Choose a pull request before reusing a review task.")?;
    let repo = key.as_deref().and_then(|s| s.split_once('#')).map(|v| v.0);
    let cwd = match (raw.is_empty(), repo) {
        (true, Some(repo)) => checkout::find(&service.projects, repo).await?,
        (true, None) => host::home()?,
        _ => PathBuf::from(raw),
    };
    ensure!(
        cwd.is_absolute() && tokio::fs::metadata(&cwd).await.is_ok_and(|m| m.is_dir()),
        "The working directory must be an existing absolute path on the Rex host."
    );
    let label = |s: &&str| s.chars().count() <= 128 && !s.contains('\0');
    let title = data["title"]
        .as_str()
        .filter(label)
        .context("Use a task name of up to 128 characters.")?
        .trim();
    let title = if title.is_empty() {
        let name = if provider == "claude" {
            "Claude"
        } else {
            "Codex"
        };
        let folder = cwd.file_name().and_then(|s| s.to_str()).unwrap_or("/");
        format!("{name} · {folder}")
            .chars()
            .take(128)
            .collect::<String>()
    } else {
        title.into()
    };
    let space = if data["workspace_label"].is_null() {
        None
    } else {
        Some(
            data["workspace_label"]
                .as_str()
                .filter(label)
                .context("Use a space name of up to 128 characters.")?,
        )
    };
    let prompt = data
        .get("prompt")
        .map_or(Some(""), Value::as_str)
        .filter(|s| s.len() <= 8192 && !s.contains('\0'))
        .context("The first message must be at most 8 KiB.")?;
    let review = if let (Some(repo), Some(key)) = (repo, key.as_ref()) {
        let (project, admin) = checkout::validate(&cwd, repo).await?;
        Some(super::review::Review {
            key: key.clone(),
            depth: depth.into(),
            reuse,
            project,
            admin,
        })
    } else {
        None
    };
    let destination = if split {
        let session = rex::target("session", anchor["session"].as_str())?;
        let block = rex::target("block", anchor["block"].as_str())?;
        let process = rex::call(
            "com.superlogical.terminal.process",
            json!({"session_id":session,"block_id":block,"args":{}}),
        )
        .await?;
        ensure!(
            process["last_exit"].is_null(),
            "The original split pane is no longer running."
        );
        Destination::Split { session, block }
    } else if !data["session"].is_null() {
        let message = "The selected Rex session is no longer available.";
        let session = data["session"].as_str().context(message)?;
        ensure!(session_exists(session).await?, message);
        Destination::Window(session.into())
    } else {
        let default = review
            .as_ref()
            .filter(|r| r.reuse)
            .and_then(|r| r.project.file_name()?.to_str())
            .unwrap_or(&title);
        Destination::Space(space.filter(|s| !s.is_empty()).unwrap_or(default).into())
    };
    Ok(Launch {
        review,
        provider: provider.into(),
        title,
        cwd,
        destination,
        prompt: prompt.into(),
    })
}

pub(crate) async fn handle(
    service: &Service,
    feed: crate::attention::Feed,
    request: Request,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    if request.headers().contains_key(header::TRANSFER_ENCODING) {
        return Err(StatusCode::LENGTH_REQUIRED);
    }
    let route = request.uri().path().to_owned();
    let resume = super::resume::route(&route).map(str::to_owned);
    let data = if resume.is_some()
        && request
            .headers()
            .get(header::CONTENT_LENGTH)
            .is_none_or(|v| v == "0")
    {
        json!({})
    } else {
        match commands::read_object(request).await {
            Ok(value) => value,
            Err(response) => return Ok(response),
        }
    };
    let root = service.root.clone();
    let task = if route == "/v1/today/editor" {
        tokio::spawn(async move { super::editor::open(&root, data).await })
    } else if route == "/v1/today/conversation" {
        let service = service.clone();
        tokio::task::spawn_blocking(move || {
            let target = super::resume::conversation::open(&service, &data)?;
            feed.wake();
            Ok(target)
        })
    } else if let Some(id) = super::resume::model_route(&route).map(str::to_owned) {
        let service = service.clone();
        tokio::spawn(async move {
            let target = super::model_choice::apply(&service, &id, &data).await?;
            feed.wake();
            Ok(target)
        })
    } else if let Some(id) = resume {
        let service = service.clone();
        tokio::task::spawn_blocking(move || {
            let target = super::resume::open(&service, &id, &data, route.ends_with("/restart"))?;
            feed.wake();
            Ok(target)
        })
    } else if route.starts_with("/v1/review/") || route == "/v1/worktree/tuicr" {
        let service = service.clone();
        tokio::spawn(async move {
            let target = super::tuicr::open(&service, &route, &data).await?;
            feed.refresh_workspace(collie_protocol::Workspace::Review);
            Ok(target)
        })
    } else if route.starts_with("/v1/worktree/") {
        tokio::spawn(async move {
            super::worktree::open(&root, &data, route.ends_with("/editor")).await
        })
    } else {
        let launch = match prepare(service, &data, route.ends_with("/split")).await {
            Ok(launch) => launch,
            Err(e) => return Ok(snapshot::error(StatusCode::CONFLICT, &e.to_string())),
        };
        // Finish the Rex command and ticket cleanup on client disconnect.
        tokio::spawn(async move { launch.open(&root).await })
    };
    let result = task.await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(match result {
        Ok(target) => Json(target).into_response(),
        Err(e) => snapshot::error(StatusCode::CONFLICT, &e.to_string()),
    })
}
