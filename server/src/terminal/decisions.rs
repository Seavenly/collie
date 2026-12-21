//! An explicit decision belongs to one conversation. The existing question row
//! carries its identity and lifetime. Its details carry a revisioned dialogue.
use super::active_agent;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(clap::Args)]
pub(super) struct Decision {
    /// The ID printed by ask --decision
    id: String,
    /// Wait for a message or closure, without holding a transaction
    #[arg(long, default_value_t=0, value_parser=clap::value_parser!(u64).range(0..=3600))]
    wait: u64,
    /// Required for any change. Use the revision from the latest read.
    #[arg(long)]
    revision: Option<u64>,
    /// Respond to a follow-up or clarify the question
    #[arg(long, group = "change", requires = "revision")]
    reply: Option<String>,
    /// Record the user's answer from the main conversation
    #[arg(long, group = "change", requires = "revision")]
    answer: Option<String>,
    /// Acknowledge the exact pending answer after reading it
    #[arg(long, group = "change", requires = "revision")]
    ack: bool,
    #[arg(long, group = "change", requires = "revision")]
    withdraw: bool,
    #[arg(long, group = "change", requires = "revision")]
    supersede: bool,
}

fn read(db: &Connection, id: &str, agent: &str) -> Result<Value> {
    let (body, details, closed): (String, String, bool) = db
        .query_row(
            "SELECT q.body,d.value,q.resolved IS NOT NULL FROM active_questions q
         JOIN question_details d ON q.id=d.question
         WHERE q.id=? AND q.agent=? AND q.kind='question'",
            [id, agent],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .context("That request is not in this active conversation.")?;
    let mut value: Value = serde_json::from_str(&details)?;
    ensure!(
        value["decision"]["revision"].is_u64(),
        "Use the original terminal for this request."
    );
    value["id"] = id.into();
    value["question"] = body.into();
    value["closed"] = closed.into();
    Ok(value)
}

fn message(text: &str) -> Result<&str> {
    let text = text.trim();
    ensure!(
        !text.is_empty() && text.chars().count() <= 2048 && !text.contains('\0'),
        "Enter 1–2,048 characters."
    );
    Ok(text)
}

// All callers hold an immediate transaction. A delayed click can never decide
// a newer question, acknowledge an unread message, or overwrite a chat answer.
fn change(
    db: &Connection,
    id: &str,
    agent: &str,
    revision: u64,
    action: &str,
    text: &str,
) -> Result<()> {
    let mut row = read(db, id, agent)?;
    ensure!(
        row["closed"] == false && row["decision"]["revision"] == revision,
        "This decision changed. Read it again."
    );
    let thread = &mut row["decision"];
    let current = thread["state"].as_str().unwrap_or_default().to_owned();
    let state = current.as_str();
    let next = match (action, state) {
        ("ask", "open") => "follow_up",
        ("send", "open") => "answered",
        ("reply", "follow_up" | "open") => "open",
        ("ack", "answered") | ("answer", "open" | "follow_up") => "accepted",
        ("withdraw", "open" | "follow_up") => "withdrawn",
        ("supersede", "open" | "follow_up") => "superseded",
        ("dismiss", "open") => "dismissed",
        _ => anyhow::bail!(
            "A response is pending or this decision has closed. Refresh before continuing."
        ),
    };
    let now = jiff::Timestamp::now().as_second();
    let history = thread["messages"]
        .as_array_mut()
        .context("Invalid discussion")?;
    if matches!(action, "ask" | "send" | "reply" | "answer") {
        let body = message(text)?;
        ensure!(
            history.len() < 60 || matches!(action, "send" | "answer") || state == "follow_up",
            "Continue this discussion in the terminal."
        );
        history
            .push(json!({"role":if action=="reply" {"agent"} else {"user"},"text":body,"at":now}));
    }
    if next == "accepted" {
        let answer = history
            .last()
            .and_then(|m| m["text"].as_str())
            .context("No answer to acknowledge.")?;
        db.execute(
            "INSERT INTO question_answers VALUES(?,?)",
            params![id, answer],
        )?;
    }
    if matches!(next, "accepted" | "withdrawn" | "superseded" | "dismissed") {
        db.execute(
            "UPDATE questions SET resolved=? WHERE id=? AND resolved IS NULL",
            params![now, id],
        )?;
    }
    thread["state"] = next.into();
    thread["revision"] = (revision + 1).into();
    db.execute(
        "UPDATE question_details SET value=json_set(value,'$.decision',json(?)) WHERE question=?",
        params![thread.to_string(), id],
    )?;
    Ok(())
}

pub(crate) fn submit(db: &Connection, id: &str, data: &Value) -> Result<()> {
    let kind = data["action"].as_str().unwrap_or_default();
    ensure!(
        matches!(kind, "send" | "ask" | "dismiss"),
        "Unsupported decision action."
    );
    change(
        db,
        id,
        data["agent"].as_str().context("Missing agent")?,
        data["revision"].as_u64().context("Missing revision")?,
        kind,
        data["text"].as_str().unwrap_or_default(),
    )
}

pub(super) async fn run(db: &mut Connection, address: [String; 2], args: Decision) -> Result<()> {
    let owner = || "This terminal has no active conversation.";
    let agent = active_agent(db, &address[0], &address[1])?.with_context(owner)?;
    let update = if let Some(reply) = args.reply {
        Some(("reply", reply))
    } else if let Some(answer) = args.answer {
        Some(("answer", answer))
    } else if args.ack {
        Some(("ack", String::new()))
    } else if args.withdraw {
        Some(("withdraw", String::new()))
    } else if args.supersede {
        Some(("supersede", String::new()))
    } else {
        None
    };
    if let Some((kind, text)) = update {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            active_agent(&tx, &address[0], &address[1])?.as_ref() == Some(&agent),
            "Conversation changed."
        );
        change(
            &tx,
            &args.id,
            &agent,
            args.revision.context("Supply --revision")?,
            kind,
            &text,
        )?;
        tx.commit()?;
    }
    let start = Instant::now();
    loop {
        let tx = db.transaction()?;
        ensure!(
            active_agent(&tx, &address[0], &address[1])?.as_ref() == Some(&agent),
            "Conversation changed."
        );
        let value = read(&tx, &args.id, &agent)?;
        tx.commit()?;
        if value["closed"] == true
            || value["decision"]["state"] != "open"
            || start.elapsed() >= Duration::from_secs(args.wait)
        {
            println!("{value}");
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

pub(super) fn pending(db: &Connection, agent: &str) -> Result<Vec<String>> {
    let mut stmt=db.prepare("SELECT q.id,json_extract(d.value,'$.decision.state'),json_extract(d.value,'$.decision.revision')
        FROM active_questions q JOIN question_details d ON q.id=d.question
        WHERE q.agent=? AND q.resolved IS NULL AND json_extract(d.value,'$.decision') IS NOT NULL ORDER BY q.created LIMIT 20")?;
    Ok(stmt
        .query_map([agent], |r| {
            Ok(format!(
                "{} {} revision {}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u64>(2)?
            ))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn interactive(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.prepare("SELECT 1 FROM question_details WHERE question=? AND json_extract(value,'$.decision') IS NOT NULL")?.exists([id])?)
}

pub(super) fn dependency(
    db: &mut Connection,
    address: [String; 2],
    reference: &str,
    remove: bool,
    reason: &str,
) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let agent =
        active_agent(&tx, &address[0], &address[1])?.context("Select a tracked session.")?;
    let other = super::session::resolve(&tx, reference)?;
    let target = other["id"].as_str().context("Unknown session.")?;
    ensure!(agent != target, "A session cannot depend on itself.");
    ensure!(
        remove || !reason.trim().is_empty(),
        "Explain why this session is waiting with --reason."
    );
    ensure!(
        reason.chars().count() <= 320,
        "Keep the reason to 320 characters."
    );
    // Optional extension, readable by older hosts without a schema upgrade.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS collie_dependencies(
        owner TEXT NOT NULL, prerequisite TEXT NOT NULL, reason TEXT NOT NULL,
        PRIMARY KEY(owner,prerequisite)) WITHOUT ROWID;",
    )?;
    if remove {
        tx.execute(
            "DELETE FROM collie_dependencies WHERE owner=? AND prerequisite=?",
            params![agent, target],
        )?;
    } else {
        ensure!(!tx.prepare("WITH RECURSIVE parents(id) AS (SELECT ?1 UNION SELECT prerequisite FROM collie_dependencies JOIN parents ON owner=id)
            SELECT 1 FROM parents WHERE id=?2")?.exists([target,&agent])?,"That would create a dependency cycle.");
        tx.execute("INSERT INTO collie_dependencies VALUES(?,?,?) ON CONFLICT(owner,prerequisite) DO UPDATE SET reason=excluded.reason",params![agent,target,reason.trim()])?;
    }
    tx.commit()?;
    Ok(())
}
