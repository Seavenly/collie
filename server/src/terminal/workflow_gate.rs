//! One narrowly scoped inbox choice. Never forward arbitrary chat text into JS.
use super::{Action, Ask, Note, active_agent, decisions, pins};
use anyhow::{Result, ensure};
use rusqlite::{OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

pub(crate) fn poll(
    root: &Path,
    owner: &str,
    run: &str,
    program: &str,
    closing: bool,
) -> Result<Option<bool>> {
    let mut db = crate::database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let address: [String; 2] = tx.query_row(
        "SELECT session,block FROM agent_sessions WHERE id=? AND archived_at IS NULL",
        [owner],
        |r| Ok([r.get(0)?, r.get(1)?]),
    )?;
    ensure!(
        active_agent(&tx, &address[0], &address[1])?.as_deref() == Some(owner),
        "Conversation owner changed"
    );
    let key = format!("workflow:{run}:verification");
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM active_questions WHERE event_key=? AND agent=?",
            params![key, owner],
            |r| r.get(0),
        )
        .optional()?;
    let result = if let Some(id) = existing {
        decisions::workflow_answer(&tx, &id, owner, closing)?
    } else if !closing {
        pins::run(
            &tx,
            address,
            Action::Ask(Ask {
                note: Note {
                    key: Some(key),
                    body: format!("Run the optional verification in {program}?"),
                },
                context: format!(
                    "Workflow {run} can send additional evidence to the selected verifier within the approved call limit. Choose B to skip that work."
                ),
                decision: true,
                blocking: false,
                notify: false,
                review: None,
                file: None,
                find: None,
                option: vec!["A=Run verification".into(), "B=Skip verification".into()],
                recommend: None,
            }),
        )?;
        None
    } else {
        None
    };
    tx.commit()?;
    Ok(result)
}
