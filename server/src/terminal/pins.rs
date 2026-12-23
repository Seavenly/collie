use super::{Action, Ask, Note};
use crate::{commands, database, projection};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use std::collections::HashSet;
use uuid::Uuid;

pub(super) struct Pins<'a> {
    db: &'a Connection,
    session: String,
    block: String,
    agent: Option<String>,
    now: i64,
}

pub(super) fn run(
    db: &Connection,
    [session, block]: [String; 2],
    command: Action,
) -> Result<String> {
    let pins = current(db, [session, block])?;
    match command {
        Action::Ask(options) => pins.ask(options),
        Action::Decided(note) => pins.note("decided", note),
        Action::Fyi(note) => pins.note("fyi", note),
        Action::Answer { id, answer } => pins.answer(&id, answer.as_deref().unwrap_or_default()),
        Action::Pins { all, limit, json } => pins.list(all, limit, json),
        _ => unreachable!(),
    }
}

pub(super) fn current(db: &Connection, [session, block]: [String; 2]) -> Result<Pins<'_>> {
    let agent = super::active_agent(db, &session, &block)?;
    Ok(Pins {
        db,
        session,
        block,
        agent,
        now: jiff::Timestamp::now().as_second(),
    })
}

pub(crate) fn line(body: &str, limit: usize) -> String {
    let clean: String = body
        .chars()
        .filter(|c| c.is_whitespace() || !c.is_control())
        .collect();
    let text = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        return text;
    }
    format!(
        "{}…",
        text.chars().take(limit - 1).collect::<String>().trim_end()
    )
}

fn valid_key(key: &Option<String>) -> bool {
    key.as_ref()
        .is_none_or(|k| !k.trim().is_empty() && k.chars().count() <= 512)
}

pub(super) fn choice_groups(
    items: &[String],
    recommend: Option<&str>,
) -> Result<serde_json::Value> {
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

fn details(ask: &Ask) -> Result<Option<String>> {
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
    Ok(Some(details.to_string()))
}

fn focus(ask: &Ask) -> Result<Option<String>> {
    if ask.review.is_none() && ask.file.is_none() && ask.find.is_none() {
        return Ok(None);
    }
    let key = ask
        .review
        .as_deref()
        .filter(|s| !s.starts_with("https://"))
        .and_then(commands::coordinate)
        .context("Enter a pull request as owner/repository#number.")?;
    let file = ask.file.as_deref().unwrap_or_default();
    ensure!(
        (1..=1024).contains(&file.chars().count())
            && !file.split('/').any(|s| matches!(s, "" | "." | ".."))
            && !file.chars().any(|c| c < ' '),
        "Enter a repository-relative file path for the link."
    );
    let find = ask.find.as_deref().unwrap_or_default();
    ensure!(
        !find.trim().is_empty()
            && find.chars().count() <= 512
            && !find.chars().any(|c| c < ' ' && c != '\t'),
        "Enter a short, single line of changed text for the link."
    );
    Ok(Some(key))
}

impl Pins<'_> {
    fn ask(&self, ask: Ask) -> Result<String> {
        ensure!(
            !ask.decision || self.agent.is_some(),
            "Use a tracked conversation for decisions."
        );
        let review = focus(&ask)?;
        let details = details(&ask)?;
        let Note { body, key } = ask.note;
        ensure!(
            !body.trim().is_empty() && body.chars().count() <= 8192 && valid_key(&key),
            "Supply a question of 1–8192 characters and an event key of 1–512 characters."
        );
        let key = if let Some(key) = key {
            key
        } else if review.is_none() && details.is_none() {
            let previous: Option<String> = self
                .db
                .query_row(
                    "SELECT id FROM questions WHERE id IN
                (SELECT id FROM active_questions WHERE session=? AND block=?)
                AND kind='question' AND resolved IS NULL AND body=? AND event_key GLOB 'manual:*'
                ORDER BY created DESC,rowid DESC LIMIT 1",
                    params![self.session, self.block, body],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = previous {
                if ask.notify {
                    self.notify(&id)?;
                }
                return Ok(id);
            }
            format!("manual:{}", Uuid::new_v4().simple())
        } else {
            Uuid::new_v4().simple().to_string()
        };
        let (id, inserted) = self.insert(&key, &body, "question", None)?;
        if !inserted && ask.decision {
            ensure!(self.db.prepare("SELECT 1 FROM questions q JOIN question_details d ON q.id=d.question
                WHERE q.id=? AND q.body=? AND q.resolved IS NULL AND json_extract(d.value,'$.decision') IS NOT NULL
                AND json_extract(d.value,'$.context')=json_extract(?3,'$.context') AND json_extract(d.value,'$.groups')=json_extract(?3,'$.groups')
                AND json_extract(d.value,'$.decision.blocking')=json_extract(?3,'$.decision.blocking')")?.exists(params![id,body,details])?,
                "Decision key already used. Check pins before asking again.");
        }
        if inserted {
            if let Some(pr) = review {
                self.db.execute(
                    "INSERT INTO question_review VALUES (?,?,?,?)",
                    params![id, pr, ask.file, ask.find],
                )?;
            }
            if let Some(details) = details {
                self.db.execute(
                    "INSERT INTO question_details VALUES (?,?)",
                    params![id, details],
                )?;
            }
            if ask.notify {
                self.notify(&id)?;
            }
        }
        Ok(id)
    }

    fn insert(
        &self,
        key: &str,
        body: &str,
        kind: &str,
        pending_owner: Option<&str>,
    ) -> Result<(String, bool)> {
        let inserted = self.db.execute(
            "INSERT INTO questions (id,session,block,event_key,body,created,kind,agent,pending_owner)
            VALUES (?,?,?,?,?,?,?,?,?) ON CONFLICT DO NOTHING",
            params![
                Uuid::new_v4().simple().to_string(),
                self.session,
                self.block,
                key,
                body,
                self.now,
                kind, self.agent, pending_owner
            ],
        )?;
        let id: String = self.db.query_row(
            "SELECT id FROM questions WHERE session=? AND block=? AND event_key=?
            AND agent IS ? AND pending_owner IS ?",
            params![self.session, self.block, key, self.agent, pending_owner],
            |r| r.get(0),
        )?;
        Ok((id, inserted > 0))
    }

    pub(super) fn hook(
        &self,
        owner: &str,
        key: &str,
        body: &str,
        kind: &str,
        details: Option<serde_json::Value>,
    ) -> Result<()> {
        ensure!(
            !body.trim().is_empty() && body.chars().count() <= 8192 && key.chars().count() <= 512,
            "Invalid hook question"
        );
        let (id, inserted) = self.insert(key, body, kind, self.agent.is_none().then_some(owner))?;
        if inserted {
            if let Some(details) = details {
                self.db.execute(
                    "INSERT INTO question_details VALUES (?,?)",
                    params![id, details.to_string()],
                )?;
            }
            self.notify(&id)?;
        }
        Ok(())
    }

    fn notify(&self, id: &str) -> Result<()> {
        if self.db.execute(
            "INSERT OR IGNORE INTO question_notices (question,agent) VALUES (?,?)",
            params![id, self.agent],
        )? == 0
            || !self
                .db
                .prepare("SELECT 1 FROM question_notices LIMIT 1 OFFSET 200")?
                .exists([])?
        {
            return Ok(());
        }
        // Keep all cards of one provider turn together at the history cutoff.
        let mut batches = HashSet::new();
        let mut count = 0;
        let mut expired = Vec::new();
        let mut stmt=self.db.prepare("SELECT n.question,n.agent,CASE WHEN q.kind='reply' THEN q.event_key END
            FROM question_notices n JOIN questions q ON q.id=n.question ORDER BY q.created DESC,n.rowid DESC")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let agent: Option<String> = row.get(1)?;
            let key: Option<String> = row.get(2)?;
            let batch = key
                .as_deref()
                .and_then(database::reply_batch)
                .map(|key| (agent, key.to_owned()));
            if batch.as_ref().is_some_and(|b| batches.contains(b)) {
                continue;
            }
            if count == 200 {
                expired.push(row.get::<_, String>(0)?);
            } else {
                count += 1;
                batches.extend(batch);
            }
        }
        for id in expired {
            self.db
                .execute("DELETE FROM question_notices WHERE question=?", [id])?;
        }
        Ok(())
    }

    fn note(&self, kind: &str, note: Note) -> Result<String> {
        let body = line(&note.body, 1000);
        ensure!(!body.is_empty(), "{kind} needs a message.");
        ensure!(
            valid_key(&note.key),
            "Supply a pin key of 1–512 characters."
        );
        if let Some(id) = self
            .db
            .query_row(
                "SELECT id FROM task_notes WHERE agent IS ?1 AND session=?2 AND block=?3
            AND kind=?4 AND ((?5 IS NOT NULL AND event_key=?5) OR
            (?5 IS NULL AND event_key IS NULL AND body=?6 AND created>?7))
            ORDER BY created DESC,rowid DESC LIMIT 1",
                params![
                    self.agent,
                    self.session,
                    self.block,
                    kind,
                    note.key,
                    body,
                    self.now - 600
                ],
                |r| r.get(0),
            )
            .optional()?
        {
            return Ok(id);
        }
        let id = Uuid::new_v4().simple().to_string();
        self.db.execute(
            "INSERT INTO task_notes (id,agent,session,block,kind,event_key,body,created)
            VALUES (?,?,?,?,?,?,?,?)",
            params![
                id,
                self.agent,
                self.session,
                self.block,
                kind,
                note.key,
                body,
                self.now
            ],
        )?;
        Ok(id)
    }

    fn answer(&self, id: &str, body: &str) -> Result<String> {
        ensure!(
            id == "last"
                || (id.len() == 32
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())),
            "Use a pin ID or last."
        );
        let (id, resolved, kind) = self
            .db
            .query_row(
                "SELECT id,resolved,kind FROM questions WHERE id IN
            (SELECT id FROM active_questions WHERE session=?1 AND block=?2)
            AND ((?3='last' AND kind IN ('question','reply') AND resolved IS NULL) OR id=?3)
            ORDER BY created DESC,rowid DESC LIMIT 1",
                params![self.session, self.block, id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<i64>>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
            .context(if id == "last" {
                "This conversation has no open question."
            } else {
                "No question with this ID belongs to the current conversation."
            })?;
        ensure!(
            kind != "approval",
            "Respond to approval requests in the agent terminal."
        );
        ensure!(
            !super::decisions::interactive(self.db, &id)?,
            "Use collie-hq decision ID --revision N --answer TEXT for this decision."
        );
        let text = line(body, 500);
        if resolved.is_some() {
            ensure!(
                self.db
                    .prepare("SELECT 1 FROM question_answers WHERE question=? AND body=?")?
                    .exists([&id, &text])?,
                "This question is already resolved."
            );
        } else {
            self.db.execute(
                "UPDATE questions SET resolved=? WHERE id=?",
                params![self.now, id],
            )?;
            self.db.execute(
                "INSERT INTO question_answers (question,body) VALUES (?,?)",
                [&id, &text],
            )?;
        }
        Ok(id)
    }

    fn list(&self, all: bool, limit: i64, json: bool) -> Result<String> {
        ensure!(
            (1..=1000).contains(&limit),
            "Choose a pin limit from 1 to 1,000."
        );
        let items=projection::rows(self.db,"SELECT id,kind,state,body,created,resolved,answer FROM (
            SELECT q.id, CASE WHEN q.kind IN ('question','reply') THEN 'ask' ELSE q.kind END AS kind,
                CASE WHEN q.resolved IS NULL THEN 'open' WHEN a.question IS NOT NULL THEN 'answered' ELSE 'resolved' END AS state,
                q.body,q.created,q.resolved,nullif(a.body,'') AS answer,q.rowid AS position,q.resolved IS NOT NULL AS history
            FROM questions q LEFT JOIN question_answers a ON a.question=q.id
            WHERE q.id IN (SELECT id FROM active_questions WHERE session=?1 AND block=?2) AND (q.resolved IS NULL OR ?3)
            UNION ALL SELECT id,kind,'logged',body,created,NULL,NULL,rowid,1 FROM task_notes WHERE agent IS ?4
            AND session=?1 AND block=?2 ORDER BY history,created DESC,position DESC,id LIMIT ?5)",
            params![self.session,self.block,all,self.agent,limit])?;
        if json {
            return Ok(serde_json::to_string(&items)?);
        }
        if items.is_empty() {
            return Ok("This conversation has no pins.".into());
        }
        Ok(items
            .iter()
            .map(|p| {
                let reply = p["answer"]
                    .as_str()
                    .map(|a| format!(" · {a}"))
                    .unwrap_or_default();
                let field = |key: &str| p[key].as_str().unwrap_or_default();
                format!(
                    "{} {} {} {}{reply}",
                    field("id"),
                    field("kind"),
                    field("state"),
                    line(field("body"), 1000)
                )
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }
}
