//! Initial question metadata and idempotent decision retries share the
//! choice format used when editing a decision.
use super::super::Ask;
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::HashSet;

pub(super) fn choice_groups(items: &[String], recommend: Option<&str>) -> Result<Value> {
    ensure!(items.len() <= 8, "Use at most eight question options.");
    let mut labels = HashSet::new();
    let mut options = Vec::new();
    for item in items {
        let (label, text) = item.split_once('=').unwrap_or_default();
        let text = text.trim();
        ensure!(
            (1..=12).contains(&label.len())
                && label.as_bytes()[0].is_ascii_alphanumeric()
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                && !text.is_empty()
                && text.chars().count() <= 320
                && labels.insert(label),
            "Use unique KEY=TEXT options with keys of 1–12 and text of 1–320 characters."
        );
        options.push(json!({"label":label,"text":text,"recommended":recommend==Some(label)}));
    }
    ensure!(
        recommend.is_none_or(|k| labels.contains(k)),
        "Recommend one of the supplied option keys."
    );
    Ok(if options.is_empty() {
        json!([])
    } else {
        json!([{"heading":"","options":options}])
    })
}

pub(in crate::terminal) struct Details {
    encoded: String,
    decision: bool,
}

impl Details {
    pub(in crate::terminal) fn for_ask(ask: &Ask) -> Result<Option<Self>> {
        let context = ask.context.trim();
        ensure!(
            context.chars().count() <= 2048,
            "Keep the question context to 2,048 characters."
        );
        let groups = choice_groups(&ask.option, ask.recommend.as_deref())?;
        if ask.decision {
            ensure!(
                !context.is_empty(),
                "Explain why the decision matters with --context."
            );
        }
        if context.is_empty() && ask.option.is_empty() {
            return Ok(None);
        }
        let mut details = json!({"context":context,"groups":groups});
        if ask.decision {
            details["decision"] =
                json!({"revision":1,"state":"open","messages":[],"blocking":ask.blocking});
        }
        Ok(Some(Self {
            encoded: details.to_string(),
            decision: ask.decision,
        }))
    }

    /// A retry may see newer dialogue and delivery fields. Only compare
    /// the original question fields, and never reset an existing thread.
    pub(in crate::terminal) fn create_or_verify(
        self,
        db: &Connection,
        id: &str,
        body: &str,
        inserted: bool,
    ) -> Result<()> {
        if inserted {
            db.execute(
                "INSERT INTO question_details VALUES (?,?)",
                params![id, self.encoded],
            )?;
        } else if self.decision {
            ensure!(db.prepare("SELECT 1 FROM questions q JOIN question_details d ON q.id=d.question
                WHERE q.id=? AND q.body=? AND q.resolved IS NULL AND json_extract(d.value,'$.decision') IS NOT NULL
                AND json_extract(d.value,'$.context')=json_extract(?3,'$.context') AND json_extract(d.value,'$.groups')=json_extract(?3,'$.groups')
                AND json_extract(d.value,'$.decision.blocking')=json_extract(?3,'$.decision.blocking')")?.exists(params![id,body,self.encoded])?,
                "Decision key already used. Check pins before asking again.");
        }
        Ok(())
    }
}
