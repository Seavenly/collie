//! Commit the completion, prompt preview, brief job and questions together.
//! Only the transition from a matching working turn creates a new revision.
use super::{Hook, reply};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde_json::json;
use std::path::Path;

impl Hook<'_> {
    pub(super) fn finish(&self) -> Result<()> {
        let codex = self.provider == "codex";
        let done = self.event == "Stop";
        if codex {
            self.retire()?
        } else {
            self.clear_approvals(&format!("claude-permission:{}:", self.conversation))?;
            if !done {
                self.resolve_prefix(&format!("claude:{}:", self.conversation))?;
            }
        }
        let Some(agent) = self.agent.as_deref() else {
            return Ok(());
        };
        if done || codex {
            self.follow_title(agent)?;
        }
        self.complete(agent, done)
    }

    pub(super) fn complete(&self, agent: &str, done: bool) -> Result<()> {
        let codex = self.provider == "codex";
        let text = self.payload["last_assistant_message"]
            .as_str()
            .unwrap_or_default();
        if !text.is_empty() {
            self.mentioned(agent, text)?;
        }
        let now = jiff::Timestamp::now().as_second();
        let revision: Option<i64> = self
            .db
            .query_row(
                "UPDATE agent_activity SET phase=?,revision=revision+1,changed_at=?
            WHERE agent=? AND phase='working' AND (turn IS NULL OR turn=?) RETURNING revision",
                params![
                    if done { "done" } else { "idle" },
                    now,
                    agent,
                    codex.then_some(&self.turn)
                ],
                |r| r.get(0),
            )
            .optional()?;
        let Some(revision) = revision.filter(|_| done) else {
            return Ok(());
        };
        let summary = reply::opening(text);
        if self
            .db
            .prepare("SELECT 1 FROM sqlite_schema WHERE name='push_previews'")?
            .exists([])?
        {
            self.db.execute(
                "UPDATE push_previews SET reply=?, updated=? WHERE agent=? AND revision=?",
                params![summary.as_deref().unwrap_or_default(), now, agent, revision],
            )?;
        }
        if let Some(summary) = summary {
            self.db.execute(
                "INSERT INTO agent_last_reply VALUES(?,?,?) ON CONFLICT(agent)
                DO UPDATE SET summary=excluded.summary,updated=excluded.updated",
                params![agent, summary, now],
            )?;
            self.db.execute("DELETE FROM agent_last_reply WHERE agent IN
                (SELECT agent FROM agent_last_reply ORDER BY updated DESC,rowid DESC LIMIT -1 OFFSET 60)",[])?;
        }
        if super::briefs::explicit_only() {
            return Ok(());
        }
        self.brief(agent, text, revision, now)?;
        for ask in reply::asks(text) {
            let key = format!(
                "reply:{}:{}:{revision}:{}",
                self.provider,
                self.conversation,
                ask.fingerprint()
            );
            let body = if ask.label.is_empty() {
                ask.text
            } else {
                format!("{}: {}", ask.label, ask.text)
            };
            let details = (!ask.recommendation.is_empty())
                .then(|| json!({"context":"","groups":[],"recommendation":ask.recommendation}));
            self.ask(&key, &body, "reply", details)?;
        }
        Ok(())
    }

    pub(super) fn brief(&self, agent: &str, text: &str, revision: i64, now: i64) -> Result<()> {
        let (transcript, turn, reply) = if self.provider == "claude" {
            let Some(path) = self.payload["transcript_path"]
                .as_str()
                .filter(|s| Path::new(s).is_absolute())
            else {
                return Ok(());
            };
            (path, None, None)
        } else {
            let text = text.trim();
            if text.is_empty() || self.turn.is_empty() || !super::briefs::codex_enabled() {
                return Ok(());
            }
            let count = text.chars().count();
            let excerpt = if count > 39984 {
                format!(
                    "{}\n…\n{}",
                    text.chars().take(6000).collect::<String>(),
                    text.chars().skip(count - 33984).collect::<String>()
                )
            } else {
                text.to_owned()
            };
            ("", Some(&self.turn), Some(excerpt))
        };
        self.db.execute("INSERT INTO turn_brief_jobs(agent,provider,conversation,session,block,transcript,
            revision,requested,generation,source_turn,source_reply)
            VALUES(?,?,?,?,?,?,?,?,lower(hex(randomblob(16))),?,?) ON CONFLICT(agent) DO UPDATE SET
            transcript=excluded.transcript,revision=excluded.revision,requested=excluded.requested,failed=NULL,
            generation=excluded.generation,source_turn=excluded.source_turn,source_reply=excluded.source_reply,
            session=excluded.session,block=excluded.block",
            params![agent,self.provider,self.conversation,self.address[0],self.address[1],transcript,revision,now,turn,reply])?;
        Ok(())
    }
}
