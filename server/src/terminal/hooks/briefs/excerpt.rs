//! Keep only recent user text, assistant output and short tool descriptions.
//! Tool results and hidden context must not be forwarded to a summary writer.
use serde_json::Value;
use std::collections::VecDeque;

fn prompt(row: &Value, blocks: &[Value]) -> Option<String> {
    if ["isMeta", "isCompactSummary", "isVisibleInTranscriptOnly"]
        .iter()
        .any(|k| row[k] == true)
        || blocks.iter().any(|b| b["type"] == "tool_result")
    {
        return None;
    }
    let text = row["message"]["content"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });
    if blocks.iter().any(|b| b["type"] == "image") && text.is_empty() {
        return Some("[an image]".into());
    }
    let hidden = [
        "<task-notification",
        "<system-reminder",
        "<local-command-stdout",
        "<local-command-stderr",
        "<local-command-caveat",
        "<bash-stdout",
        "<bash-stderr",
        "<user-memory-input",
    ];
    (!hidden.iter().any(|p| text.trim_start().starts_with(p)))
        .then(|| crate::transcript::slash_command(&text).map_or(text, |(typed, _)| typed))
}

fn tool(block: &Value) -> String {
    let name = block["name"].as_str().unwrap_or_default();
    let detail = [
        "description",
        "command",
        "file_path",
        "notebook_path",
        "url",
        "pattern",
        "query",
        "prompt",
    ]
    .into_iter()
    .find_map(|k| block["input"][k].as_str().filter(|s| !s.trim().is_empty()));
    let line = match detail {
        Some(s) => format!(
            "{name}: {}",
            s.split_whitespace().collect::<Vec<_>>().join(" ")
        ),
        None => name.to_owned(),
    };
    line.chars().take(200).collect()
}

pub(super) fn recent(tail: &str) -> Option<(String, String)> {
    let mut reply = None;
    let mut notes = VecDeque::new();
    let mut note = |who: &str, body: &str| {
        let mut text = body.trim().chars();
        let mut value = text.by_ref().take(6000).collect::<String>();
        if value.is_empty() {
            return;
        }
        if text.next().is_some() {
            value.push('…');
        }
        if notes.len() == 120 {
            notes.pop_front();
        }
        notes.push_back(format!("[{who}] {value}"));
    };
    for line in tail.lines().filter(|s| s.starts_with('{')) {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if row["isSidechain"] == true {
            continue;
        }
        let message = &row["message"];
        let blocks = message["content"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        match row["type"].as_str() {
            Some("user") => {
                if let Some(text) = prompt(&row, blocks) {
                    note("Engineer", &text);
                }
            }
            Some("assistant") => {
                let mut spoken = false;
                for block in blocks {
                    if block["type"] == "text"
                        && let Some(text) = block["text"].as_str().filter(|s| !s.trim().is_empty())
                    {
                        spoken = true;
                        note("Agent", text);
                    } else if block["type"] == "tool_use" {
                        note("Agent ran", &tool(block));
                    }
                }
                if spoken
                    && matches!(
                        message["stop_reason"].as_str(),
                        Some("end_turn" | "stop_sequence")
                    )
                {
                    reply = message["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .or_else(|| row["uuid"].as_str())
                        .map(str::to_owned);
                }
            }
            _ => (),
        }
    }
    let mut used = 0;
    let mut lines = vec![];
    for line in notes.into_iter().rev() {
        let len = line.chars().count();
        if used + len > 40000 {
            break;
        }
        used += len + 2;
        lines.push(line);
    }
    lines.reverse();
    Some((reply?, lines.join("\n\n")))
}
