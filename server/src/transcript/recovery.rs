//! Check only the provider recorded for this task. Never send transcript
//! paths, provider conversation IDs or errors containing local details.
use super::lookup;
use crate::{Service, database, snapshot};
use anyhow::Result;
use axum::{
    Json,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension};
use serde_json::json;
use std::path::Path;
use tokio::sync::Semaphore;

static SCANS: Semaphore = Semaphore::const_new(2);

fn status(db: &Connection, agent: &str) -> Result<&'static str> {
    let row = db
        .query_row(
            "SELECT provider,agent_id,cwd FROM agent_sessions
        WHERE id=? AND background_viewer=0 AND provider IN ('claude','codex')",
            [agent],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((provider, id, cwd)) = row else {
        return Ok("unknown");
    };
    Ok(if lookup::scan(&id, Some(&provider))?.is_empty() {
        "missing"
    } else if !Path::new(&cwd).is_dir() {
        "folder_missing"
    } else {
        "verified"
    })
}

pub(crate) async fn get(
    service: &Service,
    headers: &HeaderMap,
    agent: &str,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let agent = agent.to_owned();
    let value = if let Ok(permit) = SCANS.try_acquire() {
        database::with_connection(&service.root, move |db| {
            let _permit = permit;
            status(db, &agent)
        })
        .await
        .unwrap_or("unknown")
    } else {
        "unknown"
    };
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"status":value})),
    )
        .into_response())
}
