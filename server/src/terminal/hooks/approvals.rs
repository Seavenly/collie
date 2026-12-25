//! Record a request before offering it to a live Chat. Persist only its label and
//! signature, so mixed Python/Rust hook pairs can resolve one another.
use super::Hook;
use anyhow::{Result, ensure};
use rusqlite::params;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
};
use uuid::Uuid;

mod signature;
use signature::signature;

impl Hook<'_> {
    fn pending(&self, prefix: &str) -> Result<bool> {
        Ok(self.db.prepare("SELECT 1 FROM hook_questions WHERE session=?1 AND block=?2 AND resolved IS NULL AND substr(event_key,1,length(?3))=?3")?
            .exists(params![self.address[0],self.address[1],prefix])?)
    }

    pub(super) fn approval(&self, raw: &[u8]) -> Result<Option<super::chat_permission::Prompt>> {
        let request = self.event == "PermissionRequest";
        let directory = self.root.join(format!("{}-permissions", self.provider));
        let marker = directory.join(self.address.join("_"));
        if !request && !marker.is_file() {
            return Ok(None);
        }
        let input = &self.payload["tool_input"];
        let (label, scope, input) = if self.provider == "codex" {
            let input = if matches!(self.tool, "Bash" | "apply_patch") {
                let command = &input["command"];
                if command.as_str().is_none_or(str::is_empty) {
                    return Ok(None);
                }
                command
            } else {
                input
            };
            if request && self.db.prepare("SELECT 1 FROM agent_activity WHERE agent=? AND turn IS NOT NULL AND (turn<>? OR phase<>'working')")?
                .exists(params![self.agent,self.turn])? {return Ok(None)}
            (
                "Codex",
                format!("{}:{}", self.conversation, self.turn),
                input,
            )
        } else {
            if self.tool == "AskUserQuestion" || !input.is_object() {
                return Ok(None);
            }
            ("Claude", self.conversation.clone(), input)
        };
        let namespace = format!("{}-permission:", self.provider);
        let prefix = format!("{namespace}{scope}:{}:", signature(self.tool, input, raw)?);
        if request {
            match fs::DirBuilder::new().mode(0o700).create(&directory) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
                _ => (),
            }
            ensure!(
                directory.symlink_metadata()?.is_dir(),
                "Invalid marker directory"
            );
            let file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(marker)?;
            ensure!(file.metadata()?.is_file(), "Invalid marker");
            if !self.pending(&prefix)? {
                let tool = if (1..=96).contains(&self.tool.len())
                    && self
                        .tool
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.: -".contains(&b))
                {
                    self.tool
                } else {
                    "this tool"
                };
                let key = format!("{prefix}{}", Uuid::new_v4().simple());
                self.ask(
                    &key,
                    &format!("Approve {tool} in the {label} terminal."),
                    "approval",
                    None,
                )?;
                return Ok(super::chat_permission::Prompt::prepare(self, &key));
            }
        } else {
            self.clear_approvals(&prefix)?;
        }
        Ok(None)
    }

    pub(super) fn clear_approvals(&self, prefix: &str) -> Result<()> {
        let namespace = format!("{}-permission:", self.provider);
        let marker = self
            .root
            .join(format!("{}-permissions", self.provider))
            .join(self.address.join("_"));
        if marker.is_file() {
            self.resolve_prefix(prefix)?;
            if !self.pending(&namespace)? {
                match fs::remove_file(marker) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => (),
                }
            }
        }
        Ok(())
    }
}
