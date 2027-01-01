//! A proposal is a pending, expiring approval or a durable link to a run.
//! Keep transitions in the admission transaction. Neither another preview
//! nor a retry can extend an agent's invitation or replace its instructions.
use super::*;

pub(super) const LIFETIME: i64 = 15 * 60;

pub(super) fn stage(c: &Connection, draft: &V) -> Result<V> {
    c.execute(
        "DELETE FROM workflow_proposals WHERE run IS NULL AND expires<=?",
        [now()],
    )?;
    let count: i64 = c.query_row(
        "SELECT count(*) FROM workflow_proposals WHERE run IS NULL",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        count < 32,
        "Proposal inbox full. Dismiss unused plans before adding another."
    );
    c.execute(
        "INSERT INTO workflow_proposals(id,owner,expires,body) VALUES(?,?,?,?)",
        params![
            draft["proposal"].as_str(),
            draft["owner"].as_str(),
            draft["expires"].as_i64(),
            draft.to_string()
        ],
    )?;
    Ok(status(draft))
}

pub(super) fn status(draft: &V) -> V {
    json!({"proposal":draft["proposal"],"state":"awaiting approval","expires":draft["expires"],
        "profile":draft["profile"],"routes":draft["routes"],"calls":draft["calls"]})
}

pub(super) fn open(c: &Connection, id: &str) -> Result<V> {
    let row = c
        .query_row(
            "SELECT body,run,expires FROM workflow_proposals WHERE id=?",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?
        .context("Proposal expired or dismissed. Ask the conversation for a new plan.")?;
    let (body, run, expires) = row;
    if let Some(run) = run {
        return read(c, &run);
    }
    ensure!(
        expires > now(),
        "Proposal expired. Ask the conversation for a new plan."
    );
    let mut draft: V = serde_json::from_str(&body)?;
    draft["expires"] = json!(expires);
    draft["valid_for"] = json!((expires - now()).max(0));
    Ok(draft)
}

pub(super) fn claim(c: &Connection, run: &V) -> Result<()> {
    let Some(id) = run["proposal"].as_str() else {
        return Ok(());
    };
    let changed = c.execute(
        "UPDATE workflow_proposals SET run=?,body='{}'
         WHERE id=? AND run IS NULL AND expires>? AND owner=? AND json_extract(body,'$.receipt')=?",
        params![
            run["id"].as_str(),
            id,
            now(),
            run["owner"].as_str(),
            run["receipt"].as_str()
        ],
    )?;
    ensure!(
        changed == 1,
        "Proposal already handled or changed. Open Workflows to check its status."
    );
    Ok(())
}

pub(super) fn dismiss(c: &Connection, id: &str) -> Result<()> {
    let count = c.execute(
        "DELETE FROM workflow_proposals WHERE id=? AND run IS NULL",
        [id],
    )?;
    ensure!(
        count == 1,
        "This plan is no longer pending. Check recent runs."
    );
    Ok(())
}

pub(super) fn list(c: &Connection) -> Result<Vec<V>> {
    let mut stmt = c.prepare(
        "SELECT id,owner,json_extract(body,'$.program'),json_extract(body,'$.profile'),
         json_extract(body,'$.target'),expires,json_extract(body,'$.plan')
         FROM workflow_proposals WHERE run IS NULL AND expires>? ORDER BY rowid DESC LIMIT 32",
    )?;
    let mut plans = stmt
        .query_map([now()], |row| {
            Ok(json!({
                "id":row.get::<_,String>(0)?, "owner":row.get::<_,String>(1)?,
                "program":row.get::<_,String>(2)?, "profile":row.get::<_,String>(3)?,
                "target":row.get::<_,String>(4)?, "expires":row.get::<_,i64>(5)?,
                "plan":row.get::<_,Option<String>>(6)?
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    plans.extend(flock::plans(c)?);
    Ok(plans)
}

pub(super) fn pending(c: &Connection, snapshot: &mut V) -> Result<()> {
    for p in list(c)? {
        if let Some(agent) = snapshot["agents"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .find(|a| a["id"] == p["owner"] && a["workflow"].is_null())
        {
            agent["workflow"] = json!({"id":p["id"],"count":1,"title":"Review workflow plan"});
        }
    }
    Ok(())
}

// Only the chosen profile can change. Reload the original server-side body,
// never trust edits to the source, target, author or evidence from the client.
pub(super) fn reroute(root: &Path, c: &Connection, q: &V) -> Result<V> {
    let id = q["id"].as_str().context("Missing proposal")?;
    let mut original = open(c, id)?;
    ensure!(
        original["id"].is_null() && original["receipt"] == q["receipt"],
        "Plan changed. Reopen the proposal."
    );
    owner_live(root, original["owner"].as_str().context("Missing author")?)?;
    original["profile"] = q["profile"].clone();
    let mut draft = routed(c, &settings(c)?, &original)?;
    for key in [
        "definition",
        "manifest",
        "declaredRoles",
        "source",
        "roles",
        "program_version",
        "decisions",
        "target",
        "owner",
        "input",
        "focus",
        "plan",
        "delta",
    ] {
        ensure!(
            draft[key] == original[key],
            "Program changed. Ask the conversation for a new plan."
        );
    }
    verify_providers(&draft)?;
    let expires = original["expires"].as_i64().context("Missing deadline")?;
    seal(c, &mut draft, &original["pin"], expires)?;
    ensure!(c.execute("UPDATE workflow_proposals SET body=? WHERE id=? AND run IS NULL AND expires>? AND json_extract(body,'$.receipt')=?",
        params![draft.to_string(),id,now(),original["receipt"].as_str()])?==1,"Plan changed or expired");
    Ok(draft)
}
