//! An explicit decision belongs to one conversation. The existing question row
//! carries its identity and lifetime. Its details carry a revisioned dialogue.
pub(crate) mod batch;
mod details;
use super::active_agent;
use anyhow::{Context, Result, ensure};
pub(super) use details::Details;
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
    /// Reply with the full Chat-formatted Markdown explanation (up to 2,048 characters)
    #[arg(long, group = "change", requires = "revision")]
    reply: Option<String>,
    #[command(flatten)]
    edits: Edits,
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

#[derive(clap::Args, Default)]
struct Edits {
    /// Replace the question together with a reply
    #[arg(long, requires = "reply")]
    question: Option<String>,
    /// Replace the current context
    #[arg(long, requires = "reply")]
    context: Option<String>,
    /// Replace all choices. Repeat for each KEY=TEXT
    #[arg(
        long,
        requires = "reply",
        value_name = "KEY=TEXT",
        conflicts_with = "free_text"
    )]
    option: Vec<String>,
    /// Remove all choices and accept a free-text answer
    #[arg(long, requires = "reply", conflicts_with = "recommend")]
    free_text: bool,
    /// Recommend a key from the new or current choices
    #[arg(long, requires = "reply")]
    recommend: Option<String>,
}

impl Edits {
    fn apply(&self, row: &mut Value) -> Result<Vec<&'static str>> {
        let mut changed = Vec::new();
        if let Some(question) = &self.question {
            let question = question.trim();
            ensure!(
                !question.is_empty() && question.chars().count() <= 8192,
                "Supply a question of 1–8192 characters."
            );
            if row["question"] != question {
                row["question"] = question.into();
                changed.push("Question");
            }
        }
        if let Some(context) = &self.context {
            let context = message(context)?;
            if row["context"] != context {
                row["context"] = context.into();
                changed.push("Context");
            }
        }
        let mut groups = row["groups"].clone();
        if self.free_text || !self.option.is_empty() {
            groups = details::choice_groups(&self.option, self.recommend.as_deref())?;
        } else if let Some(key) = &self.recommend {
            let options = groups
                .pointer_mut("/0/options")
                .and_then(Value::as_array_mut)
                .context("Supply choices first.")?;
            ensure!(
                options.iter().any(|v| v["label"] == *key),
                "Unknown choice."
            );
            for opt in options {
                opt["recommended"] = (opt["label"] == *key).into();
            }
        }
        if groups != row["groups"] {
            if !self.option.is_empty() || self.free_text {
                changed.push("Choices");
            }
            let recommended = |g: &Value| {
                g[0]["options"]
                    .as_array()
                    .and_then(|opts| opts.iter().find(|v| v["recommended"] == true))
                    .map(|v| v["label"].clone())
            };
            if recommended(&groups) != recommended(&row["groups"]) {
                changed.push("Recommendation");
            }
            row["groups"] = groups;
        }
        Ok(changed)
    }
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
    // Transient delivery feedback is for the inbox, not agent discussion history.
    if let Some(thread) = value["decision"].as_object_mut() {
        thread.remove("delivery_wait");
    }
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

/// The transport chooses the permitted commands. Only replies can edit
/// a question, and acknowledging always uses the saved answer.
#[derive(Clone, Copy)]
enum Action<'a> {
    Ask(&'a str),
    Send(&'a str),
    Reply(&'a str, &'a Edits),
    Answer(&'a str),
    Ack,
    Withdraw,
    Supersede,
    Dismiss,
    Notify,
}

impl Action<'_> {
    fn next(self, state: &str) -> Result<&'static str> {
        Ok(match (self, state) {
            (Self::Ask(_), "open") => "follow_up",
            (Self::Send(_), "open") => "answered",
            (Self::Reply(..), "follow_up" | "open") => "open",
            (Self::Ack, "answered") | (Self::Answer(_), "open" | "follow_up") => "accepted",
            (Self::Withdraw, "open" | "follow_up") => "withdrawn",
            (Self::Supersede, "open" | "follow_up") => "superseded",
            (Self::Dismiss, "open") => "dismissed",
            _ => anyhow::bail!(
                "A response is pending or this decision has closed. Refresh before continuing."
            ),
        })
    }
}

// All callers hold an immediate transaction. A delayed click can never decide
// a newer question, acknowledge an unread message, or overwrite a chat answer.
fn apply(db: &Connection, id: &str, agent: &str, revision: u64, action: Action<'_>) -> Result<()> {
    let mut row = read(db, id, agent)?;
    ensure!(
        row["closed"] == false && row["decision"]["revision"] == revision,
        "This decision changed. Read it again."
    );
    if matches!(action, Action::Notify) {
        ensure!(
            matches!(
                row["decision"]["state"].as_str(),
                Some("answered" | "follow_up")
            ) && row["decision"]["delivery"].is_null(),
            "Already queued or no longer pending."
        );
        // Older saved responses have no delivery marker. Notify only on explicit
        // request, once for the owner's entire pending inbox, without replaying an answer.
        db.execute(
            "UPDATE question_details SET value=json_set(value,'$.decision.delivery','queued')
            WHERE question IN (SELECT id FROM active_questions WHERE agent=? AND resolved IS NULL)
            AND json_extract(value,'$.decision.state') IN ('answered','follow_up')
            AND json_extract(value,'$.decision.delivery') IS NULL",
            [agent],
        )?;
        return Ok(());
    }
    let changes = match action {
        Action::Reply(_, edits) => edits.apply(&mut row)?,
        _ => Vec::new(),
    };
    let thread = &mut row["decision"];
    let follow_up = thread["state"] == "follow_up";
    let next = action.next(thread["state"].as_str().unwrap_or_default())?;
    let now = jiff::Timestamp::now().as_second();
    let history = thread["messages"]
        .as_array_mut()
        .context("Invalid discussion")?;
    if let Action::Ask(text) | Action::Send(text) | Action::Reply(text, _) | Action::Answer(text) =
        action
    {
        let body = message(text)?;
        ensure!(
            history.len() < 60
                || matches!(action, Action::Send(_) | Action::Answer(_))
                || follow_up,
            "Continue this discussion in the terminal."
        );
        let mut entry = json!({"role":if matches!(action, Action::Reply(..)) {"agent"} else {"user"},"text":body,"at":now});
        if !changes.is_empty() {
            entry["changes"] = json!(changes);
        }
        history.push(entry);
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
    if matches!(action, Action::Ask(_) | Action::Send(_)) {
        thread["delivery"] = "queued".into();
    } else {
        thread.as_object_mut().unwrap().remove("delivery");
    }
    thread["state"] = next.into();
    thread["revision"] = (revision + 1).into();
    if changes.contains(&"Question") {
        db.execute(
            "UPDATE questions SET body=? WHERE id=?",
            params![row["question"].as_str(), id],
        )?;
    }
    for name in ["id", "question", "closed"] {
        row.as_object_mut().unwrap().remove(name);
    }
    db.execute(
        "UPDATE question_details SET value=? WHERE question=?",
        params![row.to_string(), id],
    )?;
    Ok(())
}

pub(super) fn workflow_answer(
    db: &Connection,
    id: &str,
    owner: &str,
    closing: bool,
) -> Result<Option<bool>> {
    let row = read(db, id, owner)?;
    let thread = &row["decision"];
    let revision = thread["revision"].as_u64().context("Missing revision")?;
    match thread["state"].as_str() {
        Some("open" | "follow_up") if closing => {
            apply(db, id, owner, revision, Action::Withdraw)?;
            Ok(None)
        }
        Some("open" | "follow_up") => Ok(None),
        Some("answered" | "accepted") if !closing => {
            let text = thread["messages"]
                .as_array()
                .and_then(|a| a.last())
                .and_then(|m| m["text"].as_str())
                .unwrap_or("")
                .trim();
            let choice = match text {
                "A" | "Run verification" | "A=Run verification" | "A - Run verification" => true,
                "B" | "Skip verification" | "B=Skip verification" | "B - Skip verification" => false,
                _ => anyhow::bail!("Unrecognized workflow choice. Check the conversation."),
            };
            if thread["state"] == "answered" {
                apply(db, id, owner, revision, Action::Ack)?;
            }
            Ok(Some(choice))
        }
        _ if closing => Ok(None),
        _ => anyhow::bail!("Verification decision closed"),
    }
}

pub(crate) fn submit(db: &Connection, id: &str, data: &Value) -> Result<()> {
    let text = data["text"].as_str().unwrap_or_default();
    let action = match data["action"].as_str() {
        Some(mode @ ("stage" | "finish" | "now")) => return batch::submit(db,id,data,mode),
        Some("ask") => Action::Ask(text),
        Some("send") => Action::Send(text),
        Some("dismiss") => Action::Dismiss,
        Some("notify") => Action::Notify,
        _ => anyhow::bail!("Unsupported decision action."),
    };
    apply(
        db,
        id,
        data["agent"].as_str().context("Missing agent")?,
        data["revision"].as_u64().context("Missing revision")?,
        action,
    )
}

/// Reserve before writing to Rex. Only a failure before the write may
/// requeue a batch. A later update must leave newer revisions untouched.
pub(crate) enum Delivery {
    Reserve,
    CancelBeforeSend,
    Notified,
}

pub(crate) fn delivery(
    db: &Connection,
    requests: &[(String, i64)],
    update: Delivery,
) -> Result<()> {
    let (from, to) = match update {
        Delivery::Reserve => ("queued", "uncertain"),
        Delivery::CancelBeforeSend => ("uncertain", "queued"),
        Delivery::Notified => ("uncertain", "notified"),
    };
    let mut statement = db.prepare(
        "UPDATE question_details SET value=json_set(json_remove(value,'$.decision.delivery_wait'),'$.decision.delivery',?1)
         WHERE question=?2 AND json_extract(value,'$.decision.revision')=?3
         AND json_extract(value,'$.decision.delivery')=?4",
    )?;
    for (id, revision) in requests {
        statement.execute(params![to, id, revision, from])?;
    }
    Ok(())
}

pub(super) async fn run(db: &mut Connection, address: [String; 2], args: Decision) -> Result<()> {
    let owner = || "This terminal has no active conversation.";
    let agent = active_agent(db, &address[0], &address[1])?.with_context(owner)?;
    let update = if let Some(reply) = &args.reply {
        Some(Action::Reply(reply, &args.edits))
    } else if let Some(answer) = &args.answer {
        Some(Action::Answer(answer))
    } else if args.ack {
        Some(Action::Ack)
    } else if args.withdraw {
        Some(Action::Withdraw)
    } else if args.supersede {
        Some(Action::Supersede)
    } else {
        None
    };
    if let Some(action) = update {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            active_agent(&tx, &address[0], &address[1])?.as_ref() == Some(&agent),
            "Conversation changed."
        );
        apply(
            &tx,
            &args.id,
            &agent,
            args.revision.context("Supply --revision")?,
            action,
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

pub(super) struct Pending {
    pub summaries: Vec<String>,
    pub follow_up: bool,
}

pub(super) fn pending(db: &Connection, agent: &str) -> Result<Pending> {
    let mut stmt=db.prepare("SELECT q.id,json_extract(d.value,'$.decision.state'),json_extract(d.value,'$.decision.revision')
        FROM active_questions q JOIN question_details d ON q.id=d.question
        WHERE q.agent=? AND q.resolved IS NULL AND json_extract(d.value,'$.decision') IS NOT NULL ORDER BY CASE json_extract(d.value,'$.decision.state') WHEN 'follow_up' THEN 0 WHEN 'answered' THEN 1 ELSE 2 END,q.created LIMIT 20")?;
    let mut follow_up = false;
    let summaries = stmt
        .query_map([agent], |r| {
            let state = r.get::<_, String>(1)?;
            follow_up |= state == "follow_up";
            Ok(format!("{} {state} revision {}", r.get::<_, String>(0)?, r.get::<_, u64>(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Pending { summaries, follow_up })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_transitions() {
        let edits = Edits::default();
        // Expected destinations by current state. Notify only changes
        // delivery metadata and never advances a decision revision.
        let states = ["open", "follow_up", "answered", "accepted"];
        for (action, expected) in [
            (Action::Ask("?"), ["follow_up", "", "", ""]),
            (Action::Send("A"), ["answered", "", "", ""]),
            (Action::Reply("R", &edits), ["open", "open", "", ""]),
            (Action::Answer("A"), ["accepted", "accepted", "", ""]),
            (Action::Ack, ["", "", "accepted", ""]),
            (Action::Withdraw, ["withdrawn", "withdrawn", "", ""]),
            (Action::Supersede, ["superseded", "superseded", "", ""]),
            (Action::Dismiss, ["dismissed", "", "", ""]),
        ] {
            for (state, next) in states.into_iter().zip(expected) {
                assert_eq!(action.next(state).unwrap_or_default(), next, "from {state}");
            }
        }
    }

    #[test]
    fn delivery_only_changes_the_reserved_revision() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../schema.sql"))?;
        let queued = json!({"decision":{"revision":2,"delivery":"queued"}});
        db.execute(
            "INSERT INTO question_details VALUES ('q',?)",
            [queued.to_string()],
        )?;
        let marker = || {
            db.query_row(
            "SELECT json_extract(value,'$.decision.delivery') FROM question_details WHERE question='q'",
            [], |r| r.get::<_, String>(0))
        };
        let batch = [("q".into(), 2)];
        delivery(&db, &batch, Delivery::Reserve)?;
        delivery(&db, &[("q".into(), 1)], Delivery::Notified)?;
        assert_eq!(marker()?, "uncertain");
        delivery(&db, &batch, Delivery::CancelBeforeSend)?;
        assert_eq!(marker()?, "queued");
        delivery(&db, &batch, Delivery::Reserve)?;
        delivery(&db, &batch, Delivery::Notified)?;
        delivery(&db, &batch, Delivery::CancelBeforeSend)?;
        assert_eq!(marker()?, "notified");
        Ok(())
    }
}
