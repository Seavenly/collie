//! The projection and its owner commit together. The controller owns
//! cancellation, recovery and all writes. No independent worker is scheduled
//! by reading a nested Trail.
use super::*;

pub(super) fn sync(c: &Connection, run: &V, open: &Open) -> Result<()> {
    let stage = &run["assessment"];
    let Some(id) = stage["id"].as_str() else {
        return Ok(());
    };
    ensure!(
        assessment(id) && stage["owner"] == run["id"],
        "Invalid assessment owner"
    );
    let existing = c
        .query_row(
            "SELECT state,json_extract(body,'$.parent') FROM trail_runs WHERE id=?",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((_, owner)) = &existing {
        ensure!(run["id"] == *owner, "Assessment already owned");
    }
    let existing = existing.map(|(state, _)| state);
    if existing.as_deref() == Some("complete")
        || stage["state"] != "running" && existing.as_deref() == Some("failed")
    {
        return Ok(());
    }
    let state = if stage["state"] == "running" {
        label(&run["state"])
    } else {
        label(&stage["state"])
    };
    let title = label(&stage["title"]);
    let child = json!({"id":id,"program":"assessment","target":title,"parent":run["id"],"state":state,
        "story":run["story"],"head":stage["head"],"repo":run["repo"],"profile":run["profile"],
        "created":stage["created"],"updated":run["updated"],"revision":run["revision"],
        "stage":title,"summary":run["error"]});
    record(
        c,
        &child,
        if existing.is_none() {
            Change::Start
        } else {
            Change::Save
        },
    )?;
    if existing.is_none() {
        ensure!(!open.step.is_empty(), "Missing assessment slot");
        c.execute(
            "UPDATE trail_nodes SET body=json_set(body,'$.child',?) WHERE run=? AND key=?",
            params![id, label(&run["id"]), open.step],
        )?;
    }
    c.execute("UPDATE trail_nodes SET body=json_set(body,'$.state',?,'$.finished',?) WHERE run=? AND json_extract(body,'$.child')=?",
        params![state,(!matches!(state,"queued"|"running"|"waiting")).then(now),label(&run["id"]),id])?;
    Ok(())
}
