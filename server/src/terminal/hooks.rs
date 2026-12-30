//! Offline provider tool events. Validate the event before touching state.
//! Session registration, retirement and tool writes share the immediate lock.
mod activity;
mod approvals;
pub mod briefs;
pub(crate) mod chat_permission;
mod completion;
mod delegation;
mod links;
mod questions;
mod registration;
mod review_prompt;
use registration::Registration;
pub(crate) use registration::require_idle;
mod reply;
pub(crate) mod stalled;
mod titles;
use super::pins;
use crate::{database, host, rex};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;
use uuid::Uuid;

fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

struct Hook<'a> {
    db: &'a Connection,
    root: &'a Path,
    provider: &'a str,
    conversation: String,
    turn: String,
    child: Option<String>,
    address: [String; 2],
    agent: Option<String>,
    payload: &'a Value,
    event: &'a str,
    tool: &'a str,
}

/// Import a conversation before starting its provider. Background viewers
/// never deliver SessionStart, so register them under the ticket claim lock.
pub(crate) struct Import {
    registration: Registration,
    payload: Value,
}
impl Import {
    pub async fn prepare(cwd: &Path, title: &str, viewer: bool) -> Result<Self> {
        let payload = serde_json::json!({"source":"resume","cwd":cwd,"session_title":title});
        let mut registration = Registration::prepare(&payload).await?;
        registration.viewer = viewer;
        registration.imported = true;
        Ok(Self {
            registration,
            payload,
        })
    }
    pub fn register(
        self,
        db: &Connection,
        root: &Path,
        provider: &str,
        conversation: &str,
        address: &[String; 2],
    ) -> Result<String> {
        anyhow::ensure!(
            super::active_agent(db, &address[0], &address[1])?.is_none(),
            "This terminal already owns another conversation."
        );
        let mut hook = Hook {
            db,
            root,
            provider,
            conversation: conversation.to_owned(),
            turn: String::new(),
            child: None,
            address: address.clone(),
            agent: None,
            payload: &self.payload,
            event: "SessionStart",
            tool: "",
        };
        hook.register(&self.registration)?;
        hook.agent
            .ok_or_else(|| anyhow::anyhow!("Could not register the conversation."))
    }
}

fn identity(raw: &Value) -> Option<String> {
    Some(Uuid::parse_str(raw.as_str()?).ok()?.to_string())
}

pub enum Outcome {
    Permission(bool),
    Handled,
    Context { event: String, text: String },
}

#[tokio::main(flavor = "current_thread")]
pub async fn record(provider: &str, raw: &[u8]) -> Result<Outcome> {
    let payload: Value =
        serde_json::from_slice(raw).map_err(|_| anyhow::anyhow!("Invalid provider hook JSON"))?;
    anyhow::ensure!(payload.is_object(), "Expected a provider hook object");
    let event = payload["hook_event_name"].as_str().unwrap_or_default();
    let delegated = provider == "codex" && !payload["agent_id"].is_null();
    // Codex writes a session's title from a second thread with the session's hooks,
    // and never saves that thread. Only a saved conversation can own the terminal.
    if provider == "codex" && !delegated && payload.get("transcript_path") == Some(&Value::Null) {
        return Ok(Outcome::Handled);
    }
    let start = event == "SessionStart";
    // Claude's detached worker and its spare inherit the Rex address and
    // launch stamp. Only the interactive process can register that pane.
    // Explicit background viewers register through Import instead.
    if start
        && provider == "claude"
        && std::env::var_os("CLAUDE_CODE_SESSION_KIND").is_some_and(|kind| kind == "bg")
    {
        return Ok(Outcome::Handled);
    }
    let compact = start && payload["source"] == "compact";
    let primary = payload["agent_id"].is_null() && payload["source"] != "fork";
    let guidance = if start && primary {
        briefs::agent_guidance()
    } else {
        ""
    };
    if compact && guidance.is_empty() {
        return Ok(Outcome::Handled);
    }
    let lifecycle = start
        || matches!(event, "UserPromptSubmit" | "Stop")
        || (delegated && matches!(event, "SubagentStart" | "SubagentStop"))
        || matches!(
            (provider, event),
            ("codex", "Interrupt") | ("claude", "SessionEnd")
        );
    if delegated && matches!(event, "SessionStart" | "Stop" | "Interrupt") {
        return Ok(Outcome::Handled);
    }
    if !lifecycle
        && !matches!(
            event,
            "PreToolUse" | "PermissionRequest" | "PostToolUse" | "PostToolUseFailure"
        )
    {
        // Providers may add events to existing hook groups. The legacy
        // handlers also ignore events outside their supported lifecycle.
        return Ok(Outcome::Handled);
    }
    let Some(conversation) = identity(&payload["session_id"]) else {
        // A start must identify its owner. Claude ignores invalid IDs on
        // subsequent events. Codex ignores missing IDs but rejects bad strings.
        if (start && !compact) || (provider == "codex" && payload["session_id"].is_string()) {
            anyhow::bail!("Missing or invalid provider session ID");
        }
        return Ok(Outcome::Handled);
    };
    let tool = payload["tool_name"].as_str().unwrap_or_default();
    if !lifecycle && !payload["tool_name"].is_string() {
        return Ok(Outcome::Handled);
    }
    let mut child = None;
    let mut turn = String::new();
    if provider == "codex" && !start {
        if let Some(id) = payload["turn_id"].as_str().filter(|id| !id.is_empty()) {
            turn = digest(id);
        } else if event != "UserPromptSubmit" || delegated {
            return Ok(Outcome::Handled);
        }
        if delegated {
            let Some(id) = identity(&payload["agent_id"]).filter(|c| c != &conversation) else {
                return Ok(Outcome::Handled);
            };
            turn = digest(&format!("{id}:{turn}"));
            child = Some(id);
        }
        if event == "PostToolUseFailure" {
            return Ok(Outcome::Handled);
        }
    }
    let root = host::state()?;
    let mut db = database::initialize(&root)?;
    let address = rex::terminal().await?;
    let mut registration = if start && !compact {
        Some(Registration::prepare(&payload).await?)
    } else {
        None
    };
    loop {
        let mut registered = false;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        database::check(&tx)?;
        let agent = super::active_agent(&tx, &address[0], &address[1])?;
        let mut hook = Hook {
            db: &tx,
            root: &root,
            provider,
            conversation: conversation.clone(),
            child: child.clone(),
            turn: turn.clone(),
            address: address.clone(),
            agent,
            payload: &payload,
            event,
            tool,
        };
        if compact {
            // Refresh context only. Re-registering can relocate an unrelated session
            // or reset the current turn while its tools are still running.
            if hook.agent.is_none() || !hook.eligible()? {
                return Ok(Outcome::Handled);
            }
        } else if start {
            hook.register(registration.as_ref().unwrap())?;
            registered = true;
        } else {
            let eligible = hook.eligible()?;
            if provider == "codex" && !delegated && event == "UserPromptSubmit" {
                if !eligible && (turn.is_empty() || !hook.returning_parent()?) {
                    return Ok(Outcome::Handled);
                }
                let implicit = !eligible || hook.agent.is_none();
                if implicit && registration.is_none() {
                    // Discovery may launch Git. Recheck ownership and replay
                    // state under a fresh transaction when it returns.
                    drop(tx);
                    registration = Some(Registration::prepare(&payload).await?);
                    continue;
                }
                if !turn.is_empty()
                    && tx.execute(
                        "INSERT INTO codex_turns VALUES(?,?,0) ON CONFLICT DO NOTHING",
                        params![conversation, turn],
                    )? == 0
                {
                    return Ok(Outcome::Handled);
                }
                if implicit {
                    hook.register(registration.as_ref().unwrap())?;
                    registered = true;
                }
                hook.begin()?;
            } else if eligible && event == "PermissionRequest" {
                let prompt = hook.approval(raw)?;
                tx.commit()?;
                return Ok(prompt
                    .and_then(|p| p.wait(&root, &db))
                    .map_or(Outcome::Handled, Outcome::Permission));
            } else if eligible {
                hook.apply(raw)?;
            }
        }
        let mut text = guidance.to_owned();
        if (!guidance.is_empty() || (primary && event == "UserPromptSubmit" && hook.eligible()?))
            && let Some(agent) = hook.agent.as_deref()
        {
            // Already-running and implicitly registered sessions can miss SessionStart.
            if event == "UserPromptSubmit" && briefs::explicit_only() {
                text.push_str("Use collie-hq ask --decision for choices and missing input instead of request_user_input, request_user_input_async or AskUserQuestion. Keep permissions native. See collie-hq skill.\n");
            }
            let notice = event == "UserPromptSubmit"
                && payload["prompt"].as_str().is_some_and(|text| {
                    text.starts_with("Collie · ") && text.contains("collie-hq inspect 'collie://")
                });
            let pending = super::decisions::pending(&tx, agent)?;
            if notice {
                text.push_str("Inspect the referenced responses only. After reading, run collie-hq ack-inbox URL for batch answers. Reply separately to each follow_up with collie-hq decision ID --revision N --reply TEXT. Leave other decisions open.");
            } else if !pending.summaries.is_empty() {
                text.push_str(&format!(
                    "Collie decisions here: {}. Read each with collie-hq decision ID. \
                     For state answered, read and acknowledge with collie-hq decision ID --revision N --ack. \
                     For follow_up, use --revision N --reply TEXT and revise choices when needed (see collie-hq skill). If the user clearly answered in this chat, \
                     record --revision N --answer TEXT. A clarification is not an answer. Never resolve unrelated questions.",
                    pending.summaries.join(", ")
                ));
            }
            if pending.follow_up {
                text.push_str("\nPut the full explanation in --reply using the same Markdown as Chat. Preserve **key points**, `code` for paths and identifiers, and real line breaks for lists. Keep simple replies short. Shell-quote Markdown literally.");
            }
        }
        let agent = hook.agent.clone().filter(|_| registered);
        tx.commit()?;
        // Tell a typed or interactive wrapper which conversation its provider
        // now runs, so it never restarts an earlier one.
        if let (Some(agent), Some(run)) = (agent, registration.as_ref().and_then(|r| r.run())) {
            let _ = crate::launch::resume::register_run(&root, &run, &agent);
        }
        if !text.is_empty() {
            return Ok(Outcome::Context {
                event: event.to_owned(),
                text,
            });
        }
        return Ok(Outcome::Handled);
    }
}

impl Hook<'_> {
    fn eligible(&self) -> Result<bool> {
        let tracked: Option<String> = self
            .db
            .query_row(
                "SELECT id FROM agent_sessions WHERE provider=? AND agent_id=?",
                params![self.provider, self.conversation],
                |r| r.get(0),
            )
            .optional()?;
        // Both absent means the hook raced SessionStart. Keep its identity
        // private until that conversation is bound to the terminal.
        if tracked != self.agent {
            return Ok(false);
        }
        if self.provider == "codex"
            && (matches!(
                self.event,
                "PreToolUse" | "PermissionRequest" | "SubagentStart"
            ) || (self.child.is_some() && self.event == "UserPromptSubmit"))
            && self
                .db
                .prepare("SELECT 1 FROM codex_turns WHERE conversation=? AND turn=? AND retired=1")?
                .exists(params![self.conversation, self.turn])?
        {
            return Ok(false);
        }
        Ok(true)
    }
    fn apply(&self, raw: &[u8]) -> Result<()> {
        if let Some(child) = &self.child
            && matches!(
                self.event,
                "SubagentStart" | "SubagentStop" | "UserPromptSubmit"
            )
        {
            return self.delegation(child);
        }
        if self.event == "UserPromptSubmit" {
            return self.begin();
        }
        if matches!(self.event, "SessionEnd" | "Interrupt" | "Stop") {
            return self.finish();
        }
        if self.event.starts_with("PostToolUse") {
            if let Some(agent) = self.agent.as_deref() {
                self.links(agent)?;
            }
            if self.provider != "codex" || self.tool != "request_user_input" {
                self.approval(raw)?;
            }
        }
        self.question()
    }
    fn ask(&self, key: &str, body: &str, kind: &str, details: Option<Value>) -> Result<()> {
        let owner = format!("{}:{}", self.provider, self.conversation);
        pins::current(self.db, self.address.clone())?.hook(&owner, key, body, kind, details)
    }
}

pub(crate) fn resolve_approvals(
    db: &Connection,
    agent: &str,
    address: &[String; 2],
    now: i64,
) -> Result<()> {
    db.execute("UPDATE questions SET resolved=? WHERE agent=? AND session=? AND block=? AND kind='approval'
        AND resolved IS NULL",params![now,agent,address[0],address[1]])?;
    Ok(())
}

pub(crate) fn remove_markers(root: &Path, address: &[String; 2]) -> Result<()> {
    if address.iter().any(|id| id.contains('/')) {
        return Ok(());
    }
    for directory in ["claude-permissions", "codex-permissions"] {
        match std::fs::remove_file(root.join(directory).join(address.join("_"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => (),
        }
    }
    Ok(())
}

pub(crate) fn relocate(db: &Connection, agent: &str, address: &[String; 2]) -> Result<()> {
    for table in ["questions", "waits", "reports", "task_notes"] {
        db.execute(
            &format!("UPDATE {table} SET session=?,block=? WHERE agent=?"),
            params![address[0], address[1], agent],
        )?;
    }
    Ok(())
}
