//! Every child shares the root conversation. Its scoped turn key separates
//! siblings and repeated work delegated to the same child.
use super::Hook;
use anyhow::Result;
use rusqlite::params;

impl Hook<'_> {
    pub(super) fn resolve_prefix(&self, prefix: &str) -> Result<()> {
        self.db.execute(
            "UPDATE questions SET resolved=?1 WHERE id IN
            (SELECT id FROM hook_questions WHERE session=?2 AND block=?3 AND resolved IS NULL
             AND substr(event_key,1,length(?4))=?4)",
            params![
                jiff::Timestamp::now().as_second(),
                self.address[0],
                self.address[1],
                prefix
            ],
        )?;
        Ok(())
    }

    pub(super) fn delegation(&self, child: &str) -> Result<()> {
        let args = params![self.conversation, self.turn, child];
        if self.event != "SubagentStop" {
            self.db.execute("INSERT INTO codex_subagents(conversation,parent_turn,turn,child)
                SELECT a.agent_id,p.turn,?2,?3 FROM agent_sessions a JOIN agent_activity p ON p.agent=a.id
                WHERE a.provider='codex' AND a.agent_id=?1 AND a.archived_at IS NULL
                AND p.phase='working' AND p.turn IS NOT NULL
                ON CONFLICT(conversation,turn) DO NOTHING",args)?;
            return Ok(());
        }
        self.db.execute(
            "UPDATE codex_subagents SET returned=1 WHERE conversation=? AND turn=? AND child=?",
            args,
        )?;
        self.retire()
    }

    pub(super) fn retire(&self) -> Result<()> {
        self.db.execute(
            "INSERT INTO codex_turns VALUES(?,?,1) ON CONFLICT(conversation,turn)
            DO UPDATE SET retired=1 WHERE retired=0",
            params![self.conversation, self.turn],
        )?;
        let scope = format!("{}:{}:", self.conversation, self.turn);
        self.resolve_prefix(&format!("codex:{scope}"))?;
        if self.event != "Stop" {
            self.resolve_prefix(&format!("codex-async:{scope}"))?;
        }
        self.clear_approvals(&format!("codex-permission:{scope}"))
    }
}
