//! A durable intent bridges SQLite and Git. Reconcile before showing a
//! receipt and never replay an edit from a snapshot or counts refresh.
use super::{
    checkout::{Branch, Plan},
    splice,
};
use crate::{host, notes::inbox, projection::rows};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::{Value, json};
use std::path::Path;

const INVALID: &str = "The saved inbox operation could not be verified.";

#[derive(Default)]
pub(super) struct Outcome {
    pub restored: Option<String>,
    pub receipt: Value,
}

fn finish(db: &mut Connection, scope: &str, plan: &Plan, mutation: &Value) -> Result<Outcome> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let root = mutation["action_scope"].as_str().unwrap_or(scope);
    let token = mutation["token"].as_str().context(INVALID)?;
    let item = mutation["item"].as_str().context(INVALID)?;
    let action = mutation["action"].as_str().context(INVALID)?;
    if tx.execute(
        "DELETE FROM today_note_intents WHERE root=? AND oid=?",
        params![scope, plan.oid],
    )? != 1
    {
        return Ok(Outcome::default());
    }
    if action == "undo" {
        tx.execute(
            "DELETE FROM today_actions WHERE root=? AND token=?",
            [root, token],
        )?;
        tx.execute(
            "DELETE FROM today_note_edits WHERE root=? AND token=?",
            [root, token],
        )?;
    } else {
        let mut edit = mutation["edit"].clone();
        ensure!(edit.is_object(), INVALID);
        edit["branch"] = plan.branch.clone().into();
        tx.execute("INSERT INTO today_actions(root,day,item,action,title,snooze,token,at) VALUES(?,?,?,?,?,NULL,?,?)",
            params![root,mutation["day"].as_str(),item,action,mutation["title"].as_str(),token,mutation["at"].as_i64()])?;
        tx.execute(
            "INSERT INTO today_note_edits(root,token,oid,edit) VALUES(?,?,?,?)",
            params![root, token, plan.oid, edit.to_string()],
        )?;
    }
    tx.commit()?;
    Ok(Outcome {
        restored: (action == "undo").then(|| item.to_owned()),
        receipt: json!({"commit":plan.oid,"action":action,"branch":plan.branch}),
    })
}

pub(super) fn recover(db: &mut Connection, root: &Path, scope: &str) -> Result<Outcome> {
    let Some(row) = rows(db, "SELECT * FROM today_note_intents WHERE root=?", [scope])?.pop()
    else {
        return Ok(Outcome::default());
    };
    let mutation: Value = serde_json::from_str(row["mutation"].as_str().context(INVALID)?)?;
    let plan = Plan {
        branch: row["branch"].as_str().context(INVALID)?.to_owned(),
        parent: row["parent"].as_str().context(INVALID)?.to_owned(),
        oid: row["oid"].as_str().context(INVALID)?.to_owned(),
        repository: mutation
            .get("repository")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?,
    };
    if plan.recover(root, mutation["rollback"] == true)? {
        return finish(db, scope, &plan, &mutation);
    }
    db.execute(
        "DELETE FROM today_note_intents WHERE root=? AND oid=?",
        params![scope, plan.oid],
    )?;
    Ok(Outcome::default())
}

pub(super) struct Save<'a> {
    pub root: &'a Path,
    pub scope: &'a str,
    pub branch: &'a Branch,
    pub content: &'a str,
    pub day: &'a str,
    pub now: i64,
}

impl Save<'_> {
    pub fn write(
        &self,
        db: &mut Connection,
        triage: &Value,
        action: &Value,
        undo: Option<&Value>,
    ) -> Result<Outcome> {
        let branch = self.branch;
        let kind = action["action"].as_str().context(INVALID)?;
        let (updated, subject, mut mutation) = if let Some(entry) = undo {
            let state = entry["state_scope"].as_str().context(INVALID)?;
            let token = entry["undo_token"].as_str().context(INVALID)?;
            let row = rows(
                db,
                "SELECT a.*,e.edit,e.oid FROM today_actions a JOIN today_note_edits e
                ON a.root=e.root AND a.token=e.token WHERE a.root=? AND a.day=? AND a.token=?",
                [state, self.day, token],
            )?
            .pop()
            .context("That inbox decision can no longer be undone.")?;
            let prior: Value = serde_json::from_str(row["edit"].as_str().context(INVALID)?)?;
            branch.check_undo(
                self.root,
                row["oid"].as_str().context(INVALID)?,
                prior["branch"].as_str(),
            )?;
            let id = row["item"].as_str().context(INVALID)?;
            let (updated, subject) = if row["action"] == "keep" {
                (
                    splice::unkeep(self.content, &prior)?,
                    format!("inbox: unkeep {}", prior["kept"].as_str().context(INVALID)?),
                )
            } else {
                (
                    splice::reopen(self.content, id, &prior)?,
                    format!(
                        "inbox: reopen {}",
                        inbox::line(row["title"].as_str().context(INVALID)?, 60)
                    ),
                )
            };
            (
                updated,
                subject,
                json!({"action":"undo","action_scope":state,"token":token,"item":id}),
            )
        } else {
            let keep = kind == "keep";
            let keys = if keep {
                &["brief"][..]
            } else {
                &["items", "skim", "inbox"][..]
            };
            let item = keys
                .iter()
                .flat_map(|k| triage[*k].as_array().unwrap())
                .find(|i| i["id"] == action["item"])
                .context("That item is no longer in today's triage list.")?;
            let reason = action["reason"].as_str().and_then(splice::reason);
            let (updated, edit) = match kind {
                "keep" => splice::keep(self.content, item, self.day)?,
                "drop_git" => splice::close(
                    self.content,
                    item,
                    self.day,
                    splice::Close::Drop(reason.as_deref()),
                )?,
                _ => splice::complete(self.content, item, self.day)?,
            };
            let verb = match kind {
                "keep" => "keep",
                "drop_git" => "drop",
                _ => "done",
            };
            let subject = format!(
                "inbox: {verb} {}",
                inbox::line(item["title"].as_str().context(INVALID)?, 60)
            );
            (
                updated,
                subject,
                json!({"action":kind,"action_scope":branch.scope,"item":item["id"],"title":item["title"],
                "day":self.day,"token":host::random_hex::<16>()?,"at":self.now,"edit":edit}),
            )
        };
        ensure!(
            updated.len() <= 1024 * 1024,
            "The updated inbox would exceed the notes file limit."
        );
        mutation["repository"] = json!(branch.repository);
        let plan = branch.prepare(self.root, self.content, &updated, &subject)?;
        db.execute(
            "INSERT INTO today_note_intents(root,branch,parent,oid,mutation) VALUES(?,?,?,?,?)",
            params![
                self.scope,
                plan.branch,
                plan.parent,
                plan.oid,
                mutation.to_string()
            ],
        )?;
        if let Err(e) = plan.publish(self.root) {
            mutation["rollback"] = true.into();
            db.execute(
                "UPDATE today_note_intents SET mutation=? WHERE root=? AND oid=?",
                params![mutation.to_string(), self.scope, plan.oid],
            )?;
            return match recover(db, self.root, self.scope) {
                Ok(result) if !result.receipt.is_null() => Ok(result),
                Ok(_) => Err(e),
                Err(_) => anyhow::bail!("{e} The inbox was left with its current contents."),
            };
        }
        finish(db, self.scope, &plan, &mutation)
    }
}
