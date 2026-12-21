//! Durable task cleanup results and restart recovery. Worktree history belongs
//! to an exact archive generation, even after a task has been resumed.
mod checkout;
mod execute;
mod history;
mod plan;
mod retire;
mod runs;
pub(crate) use runs::{Runs, post};

fn wait<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Handle::current().block_on(future)
}

mod inventory;
mod journal;
mod merge;
mod process;

use crate::{Service, commands, database, snapshot};
use anyhow::{Context, Result};
use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::path::Path;
use tokio::task::spawn_blocking;

pub(crate) use journal::recover;
const GONE: &str = "This cleanup result is no longer available.";
const RUN_SECONDS: i64 = 900;

pub(crate) enum Route {
    History(String),
    Progress(String),
}

impl Route {
    pub fn parse(path: &str) -> Option<Self> {
        if let Some(key) = path
            .strip_prefix("/v1/task-cleanup/runs/")
            .filter(|id| commands::valid(id))
        {
            return Some(Self::Progress(key.to_owned()));
        }
        let agent = path
            .strip_prefix("/v1/agents/")?
            .strip_suffix("/cleanup-result")?;
        commands::valid(agent).then(|| Self::History(agent.to_owned()))
    }
}

fn open(root: &Path) -> Result<Connection> {
    let db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    Ok(db)
}

pub fn maintenance(root: &Path) -> Result<()> {
    recover(root, &mut open(root)?)
}

fn progress(root: &Path, key: &str) -> Result<Option<Value>> {
    let mut db = open(root)?;
    recover(root, &mut db)?;
    let threshold = jiff::Timestamp::now().as_second() - RUN_SECONDS;
    let row: Option<String> = db
        .query_row(
            "SELECT record FROM task_cleanups WHERE id=? AND (completed IS NULL OR completed>?)",
            rusqlite::params![key, threshold],
            |r| r.get(0),
        )
        .optional()?;
    row.map(|text| -> Result<Value> {
        let mut data: Value = serde_json::from_str(&text)?;
        Ok(data
            .get_mut("progress")
            .context("Invalid cleanup record")?
            .take())
    })
    .transpose()
}

pub(crate) async fn get(
    service: &Service,
    request: Request,
    route: Route,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let root = service.root.clone();
    let outcome = match route {
        Route::History(agent) => {
            let Some((at, attempt)) = history::selection(request.uri().query().unwrap_or_default())
            else {
                return Ok(snapshot::error(
                    StatusCode::BAD_REQUEST,
                    "Choose a specific archived conversation.",
                ));
            };
            spawn_blocking(move || history::read(&mut open(&root)?, &agent, at, attempt.as_deref()))
                .await
        }
        Route::Progress(key) => spawn_blocking(move || progress(&root, &key)).await,
    };
    Ok(
        match outcome.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)? {
            Ok(Some(data)) => Json(data).into_response(),
            Ok(None) => snapshot::error(StatusCode::NOT_FOUND, GONE),
            Err(_) => snapshot::error(
                StatusCode::CONFLICT,
                "Collie Server could not read the saved cleanup results.",
            ),
        },
    )
}
