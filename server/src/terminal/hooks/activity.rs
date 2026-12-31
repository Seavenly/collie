use super::Hook;
use anyhow::Result;
use rusqlite::{OptionalExtension, params};

impl Hook<'_> {
    pub(super) fn begin(&self) -> Result<()> {
        let codex = self.provider == "codex";
        let turn = (!self.turn.is_empty()).then_some(&self.turn);
        let permissions = format!("{}-permission:{}:", self.provider, self.conversation);
        if !codex {
            self.clear_approvals(&permissions)?
        }
        let Some(agent) = &self.agent else {
            return Ok(());
        };
        crate::launch::resume::attention::confirmed(self.db, agent)?;
        self.follow_title(agent)?;
        let now = jiff::Timestamp::now().as_second();
        let revision:Option<i64>=self.db.query_row("INSERT INTO agent_activity(agent,phase,turn,revision,changed_at)
            VALUES(?,'working',?,1,?) ON CONFLICT(agent) DO UPDATE SET phase='working',turn=excluded.turn,
            revision=agent_activity.revision+1,changed_at=excluded.changed_at
            WHERE agent_activity.turn IS NOT excluded.turn OR (excluded.turn IS NULL AND agent_activity.phase!='working')
            RETURNING revision",params![agent,turn,now],|row|row.get(0)).optional()?;
        let Some(revision) = revision else {
            return Ok(());
        };
        if self
            .db
            .prepare("SELECT 1 FROM sqlite_schema WHERE name='push_previews'")?
            .exists([])?
        {
            let prompt = self.payload["prompt"].as_str().unwrap_or_default();
            let excerpt: String = prompt
                .chars()
                .take(1024)
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(160)
                .collect();
            self.db.execute(
                "INSERT OR REPLACE INTO push_previews VALUES(?,?,?,'',?)",
                params![agent, revision + 1, excerpt, now],
            )?;
            self.db.execute(
                "DELETE FROM push_previews WHERE rowid IN
                (SELECT rowid FROM push_previews ORDER BY rowid DESC LIMIT -1 OFFSET 60)",
                [],
            )?;
        }
        self.resolve_prefix(&format!("reply:{}:{}:", self.provider, self.conversation))?;
        if codex {
            self.db.execute(
                "DELETE FROM codex_subagents WHERE conversation=? AND parent_turn IS NOT ?",
                params![self.conversation, turn],
            )?;
            self.resolve_prefix(&format!("codex-async:{}:", self.conversation))?;
            self.clear_approvals(&permissions)?;
        }
        self.link_review_prompt(agent)
    }
}
