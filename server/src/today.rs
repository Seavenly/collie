//! Today reads and decisions share the same ranking and count publication.
//! A background refresh must never consume an interrupted Git write receipt.
mod checkout;
mod document;
pub(crate) mod edit;
mod journal;
mod splice;
mod triage;

use crate::{
    Service,
    attention::Feed,
    brief, commands, database,
    notes::{self, inbox},
    snapshot::{self, Representation},
};
use anyhow::{Context, Result, ensure};
use axum::{
    extract::Request,
    http::{Method, StatusCode, header},
    response::Response,
};
use collie_protocol::Workspace;
use jiff::Zoned;
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::task::spawn_blocking;

fn open(root: &Path) -> Result<Connection> {
    let db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    database::check(&db)?;
    Ok(db)
}

fn project(
    db: &mut Connection,
    settings: &notes::Settings,
    now: &Zoned,
    requested: Option<&str>,
    action: Option<&Value>,
    counts_only: bool,
) -> Result<Value> {
    let today = now.date();
    let date = today.to_string();
    let shown = requested
        .map(brief::document::date)
        .transpose()?
        .unwrap_or(today);
    let day = shown.to_string();
    let Some(root) = settings.root.as_deref() else {
        ensure!(
            action.is_none(),
            "Configure a notes directory on the Rex host first."
        );
        db.execute("DELETE FROM today_counts WHERE id=1", [])?;
        return Ok(json!({"configured":false,"today":date,"day":day,"days":[date]}));
    };
    let scope = notes::scope(root);
    let policy = triage::Policy::read(&settings.options)?;
    let mut write_issue = None;
    let mut result = if counts_only {
        if db
            .prepare("SELECT 1 FROM today_note_intents WHERE root=?")?
            .exists([&scope])?
        {
            return Ok(Value::Null);
        }
        journal::Outcome::default()
    } else {
        journal::recover(db, root, &scope).unwrap_or_else(|e| {
            write_issue = Some(e.to_string());
            journal::Outcome::default()
        })
    };
    let writes = settings.options["inbox_git"] == true;
    let branch = if writes {
        match checkout::Branch::current(root, &scope)
            .and_then(|branch| branch.adopt(db).map(|()| branch))
        {
            Ok(branch) => Some(branch),
            Err(e) => {
                write_issue.get_or_insert(e.to_string());
                None
            }
        }
    } else {
        None
    };
    if branch
        .as_ref()
        .is_none_or(|b| result.receipt["branch"] != b.name)
    {
        result = journal::Outcome::default();
    }
    let pending = if let Some(b) = &branch
        && write_issue.is_some()
    {
        use rusqlite::OptionalExtension;
        db.query_row(
            "SELECT mutation FROM today_note_intents WHERE root=? AND branch=?",
            [&scope, &b.name],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(|s| serde_json::from_str(&s))
        .transpose()?
    } else {
        None
    };
    let agents = if counts_only {
        Default::default()
    } else {
        document::agents(db)?
    };
    let brief = document::read(root, &day, &agents);
    let current = (shown != today).then(|| document::read(root, &date, &agents));
    let items = current.as_ref().unwrap_or(&brief)["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let (mut content, issue) = match inbox::contents(root) {
        Ok(body) => (Some(body), None),
        Err(e) if document::missing(&e) => (None, Some("No inbox at wiki/inbox.md.".to_owned())),
        Err(e) => (None, Some(format!("Could not read the inbox. {e}"))),
    };
    let (run, hold) = brief::today(db, &scope, now)?;
    let stamp = now.timestamp().as_second();
    let mut action = action;
    let (triage, revision) = loop {
        let revision = branch
            .as_ref()
            .and_then(|b| b.revision(content.as_deref(), items));
        let inbox = content.as_deref().map(inbox::parse).unwrap_or_default();
        let slice = triage::Day {
            scope: &scope,
            today,
            now: stamp,
            inbox: &inbox,
            brief: items,
            issue: issue.as_deref(),
            hold,
            branch: branch.as_ref(),
            pending: pending.as_ref(),
            policy,
        };
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut triage = slice.project(&tx)?;
        if let Some(action) = action.take() {
            ensure!(
                action["day"] == date,
                "The host day changed. Refresh Today before making another decision."
            );
            ensure!(
                action["scope"] == scope,
                "The notes directory changed. Refresh Today before making another decision."
            );
            let kind = action["action"].as_str().unwrap_or_default();
            let undo = triage["history"].as_array().unwrap().iter().find(|a| {
                kind == "undo"
                    && !a["undo_token"].is_null()
                    && a["undo_token"] == action["item"]
                    && !a["commit"].is_null()
            });
            if kind == "undo"
                && undo.is_none()
                && let Some(b) = &branch
                && let Some(token) = action["item"].as_str()
            {
                use rusqlite::OptionalExtension;
                let prior=tx.query_row("SELECT json_extract(edit,'$.branch') FROM today_note_edits WHERE token=? LIMIT 1",
                    [token],|r|r.get::<_,Option<String>>(0)).optional()?.flatten();
                if let Some(name) = prior {
                    ensure!(
                        name == b.name,
                        "Switch back to {} to undo this inbox save.",
                        name.trim_start_matches("refs/heads/")
                    );
                }
            }
            if matches!(kind, "done_git" | "drop_git" | "keep") || undo.is_some() {
                if let Some(error) = write_issue {
                    anyhow::bail!(error);
                }
                let branch = branch
                    .as_ref()
                    .context("Inbox commits are disabled on the Rex host.")?;
                ensure!(
                    revision.is_some()
                        && (kind == "undo"
                            || action["inbox_revision"].as_str() == revision.as_deref()),
                    "The notes or brief changed. Refresh Today before committing."
                );
                tx.commit()?;
                let save = journal::Save {
                    root,
                    scope: &scope,
                    branch,
                    content: content.as_deref().context("Missing inbox.")?,
                    day: &date,
                    now: stamp,
                };
                result = save.write(db, &triage, action, undo)?;
                content = Some(inbox::contents(root)?);
                continue;
            }
            result.restored = slice.decide(&tx, &triage, action)?;
            triage = slice.project(&tx)?;
        }
        slice.publish(&tx, &triage)?;
        tx.commit()?;
        break (triage, revision);
    };
    if counts_only {
        return Ok(Value::Null);
    }
    let (days, listing) = match document::days(root, &date) {
        Ok(days) => (days, None),
        Err(e) => (
            std::collections::BTreeSet::from([date.clone()]),
            Some(format!("Could not list briefs. {e}")),
        ),
    };
    Ok(
        json!({"configured":true,"scope":scope,"notes_cwd":root,"inbox_context":true,"notes_editor":true,
        "inbox_revision":revision,"inbox_write_issue":write_issue,"inbox_receipt":result.receipt,
        "today":date,"day":day,"days":days,"day_label":format!("{} {}",shown.strftime("%a %b"),shown.day()),
        "weekday":shown.strftime("%a").to_string(),"clock":{"at":stamp.div_euclid(60)*60,"label":now.strftime("%H:%M").to_string()},
        "brief":brief,"brief_run":run,"triage":triage,"issue":listing,"restored_item":result.restored}),
    )
}

fn refresh(root: &Path) -> Result<()> {
    let mut db = open(root)?;
    let now = Zoned::now();
    match notes::settings() {
        Ok(settings) => project(&mut db, &settings, &now, None, None, true).map(|_| ()),
        Err(e) => triage::store(
            &db,
            now.date(),
            None,
            [0; 4],
            Some(&e.to_string()),
            now.timestamp().as_second(),
        ),
    }
}

pub(super) fn start(service: Service) {
    let Service { root, today, .. } = service;
    tokio::spawn(async move {
        loop {
            let guard = today.clone().lock_owned().await;
            let root = root.clone();
            match spawn_blocking(move || {
                let _guard = guard;
                refresh(&root)
            })
            .await
            {
                Ok(Ok(())) => (),
                Ok(Err(e)) => eprintln!("Today counts failed: {e}"),
                Err(e) => eprintln!("Today counts task stopped: {e}"),
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

pub(super) async fn handle(
    service: &Service,
    feed: Feed,
    request: Request,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    if request.headers().contains_key(header::TRANSFER_ENCODING) {
        return Err(StatusCode::LENGTH_REQUIRED);
    }
    let headers = request.headers().clone();
    let writing = request.method() == Method::POST;
    let requested =
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
            .find(|(key, value)| key == "date" && !value.is_empty())
            .map(|(_, value)| value.into_owned());
    let action = if writing {
        match commands::read_object(request).await {
            Ok(v) => Some(v),
            Err(r) => return Ok(r),
        }
    } else {
        None
    };
    let guard = service.today.clone().lock_owned().await;
    let root = service.root.clone();
    spawn_blocking(move || -> Result<_> {
        let _guard = guard;
        let read = || -> Result<_> {
            let mut db = open(&root)?;
            let settings = notes::settings()?;
            let requested = match action.as_ref().map(|a| &a["date"]) {
                None => requested.as_deref(),
                Some(Value::Null) => None,
                Some(v) => Some(v.as_str().context("Use a date as YYYY-MM-DD.")?),
            };
            project(
                &mut db,
                &settings,
                &Zoned::now(),
                requested,
                action.as_ref(),
                false,
            )
        };
        match read() {
            Err(e) => Ok(snapshot::error(StatusCode::CONFLICT, &e.to_string())),
            Ok(value) => {
                if writing {
                    feed.refresh_workspace(Workspace::Today);
                    feed.wake();
                }
                snapshot::response(
                    serde_json::to_vec(&value)?,
                    &headers,
                    if writing {
                        Representation::Legacy
                    } else {
                        Representation::Conditional
                    },
                )
            }
        }
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
