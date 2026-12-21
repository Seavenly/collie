//! The caller holds the same immediate transaction as SessionStart and cleanup.
//! Run Rex from the blocking worker so disconnecting HTTP cannot cancel a close.
use crate::{rex, terminal::hooks};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

const VERIFY: &str = "Only a plain terminal can be closed with Rex Undo Close.";
const CONFIRM: &str = "Confirm the exact terminal before closing it.";
const CHANGED: &str = "The conversation changed. Reopen the close confirmation.";
const UNVERIFIED: &str = "Rex could not verify that terminal. Reopen the close confirmation.";

pub(crate) fn window(view: &Value, block: &str) -> Option<usize> {
    view["windows"].as_array()?.iter().position(|window| {
        window["layers"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|layer| layer["blocks"].as_array().into_iter().flatten())
            .any(|pane| {
                pane["block_id"] == block && pane["creator_name"] == "com.superlogical.terminal"
            })
    })
}

pub(crate) fn apply(db: &Connection, root: &Path, data: &Value) -> Result<()> {
    let address = [
        rex::target("session", data["session"].as_str())?,
        rex::target("block", data["block"].as_str())?,
    ];
    let [session, block] = &address;
    let verify = data
        .get("verify_only")
        .unwrap_or(&Value::Bool(false))
        .as_bool()
        .context(VERIFY)?;
    ensure!(
        !verify || (data.get("agent") == Some(&Value::Null) && data["background_viewer"] == false),
        VERIFY
    );
    let viewer = data["background_viewer"].as_bool().context(CONFIRM)?;
    let expected = match data.get("agent").context(CONFIRM)? {
        Value::Null => None,
        value => Some(
            value
                .as_str()
                .filter(|id| super::valid(id))
                .context(CONFIRM)?,
        ),
    };
    let owner = db
        .query_row(
            "SELECT id,background_viewer FROM agent_sessions
        WHERE session=? AND block=? AND archived_at IS NULL ORDER BY rowid DESC LIMIT 1",
            [session, block],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
        )
        .optional()?;
    ensure!(
        expected == owner.as_ref().map(|v| v.0.as_str()) && viewer == owner.is_some_and(|v| v.1),
        CHANGED
    );
    ensure!(
        !db.prepare(
            "SELECT 1 FROM task_cleanups WHERE completed IS NULL
        AND (agent=? OR (session,block)=(?,?))"
        )?
        .exists(params![expected, session, block])?,
        "Task cleanup is still running for this terminal."
    );
    let runtime = tokio::runtime::Handle::current();
    let view = runtime
        .block_on(rex::call("session.view", json!({"session_id":session})))
        .context(UNVERIFIED)?;
    let position = window(&view, block).context(UNVERIFIED)?;
    if verify {
        return Ok(());
    }
    if let Some(agent) = expected {
        // Validate and stage all writes before touching Rex. A failed Rex call
        // rolls them back. Every reopen/close pair gets a fresh generation.
        ensure!(archive(db, agent, &address, Some(position))?, CHANGED);
    }
    runtime.block_on(rex::call(
        "block.close",
        json!({"session_id":session,"block_id":block}),
    ))?;
    if expected.is_some()
        && let Err(error) = hooks::remove_markers(root, &address)
    {
        // Rex has already closed the pane. Keep the archive and resolved approvals.
        eprintln!("Could not retire terminal permission markers: {error}");
    }
    Ok(())
}

// External closes retain the last known slot. An explicit close supplies the
// current slot. Both paths must invalidate stale resume tickets and receipts.
pub(crate) fn archive(
    db: &Connection,
    agent: &str,
    address: &[String; 2],
    position: Option<usize>,
) -> Result<bool> {
    let now = jiff::Timestamp::now().as_second();
    let changed=db.execute("UPDATE agent_sessions SET window_position=coalesce(?1,window_position),
        archived_at=max(?2,last_archived_at+1),last_archived_at=max(?2,last_archived_at+1),
        resume_ticket=NULL,ticket_at=NULL WHERE id=?3 AND session=?4 AND block=?5 AND archived_at IS NULL",
        params![position,now,agent,address[0],address[1]])?;
    if changed == 1 {
        hooks::resolve_approvals(db, agent, address, now)?;
    }
    Ok(changed == 1)
}
