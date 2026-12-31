//! Only project visible messages and tool events. Never forward raw records,
//! provider instructions, encrypted reasoning, signatures or image bytes.
use collie_protocol::chat::{Entry, Kind};
use serde_json::Value;

fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

// The pathless startup heading can also introduce a real user question.
fn agents_context(text: &str) -> bool {
    let Some((heading, body)) = text.split_once('\n') else {
        return false;
    };
    heading.trim_end() == "# AGENTS.md instructions"
        && body.trim_start().starts_with("<INSTRUCTIONS>")
        && body.split_once("</INSTRUCTIONS>").is_some_and(|(_, rest)| {
            let rest = rest.trim();
            rest.is_empty()
                || (rest.starts_with("<environment_context>")
                    && rest.ends_with("</environment_context>"))
        })
}

fn bounded(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_owned();
    }
    format!("{}\n… [truncated]", &s[..s.floor_char_boundary(limit)])
}

fn content(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_owned();
    }
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| match string(&b["type"]) {
            "text" | "input_text" | "output_text" => b["text"].as_str(),
            "input_image" | "image" => Some("[Image attachment]"),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool(name: &str, input: &Value) -> (Kind, String, String) {
    let args = input
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    let v = args.as_ref().unwrap_or(input);
    let field = |k: &str| string(&v[k]);
    let path = field("file_path");
    let (kind, label, body) = match name {
        "exec_command" | "Bash" | "shell_command" | "shell" => {
            let cmd = if v["command"].is_array() {
                v["command"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                [field("cmd"), field("command")]
                    .into_iter()
                    .find(|c| !c.is_empty())
                    .unwrap_or("")
                    .to_owned()
            };
            (Kind::Tool, "Run", cmd)
        }
        "apply_patch" => (
            Kind::Patch,
            "Patch",
            input.as_str().unwrap_or(field("patch")).to_owned(),
        ),
        "Edit" => {
            let old = field("old_string").replace('\n', "\n-");
            let new = field("new_string").replace('\n', "\n+");
            (Kind::Patch, "Edit", format!("{path}\n-{old}\n+{new}"))
        }
        "Write" => (
            Kind::Patch,
            "Write",
            format!("{path}\n{}", field("content")),
        ),
        "TodoWrite" | "update_plan" => {
            let steps = v["plan"].as_array().or_else(|| v["todos"].as_array());
            let body = steps
                .into_iter()
                .flatten()
                .map(|step| {
                    let mark = match string(&step["status"]) {
                        "completed" => "[x]",
                        "in_progress" => "[>]",
                        _ => "[ ]",
                    };
                    format!(
                        "{mark} {}",
                        step["step"].as_str().unwrap_or(string(&step["content"]))
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            (Kind::Plan, "Plan", body)
        }
        "Task" | "Agent" | "spawn_agent" | "collaboration.spawn_agent" => (
            Kind::Agent,
            "Subagent",
            [field("description"), field("task_name"), field("message")].join("\n"),
        ),
        "Read" => (Kind::Tool, "Read", path.to_owned()),
        "Grep" | "Glob" => (Kind::Tool, name, field("pattern").to_owned()),
        _ => (
            Kind::Tool,
            name,
            if v.is_string() {
                string(v).to_owned()
            } else if v.is_null() {
                String::new()
            } else {
                v.to_string()
            },
        ),
    };
    (kind, bounded(label, 100), body)
}

// Nested Codex shell operations have their own execution IDs. They are
// independent records, never evidence that a nearby wrapper owns a result.
fn recorded_operations(item: &Value, mut emit: impl FnMut(&str, &str)) {
    if item["type"] != "CommandExecution"
        || item["source"] != "unified_exec_startup"
        || !string(&item["id"]).starts_with("exec-")
        || item["status"] != "completed"
        || item["exit_code"].as_i64() != Some(0)
    {
        return;
    }
    for op in item["parsed_cmd"].as_array().into_iter().flatten() {
        let path = string(&op["path"]).trim();
        match string(&op["type"]) {
            "read" if !path.is_empty() => emit("Read", path),
            "list_files" if !path.is_empty() => emit("List", path),
            "search" => {
                let query = string(&op["query"]).trim();
                if !query.is_empty() {
                    if path.is_empty() {
                        emit("Search", query);
                    } else {
                        emit(
                            "Search",
                            &format!("{}\n{}", bounded(query, 4096), bounded(path, 4096)),
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn parse(r: &Value, codex: bool, id: &str, offset: u64) -> Vec<Entry> {
    project(r, codex, id, offset, None)
}

pub(super) fn project(
    r: &Value,
    codex: bool,
    id: &str,
    offset: u64,
    full: Option<usize>,
) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut remaining = 112 * 1024usize;
    let mut add = |kind: Kind, title: &str, text: &str, call: &str, failed: bool| {
        if remaining == 0 || out.len() >= 100 {
            return;
        }
        let text = text.trim();
        if kind == Kind::User && agents_context(text) {
            return;
        }
        if text.is_empty() && title.is_empty() {
            return;
        }
        let limit = if matches!(kind, Kind::User | Kind::Assistant | Kind::Progress) {
            96 * 1024
        } else {
            12 * 1024
        };
        let limit = limit.min(remaining);
        remaining -= text.len().min(limit);
        out.push(Entry {
            offset,
            index: out.len() as u32,
            kind,
            title: bounded(title, 160),
            text: if full == Some(out.len()) {
                text.to_owned()
            } else {
                bounded(text, limit)
            },
            time: bounded(string(&r["timestamp"]), 48),
            call: bounded(call, 256),
            failed,
            images: 0,
            recorded: false,
            preview: false,
        });
    };
    if codex {
        let p = &r["payload"];
        let call = string(&p["call_id"]);
        match (string(&r["type"]), string(&p["type"])) {
            ("response_item", "message") => {
                let text = content(&p["content"]);
                match string(&p["role"]) {
                    "assistant" => add(
                        if p["phase"] == "commentary" {
                            Kind::Progress
                        } else {
                            Kind::Assistant
                        },
                        "",
                        &text,
                        "",
                        false,
                    ),
                    "user"
                        if ![
                            "<environment_context>",
                            "<permissions instructions>",
                            "<turn_aborted>",
                            "<subagent_notification>",
                            "# AGENTS.md instructions for ",
                            "<collaboration_mode>",
                            "<user_instructions>",
                        ]
                        .iter()
                        .any(|prefix| text.trim_start().starts_with(prefix)) =>
                    {
                        add(Kind::User, "", &text, "", false)
                    }
                    _ => {}
                }
            }
            ("response_item", "function_call" | "custom_tool_call") => {
                let (kind, title, text) = tool(
                    string(&p["name"]),
                    p.get("arguments").unwrap_or(&p["input"]),
                );
                add(kind, &title, &text, call, false);
            }
            ("response_item", "function_call_output" | "custom_tool_call_output")
                if !call.is_empty() =>
            {
                let text = content(&p["output"]);
                let failed = text.lines().take(8).any(|l| {
                    l.strip_prefix("Process exited with code ")
                        .is_some_and(|code| code.trim() != "0")
                }) || p["output"]["success"] == false;
                add(Kind::Result, "Output", &text, call, failed)
            }
            ("event_msg", "item_completed") if !id.is_empty() && p["thread_id"] == id => {
                recorded_operations(&p["item"], |title, body| {
                    add(Kind::Tool, title, body, "", false);
                });
                for entry in &mut out {
                    entry.recorded = true;
                }
            }
            ("event_msg", "turn_aborted") => add(Kind::Notice, "Interrupted", "", "", false),
            ("compacted", _) => add(Kind::Notice, "Conversation compacted", "", "", false),
            _ => {}
        }
    } else if r["sessionId"] == id
        && r["isSidechain"] != true
        && r["isMeta"] != true
        && r["isCompactSummary"] != true
    {
        let parts = &r["message"]["content"];
        match string(&r["type"]) {
            "user" => {
                // A slash command's name is the prompt's title, so Chat can mark it.
                if let Some((text, command)) = super::super::typed(r) {
                    add(Kind::User, &command, &text, "", false)
                }
                for b in parts
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| b["type"] == "tool_result")
                {
                    add(
                        Kind::Result,
                        "Output",
                        &content(&b["content"]),
                        string(&b["tool_use_id"]),
                        b["is_error"] == true,
                    )
                }
            }
            "assistant" => {
                if let Some(text) = parts.as_str() {
                    add(Kind::Assistant, "", text, "", false)
                }
                for b in parts.as_array().into_iter().flatten() {
                    match string(&b["type"]) {
                        "text" => add(Kind::Assistant, "", string(&b["text"]), "", false),
                        "tool_use" => {
                            let (kind, title, text) = tool(string(&b["name"]), &b["input"]);
                            add(kind, &title, &text, string(&b["id"]), false);
                        }
                        _ => {}
                    }
                }
            }
            // A message sent while Claude was working reaches it mid-turn and
            // is recorded as a queued command, never as a user record.
            "attachment"
                if r["attachment"]["type"] == "queued_command"
                    && r["attachment"]["commandMode"] == "prompt"
                    && r["attachment"]["origin"]["kind"] == "human" =>
            {
                if let Some((text, command)) =
                    super::super::typed_content(&r["attachment"]["prompt"])
                {
                    add(Kind::User, &command, &text, "", false)
                }
            }
            "system" if r["subtype"] == "compact_boundary" => {
                add(Kind::Notice, "Conversation compacted", "", "", false)
            }
            _ => {}
        }
    }
    if let Some(e) = out.iter_mut().find(|e| {
        matches!(
            e.kind,
            Kind::User | Kind::Assistant | Kind::Progress | Kind::Result
        )
    }) {
        e.images = super::images::images(r, codex).len() as u8;
    }
    out
}

pub(super) fn usage(
    r: &Value,
    codex: bool,
    id: &str,
    stats: &mut collie_protocol::chat::Usage,
    forward: bool,
) {
    let mut model = None;
    let mut effort = None;
    let mut tokens = None;
    let mut window = None;
    if codex {
        let p = &r["payload"];
        if r["type"] == "turn_context" {
            model = p["model"].as_str();
            effort = p["effort"].as_str();
        } else if r["type"] == "event_msg" && p["type"] == "token_count" {
            let info = &p["info"];
            tokens = info["last_token_usage"]["total_tokens"].as_u64();
            window = info["model_context_window"].as_u64();
        }
    } else if r["sessionId"] == id
        && r["type"] == "assistant"
        && r["isSidechain"] != true
        && r["isMeta"] != true
    {
        let message = &r["message"];
        model = message["model"].as_str();
        effort = r["effort"].as_str();
        let usage = &message["usage"];
        tokens = usage["input_tokens"].as_u64().map(|input| {
            input
                .saturating_add(usage["cache_creation_input_tokens"].as_u64().unwrap_or(0))
                .saturating_add(usage["cache_read_input_tokens"].as_u64().unwrap_or(0))
        });
    }
    if let Some(m) =
        model.filter(|s| !s.is_empty() && *s != "<synthetic>" && !s.contains(char::is_control))
        && (forward || stats.model.is_none())
    {
        stats.model = Some(bounded(m, 96));
        // The effort belongs to the same reply as its model.
        stats.effort = effort
            .filter(|e| collie_protocol::chat::model_value(e))
            .map(str::to_owned);
    }
    if tokens.is_some() && (forward || stats.tokens.is_none()) {
        // Keep the reported window paired with its own token sample.
        stats.tokens = tokens;
        stats.window = window;
    }
}
