//! Provider suggestions may refine a default name. A later explicit rename
//! wins. Remember the first observed Claude rename after a local edit.
use super::Hook;
use crate::{host, transcript};
use anyhow::Result;
use rusqlite::params;
use serde_json::Value;
use std::path::Path;

fn clean(value: &Value) -> Option<String> {
    let text: String = value
        .as_str()?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(128)
        .collect();
    (!text.is_empty() && !text.chars().any(char::is_control)).then_some(text)
}

impl Hook<'_> {
    fn names(&self) -> (Option<String>, Option<String>) {
        let codex = self.provider == "codex";
        let text = if codex {
            host::variable("CODEX_HOME")
                .or_else(|| host::home().ok().map(|p| p.join(".codex")))
                .and_then(|p| transcript::tail(&p.join("session_index.jsonl"), 4 * 1024 * 1024))
        } else {
            self.payload["transcript_path"]
                .as_str()
                .map(Path::new)
                .filter(|p| p.is_file())
                .map(Path::to_owned)
                .or_else(|| transcript::locate(&self.conversation))
                .and_then(|p| transcript::tail(&p, 512 * 1024))
        };
        let mut chosen = None;
        let mut suggested = None;
        for line in text.as_deref().unwrap_or_default().lines().rev() {
            if !line.contains(if codex {
                &self.conversation
            } else {
                "-title\""
            }) {
                continue;
            }
            let Ok(item) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if codex {
                if item["id"] == self.conversation
                    && let Some(value) = clean(&item["thread_name"])
                {
                    return (None, Some(value));
                }
            } else {
                match item["type"].as_str() {
                    Some("custom-title") if chosen.is_none() => {
                        chosen = clean(&item["customTitle"])
                    }
                    Some("ai-title") if suggested.is_none() => suggested = clean(&item["aiTitle"]),
                    _ => (),
                }
                if chosen.is_some() && suggested.is_some() {
                    break;
                }
            }
        }
        (chosen, suggested)
    }

    pub(super) fn follow_title(&self, agent: &str) -> Result<()> {
        let (chosen, suggested) = self.names();
        if chosen.is_none() && suggested.is_none() {
            return Ok(());
        }
        let (title,cwd,user,auto,previous):(String,String,bool,bool,Option<String>)=self.db.query_row(
            "SELECT title,cwd,title_user_set,title_auto,title_chosen FROM agent_sessions WHERE id=?",[agent],
            |row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)))?;
        if let Some(name) = chosen.filter(|n| Some(n) != previous.as_ref()) {
            if user && previous.is_none() {
                self.db.execute(
                    "UPDATE agent_sessions SET title_chosen=? WHERE id=?",
                    params![name, agent],
                )?;
            } else {
                self.db.execute("UPDATE agent_sessions SET title=?1,title_user_set=1,title_auto=0,title_chosen=?1 WHERE id=?2",params![name,agent])?;
            }
        } else if let Some(name) = suggested.filter(|n| !user && n != &title) {
            let provider = if self.provider == "codex" {
                "Codex"
            } else {
                "Claude"
            };
            let default = Path::new(&cwd)
                .file_name()
                .and_then(|s| s.to_str())
                .map(|folder| format!("{provider} · {folder}"))
                .unwrap_or_else(|| provider.into());
            if auto || title.chars().eq(default.chars().take(128)) {
                self.db.execute(
                    "UPDATE agent_sessions SET title=?,title_auto=1 WHERE id=?",
                    params![name, agent],
                )?;
            }
        }
        Ok(())
    }
}
