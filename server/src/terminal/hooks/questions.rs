use super::{Hook, digest};
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};

fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}
fn option(item: &Value) -> Option<Value> {
    let mut label = item["label"].as_str()?.trim();
    let suffix = " (recommended)";
    let recommended = label.to_ascii_lowercase().ends_with(suffix);
    if recommended {
        label = label[..label.len() - suffix.len()].trim_end();
    }
    if label.is_empty() {
        return None;
    }
    let text = item["description"].as_str().unwrap_or_default().trim();
    Some(json!({"label":clip(label,80),"text":clip(text,320),"recommended":recommended}))
}

fn parse(data: &Value, field: &str) -> Option<(String, Option<Value>)> {
    let prompts: Vec<_> = data["questions"]
        .as_array()?
        .iter()
        .filter_map(|item| {
            let text = item[field].as_str()?.trim();
            (!text.is_empty()).then_some((text, item))
        })
        .collect();
    if prompts.is_empty() {
        return None;
    }
    let mut groups = vec![];
    for (heading, item) in prompts.iter().take(8) {
        if !matches!(item["isSecret"], Value::Null | Value::Bool(false)) {
            continue;
        }
        let Some(items) = item["options"].as_array() else {
            continue;
        };
        let options: Vec<_> = items.iter().take(8).filter_map(option).collect();
        if !options.is_empty() {
            let heading = if prompts.len() > 1 {
                clip(heading, 1024)
            } else {
                String::new()
            };
            groups.push(json!({"heading":heading,"options":options}));
        }
    }
    let body = prompts
        .iter()
        .map(|(text, _)| *text)
        .collect::<Vec<_>>()
        .join("\n");
    Some((
        clip(&body, 8192),
        (!groups.is_empty()).then(|| json!({"context":"","groups":groups})),
    ))
}

impl Hook<'_> {
    pub(super) fn question(&self) -> Result<()> {
        let Some(call) = self.payload["tool_use_id"]
            .as_str()
            .filter(|c| !c.is_empty())
        else {
            return Ok(());
        };
        let (key, field) = match (self.provider, self.tool) {
            ("claude", "AskUserQuestion") => (
                format!(
                    "claude:{}:{call}",
                    self.payload["session_id"].as_str().unwrap()
                ),
                "question",
            ),
            ("codex", "request_user_input") => (
                format!(
                    "codex:{}:{}:question:{}",
                    self.conversation,
                    self.turn,
                    digest(call)
                ),
                "question",
            ),
            ("codex", "request_user_input_async") if self.event == "PreToolUse" => (
                format!(
                    "codex-async:{}:{}:{}",
                    self.conversation,
                    self.turn,
                    digest(call)
                ),
                "title",
            ),
            _ => return Ok(()),
        };
        if self.event == "PreToolUse" {
            if let Some((body, details)) = parse(&self.payload["tool_input"], field) {
                self.ask(&key, &body, "question", details)?;
            }
        } else {
            self.db.execute("UPDATE questions SET resolved=? WHERE id IN
                (SELECT id FROM hook_questions WHERE session=? AND block=? AND event_key=? AND resolved IS NULL)",
                params![jiff::Timestamp::now().as_second(),self.address[0],self.address[1],key])?;
        }
        Ok(())
    }
}
