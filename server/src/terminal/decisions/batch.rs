//! Private answers live outside the agent-readable discussion. Only explicit
//! submission writes user messages, all in the HTTP command's transaction.
use super::{Action, active_agent, apply, message, read};
use anyhow::{Context, Result, ensure};
use collie_protocol::reference::{Entity, Reference};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;

/// Install the optional inbox tables only on server startup. The base schema
/// remains readable by older launchers and rollback releases.
pub(crate) fn initialize(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(include_str!("inbox.sql"))?;
    tx.prepare("SELECT question,agent,revision,token,answer,choice FROM decision_drafts LIMIT 0")?;
    tx.prepare("SELECT batch,agent,question,revision,state FROM inbox_items LIMIT 0")?;
    tx.commit()?;
    Ok(())
}

pub(super) fn submit(db: &Connection, id: &str, data: &Value, mode: &str) -> Result<()> {
    let agent = data["agent"].as_str().context("Missing agent")?;
    let revision = data["revision"].as_u64().context("Missing revision")?;
    let row = read(db, id, agent)?;
    ensure!(
        row["closed"] == false
            && row["decision"]["revision"] == revision
            && row["decision"]["state"] == "open",
        "Decision changed. Refresh the inbox."
    );
    // Compare the whole set, including edits from another device. A stale
    // final click must never release an answer the user has not seen.
    let mut query = db.prepare(
        "SELECT q.id,json_extract(d.value,'$.decision.revision'),s.token,s.answer
        FROM active_questions q JOIN question_details d ON d.question=q.id
        LEFT JOIN decision_drafts s ON s.question=q.id AND s.agent=q.agent
        AND s.revision=json_extract(d.value,'$.decision.revision')
        WHERE q.agent=? AND q.resolved IS NULL AND q.kind='question'
        AND json_extract(d.value,'$.decision.state') IN ('open','follow_up')",
    )?;
    let mut expected = json!({});
    let mut saved = Vec::new();
    let mut rows = query.query([agent])?;
    while let Some(r) = rows.next()? {
        let key: String = r.get(0)?;
        let rev: u64 = r.get(1)?;
        let token: Option<String> = r.get(2)?;
        expected[&key] = json!([rev, token]);
        if token.is_some() && key != id {
            saved.push((key, rev, r.get::<_, String>(3)?));
        }
    }
    ensure!(
        data["roster"] == expected,
        "Answers changed on another device or a question changed. Review this session again."
    );
    let text = data["text"].as_str().unwrap_or_default().trim();
    if mode == "stage" {
        let answer = message(text)?;
        let choice = data["choice"].as_str();
        ensure!(
            choice.is_none_or(|c| !c.is_empty() && answer.starts_with(c)),
            "Invalid saved choice"
        );
        db.execute(
            "INSERT OR REPLACE INTO decision_drafts VALUES(?,?,?,lower(hex(randomblob(16))),?,?)",
            params![id, agent, revision, answer, choice],
        )?;
        return Ok(());
    }
    if mode == "finish" {
        ensure!(
            saved.len() + 1 == expected.as_object().unwrap().len(),
            "Other questions are still open."
        );
    }
    if !text.is_empty() {
        saved.push((id.to_string(), revision, message(text)?.to_owned()));
    } else {
        ensure!(
            mode == "now" && expected[id][1].is_null() && !saved.is_empty(),
            "Enter an answer first."
        );
    }
    for (key, rev, answer) in saved {
        apply(db, &key, agent, rev, Action::Send(&answer))?;
    }
    Ok(())
}

// A reference records immutable membership, never a moving query for all
// outstanding decisions. Store revisions, not another copy of user text.
pub(crate) fn reserve(db: &Connection, agent: &str, requests: &[(String, i64)]) -> Result<String> {
    let batch: String = db.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
    for (id, rev) in requests {
        let inserted = db.execute(
            "INSERT INTO inbox_items (batch,agent,question,revision,state)
             SELECT ?1,?2,?3,?4,json_extract(value,'$.decision.state')
             FROM question_details WHERE question=?3 AND json_extract(value,'$.decision.revision')=?4",
            params![batch, agent, id, rev],
        )?;
        ensure!(inserted == 1, "Decision changed");
    }
    Ok(batch)
}

fn members(db: &Connection, batch: &str) -> Result<Vec<(String, String, u64, String)>> {
    let mut stmt = db.prepare(
        "SELECT agent,question,revision,state FROM inbox_items WHERE batch=? ORDER BY rowid",
    )?;
    let rows = stmt
        .query_map([batch], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(!rows.is_empty(), "Unknown inbox batch");
    Ok(rows)
}

pub(crate) fn inspect(db: &mut Connection, batch: &str) -> Result<Vec<Value>> {
    let tx = db.transaction()?;
    let mut items = vec![];
    for (owner, id, rev, state) in members(&tx, batch)? {
        let row = read(&tx, &id, &owner)?;
        let thread = &row["decision"];
        if row["closed"] == true || thread["revision"] != rev || thread["state"] != state {
            items.push(json!({"id":id,"state":"no_longer_pending"}));
            continue;
        }
        items.push(json!({"id":id,"revision":rev,"state":state,"question":row["question"],"context":row["context"],
            "response":thread["messages"].as_array().and_then(|m|m.last()).map(|m|&m["text"])}));
    }
    Ok(items)
}

pub(crate) fn ack(root: &Path, db: &mut Connection, address: [String; 2], url: &str) -> Result<()> {
    let Some(Reference {
        host,
        entity: Entity::Inbox(batch),
    }) = Reference::parse(url)
    else {
        anyhow::bail!("Supply a Collie inbox reference")
    };
    ensure!(
        host == crate::host::reference_id(root)?,
        "Wrong Collie host"
    );
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let agent = active_agent(&tx, &address[0], &address[1])?.context("No active conversation")?;
    let mut count = 0;
    for (owner, id, rev, state) in members(&tx, batch)? {
        ensure!(agent == owner, "This batch belongs to a different session");
        if state == "answered" {
            apply(&tx, &id, &agent, rev, Action::Ack)?;
            count += 1;
        }
    }
    ensure!(count > 0, "No answers to acknowledge");
    tx.commit()?;
    println!("Acknowledged {count} answers");
    Ok(())
}
