//! Resolve an explicit conversation without requiring a Rex terminal.
//! Check that it is live in the same transaction as the mutation.
use super::{Action, active_agent};
use crate::{
    commands::{self, links},
    database, projection, rex,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::json;

pub(super) async fn run(db: &mut Connection, action: Action) -> Result<()> {
    let conversation = match &action {
        Action::LinkPr { conversation, .. }
        | Action::Link { conversation, .. }
        | Action::Links { conversation }
        | Action::Rename { conversation, .. } => conversation.as_deref().filter(|s| !s.is_empty()),
        _ => unreachable!(),
    };
    let address = if conversation.is_none() {
        Some(rex::terminal().await?)
    } else {
        None
    };
    let tx = db.transaction_with_behavior(if matches!(action, Action::Links { .. }) {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    })?;
    database::check(&tx)?;
    let agent = if let Some(id) = conversation {
        tx.query_row(
            "SELECT id FROM agent_sessions WHERE agent_id=? AND archived_at IS NULL",
            [id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .with_context(|| format!("No live Claude or Codex session runs conversation {id}."))?
    } else {
        let [session, block] = address.unwrap();
        active_agent(&tx, &session, &block)?.context(
            if matches!(action, Action::LinkPr { .. }) {
                "The selected terminal has no live Claude or Codex session."
            } else {
                "This terminal has no live Claude or Codex session."
            },
        )?
    };
    let error = match action {
        Action::LinkPr {
            pr, remove, review, ..
        } => links::pull(&tx, &agent, &json!({"pr":pr,"remove":remove}), review)?,
        Action::Rename { name, .. } => commands::rename(&tx, &agent, &name)?,
        Action::Link {
            url, remove: true, ..
        } => {
            let url = links::normalize(&url).map_err(anyhow::Error::msg)?;
            ensure!(
                tx.execute(
                    "DELETE FROM task_links WHERE agent=? AND url=?",
                    params![agent, url]
                )? > 0,
                "That link is not kept with this task."
            );
            None
        }
        Action::Link { url, label, .. } => links::task(
            &tx,
            &agent,
            &json!({"url":url,"label":label}),
            jiff::Timestamp::now().as_second(),
        )?,
        Action::Links { .. } => {
            let rows = projection::rows(
                &tx,
                "SELECT label,url FROM task_links WHERE agent=? ORDER BY created,id",
                [agent],
            )?;
            tx.commit()?;
            for row in rows {
                let title = projection::waits::label(&row["label"], &row["url"]);
                println!(
                    "{}\t{}",
                    title.as_str().unwrap_or_default(),
                    row["url"].as_str().unwrap_or_default()
                );
            }
            return Ok(());
        }
        _ => unreachable!(),
    };
    if let Some(message) = error {
        anyhow::bail!(message)
    }
    tx.commit()?;
    Ok(())
}
