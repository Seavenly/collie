//! Manual engineering editions. A transaction claims the run before launching
//! research. The network request never holds SQLite open while Codex runs.
mod links;
mod publish;
mod research;
pub(crate) use research::edition_schema;

use crate::{
    Service,
    attention::Feed,
    brief::research::Sources,
    commands, database,
    projection::rows,
    snapshot::{self, Representation},
    workflows,
};
use anyhow::{Context, Result, ensure};
use axum::{extract::Request, http::StatusCode, response::Response};
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;
use tokio::task::spawn_blocking;
use uuid::Uuid;

const TIMEOUT: i64 = 900;
// Today and Trails use separate databases. Serialize the short publication
// and admission windows with page reads so neither link appears a read late.
// Never hold this lock while waiting for research.
static PUBLICATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
const TOPICS: [&str; 6] = [
    "AI models",
    "AI news",
    "Tools",
    "Product design",
    "Engineering",
    "Career",
];
const MEDIA: [&str; 3] = ["Read", "Watch", "Listen"];
const LIMITS: [(&str, usize); 11] = [
    ("event", 120),
    ("topic", 24),
    ("title", 140),
    ("summary", 450),
    ("detail", 700),
    ("author", 100),
    ("published", 10),
    ("medium", 10),
    ("duration", 32),
    ("url", 1024),
    ("idea", 260),
];

fn open(root: &Path) -> Result<Connection> {
    let db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    Ok(db)
}

fn latest(db: &Connection) -> Result<Value> {
    Ok(rows(
        db,
        "SELECT * FROM engineering_runs ORDER BY rowid DESC LIMIT 1",
        [],
    )?
    .pop()
    .unwrap_or_default())
}

fn running(run: &Value, now: i64) -> bool {
    run["finished"].is_null()
        && run["started"]
            .as_i64()
            .is_some_and(|start| start > now - TIMEOUT - 60)
}

fn page(db: &Connection, data: &Value, now: i64) -> Result<Value> {
    let run = latest(db)?;
    let busy = running(&run, now);
    let mut message = run["message"].as_str().unwrap_or_default();
    if !run.is_null() && !busy && run["finished"].is_null() {
        message = "Research was interrupted. Generate again when ready.";
    }
    let mut result = json!({"run":run["id"].as_str().unwrap_or_default(),"running":busy,"message":message,
        "edition":0,"caption":"","theme":"","intro":"","stories":[],"older":0,"newer":0});
    let view = data
        .get("view")
        .map_or(Some("edition"), Value::as_str)
        .context("Invalid edition.")?;
    let cursor = data
        .get("cursor")
        .map_or(Some(0), Value::as_i64)
        .context("Invalid edition.")?;
    ensure!(
        cursor >= 0 && matches!(view, "edition" | "saved" | "ideas"),
        "Invalid edition."
    );
    if busy && data["checking"] == true && run["id"] == data["run"] && data["action"] == "read" {
        return Ok(result);
    }
    let boundary = if cursor == 0 { i64::MAX } else { cursor };
    let mut stories = if view == "edition" {
        let Some(edition) = rows(
            db,
            "SELECT * FROM engineering_editions WHERE id<=? ORDER BY id DESC LIMIT 1",
            [boundary],
        )?
        .pop() else {
            return Ok(result);
        };
        let id = edition["id"].as_i64().context("Invalid edition.")?;
        let created =
            Timestamp::from_second(edition["created"].as_i64().context("Invalid edition.")?)?;
        result["caption"] = created
            .to_zoned(TimeZone::system())
            .strftime("%b %d · %H:%M")
            .to_string()
            .into();
        result["edition"] = id.into();
        result["theme"] = edition["theme"].clone();
        result["intro"] = edition["intro"].clone();
        let (older,newer):(i64,i64)=db.query_row("SELECT coalesce(max(id) FILTER (WHERE id<?),0),coalesce(min(id) FILTER (WHERE id>?),0) FROM engineering_editions",[id,id],|r|Ok((r.get(0)?,r.get(1)?)))?;
        result["older"] = older.into();
        result["newer"] = newer.into();
        rows(
            db,
            "SELECT * FROM engineering_stories WHERE edition=? ORDER BY id",
            [id],
        )?
    } else {
        let flag = if view == "saved" {
            "saved"
        } else {
            "idea_saved"
        };
        let mut items = rows(
            db,
            &format!(
                "SELECT * FROM engineering_stories WHERE {flag}=1 AND id<=? ORDER BY id DESC LIMIT 7"
            ),
            [boundary],
        )?;
        if items.len() > 6 {
            result["older"] = items.pop().unwrap()["id"].clone();
        }
        if cursor > 0
            && let Some(next) = rows(
                db,
                &format!(
                    "SELECT id FROM engineering_stories WHERE {flag}=1 AND id>? ORDER BY id LIMIT 6"
                ),
                [cursor],
            )?
            .pop()
        {
            if items.is_empty() {
                let mut neighbor = data.clone();
                neighbor["cursor"] = next["id"].clone();
                return page(db, &neighbor, now);
            }
            result["newer"] = next["id"].clone();
        }
        items
    };
    for row in &mut stories {
        let mut story: Value =
            serde_json::from_str(row["data"].as_str().context("Invalid story.")?)?;
        story
            .as_object_mut()
            .context("Invalid story.")?
            .remove("lesson");
        for key in ["id", "rating"] {
            story[key] = row[key].clone();
        }
        for key in ["saved", "idea_saved"] {
            story[key] = (row[key] == 1).into();
        }
        *row = story;
    }
    if stories.iter().any(|s| s["area"] == "Collie") {
        result["collie_checkout"] = research::checkout()
            .unwrap_or_default()
            .to_string_lossy()
            .as_ref()
            .into();
    }
    result["stories"] = Value::Array(stories);
    Ok(result)
}

fn request(db: &mut Connection, data: &Value) -> Result<(Value, Option<String>)> {
    let action = data["action"].as_str().unwrap_or_default();
    let tx = db.transaction_with_behavior(if action == "read" {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    })?;
    let now = Timestamp::now().as_second();
    let mut start = None;
    match action {
        "read" => (),
        "generate" => {
            let run = latest(&tx)?;
            if !running(&run, now) && data["run"] == run["id"].as_str().unwrap_or_default() {
                let id = Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO engineering_runs(id,started) VALUES(?,?)",
                    params![id, now],
                )?;
                start = Some(id);
            } else if Sources::requested(data) {
                anyhow::bail!("The engineering brief changed. Reload before using these sources.");
            }
        }
        "saved" | "idea_saved" | "rating" => {
            let invalid = "Invalid story action.";
            let id = data["story"].as_i64().filter(|n| *n > 0).context(invalid)?;
            let value = data["value"].as_i64().context(invalid)?;
            ensure!(
                matches!(value, 0 | 1) || (action == "rating" && value == -1),
                invalid
            );
            if action == "idea_saved" && value == 1 {
                let ok:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM engineering_stories WHERE id=? AND length(json_extract(data,'$.idea'))>0)",[id],|r|r.get(0))?;
                ensure!(ok, "This story has no recommendation.");
            }
            ensure!(
                tx.execute(
                    &format!("UPDATE engineering_stories SET {action}=? WHERE id=?"),
                    [value, id]
                )? == 1,
                "Story unavailable."
            );
        }
        _ => anyhow::bail!("Unknown engineering action."),
    }
    let result = page(&tx, data, now)?;
    tx.commit()?;
    Ok((result, start))
}

fn finish(root: &Path, id: &str, research: Result<research::Edition>) -> Result<()> {
    let _publication = PUBLICATION.lock().unwrap_or_else(|e| e.into_inner());
    let mut db = open(root)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if latest(&tx)?["id"] != id {
        return Ok(());
    }
    let now = Timestamp::now().as_second();
    let mut published = None;
    let (message, title, level) = match research {
        Ok(edition) => {
            if publish::save(&tx, edition, now)? {
                published = Some(tx.query_row(
                    "SELECT max(id) FROM engineering_editions",
                    [],
                    |row| row.get::<_, i64>(0),
                )?);
                ("", "Engineering brief ready", "success")
            } else {
                (
                    "No new stories worth adding. Your last edition is unchanged.",
                    "Engineering brief checked",
                    "info",
                )
            }
        }
        Err(ref e) if research::message(e) == research::CANCELLED => {
            (research::CANCELLED, "Engineering brief cancelled", "info")
        }
        Err(ref e) => (
            research::message(e),
            "Engineering brief unavailable",
            "warning",
        ),
    };
    tx.execute(
        "UPDATE engineering_runs SET finished=?,message=? WHERE id=?",
        params![now, message, id],
    )?;
    let body = if message.is_empty() {
        "Open Engineering in Today to read it."
    } else {
        message
    };
    tx.execute("INSERT INTO brief_events(id,title,body,level,at,publication) VALUES(?,?,?,?,?,'engineering')",
        params![Uuid::new_v4().simple().to_string(),title,body,level,now])?;
    tx.execute("DELETE FROM brief_events WHERE id IN (SELECT id FROM brief_events ORDER BY at DESC,rowid DESC LIMIT -1 OFFSET 100)",[])?;
    tx.commit()?;
    if let Some(edition) = published
        && let Err(error) = workflows::record_edition(root, id, edition)
    {
        eprintln!("Could not link published engineering edition: {error}");
    }
    Ok(())
}

pub(super) async fn handle(
    service: &Service,
    feed: Feed,
    req: Request,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(req.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let headers = req.headers().clone();
    let data = match commands::read_object(req).await {
        Ok(data) => data,
        Err(r) => return Ok(r),
    };
    let mut ready = service.workflows_ready.subscribe();
    if data["action"] == "generate"
        && !matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), ready.wait_for(|v| *v)).await,
            Ok(Ok(_))
        )
    {
        return Ok(snapshot::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Trails is starting. Generate again when ready.",
        ));
    }
    let root = service.root.clone();
    spawn_blocking(move || -> Result<Response> {
        let selected = if Sources::requested(&data) {
            if data["action"] != "generate" {
                return Ok(snapshot::error(
                    StatusCode::CONFLICT,
                    "Only Generate accepts research sources.",
                ));
            }
            match Sources::selected(&root, &data, Timestamp::now().as_second()) {
                Ok(sources) => sources,
                Err(error) => return Ok(snapshot::error(StatusCode::CONFLICT, &error.to_string())),
            }
        } else {
            None
        };
        let publication = PUBLICATION.lock().unwrap_or_else(|e| e.into_inner());
        let (mut page, start) = match request(&mut open(&root)?, &data) {
            Ok(value) => value,
            Err(e) => return Ok(snapshot::error(StatusCode::CONFLICT, &e.to_string())),
        };
        let pending = start.map(|id| {
            let result = research::begin(&root, &id, selected);
            (id, result)
        });
        if *ready.borrow()
            && let Err(error) = workflows::engineering_links(&root, &mut page)
        {
            eprintln!("Could not load engineering Trail links: {error}");
        }
        drop(publication);
        if pending.is_some()
            || matches!(
                data["action"].as_str(),
                Some("saved" | "idea_saved" | "rating")
            )
        {
            feed.refresh_workspace(collie_protocol::Workspace::Engineering);
        }
        if let Some((id, pending)) = pending {
            tokio::spawn(async move {
                let result = match pending {
                    Ok(job) => research::generate(&root, job).await,
                    Err(error) => Err(error),
                };
                let saved = spawn_blocking(move || {
                    finish(&root, &id, result).or_else(|e| finish(&root, &id, Err(e)))
                })
                .await;
                if !matches!(saved, Ok(Ok(()))) {
                    eprintln!("Could not record Engineering Brief completion.");
                }
                feed.refresh_workspace(collie_protocol::Workspace::Engineering);
                feed.wake();
            });
        }
        snapshot::response(serde_json::to_vec(&page)?, &headers, Representation::Legacy)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
