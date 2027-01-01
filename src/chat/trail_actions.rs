//! Only a new, explicit Chat submission can request a resumption. Never
//! execute an action by scanning transcript events, draft restores or replies.
use super::*;
use collie::{
    server_api::task_cleanup::Pending,
    server_id::{local, server_of},
};
use collie_protocol::{
    chat::Kind,
    reference::{Entity, Reference},
};
use serde_json::{Value, json};

fn name(word: &str, host: &str) -> Option<String> {
    if let Some(reference) = Reference::parse(word) {
        if reference.host == host
            && let Entity::Trail(id, None) = reference.entity
            && id.starts_with("feature-")
        {
            return Some(id.to_owned());
        }
        return None;
    }
    let (project, number) = word.split_once('-')?;
    (project.starts_with(|c: char| c.is_ascii_alphabetic())
        && project
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !number.is_empty()
        && number.bytes().all(|c| c.is_ascii_digit()))
    .then(|| word.to_ascii_uppercase())
}

// For "both", require a single recent, unambiguous pair. An assistant
// cannot introduce a new target by printing a link in its reply.
fn pair(entries: &[Entry], host: &str) -> Option<Vec<String>> {
    let mut turns = entries
        .iter()
        .rev()
        .filter(|e| matches!(e.kind, Kind::User | Kind::Assistant));
    let last = turns.next()?;
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| c.is_whitespace() || "[]()<>*.,;`".contains(c))
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let tokens = words(&last.text);
    let links = tokens.iter().any(|w| w.contains("/trail/"));
    let mut names = Vec::new();
    for word in tokens {
        if links && !word.contains("/trail/") {
            continue;
        }
        if let Some(key) = name(&word, host) {
            if !names.contains(&key) {
                names.push(key);
            }
        } else if links {
            return None;
        }
    }
    if names.len() != 2 {
        return None;
    }
    if last.kind == Kind::Assistant {
        let mentioned = turns
            .filter(|e| e.kind == Kind::User)
            .take(12)
            .flat_map(|e| words(&e.text))
            .filter_map(|w| name(&w, host))
            .collect::<HashSet<_>>();
        if !names.iter().all(|n| mentioned.contains(n)) {
            return None;
        }
    }
    Some(names)
}

fn command(text: &str, entries: &[Entry], host: &str) -> Option<(&'static str, Vec<String>)> {
    if text.len() > 1024 || text.contains(['\n', '\r']) {
        return None;
    }
    let line = text
        .trim()
        .trim_end_matches(['.', '!'])
        .to_ascii_lowercase();
    let mut rest = line.trim();
    rest = rest.strip_prefix("okay, ").unwrap_or(rest);
    if let Some(request) = rest
        .strip_prefix("can you ")
        .or_else(|| rest.strip_prefix("could you "))
    {
        rest = request.trim_end_matches('?');
    }
    for prefix in ["please ", "go ahead and "] {
        rest = rest.strip_prefix(prefix).unwrap_or(rest);
    }
    let (verb, mut target) = if let Some(t) = rest.strip_prefix("resume ") {
        ("resume", t)
    } else if let Some(t) = rest.strip_prefix("retry baseline ") {
        ("retry baseline", t.strip_prefix("for ").unwrap_or(t))
    } else {
        ("retry", rest.strip_prefix("retry ")?)
    };
    target = target.strip_suffix(" please").unwrap_or(target);
    target = target.strip_suffix(" for me").unwrap_or(target);
    target = target.strip_prefix("trail ").unwrap_or(target);
    let names = match target {
        "both"
        | "both of those"
        | "both trails"
        | "both of them"
        | "both of those story trails" => pair(entries, host)?,
        _ => {
            let both = target.starts_with("both ");
            let target = target.strip_prefix("both ").unwrap_or(target);
            let keys = target
                .split(" and ")
                .map(|s| name(s, host))
                .collect::<Option<Vec<_>>>()?;
            if keys.len() > 2 || (both && keys.len() != 2) || keys.first() == keys.get(1) {
                return None;
            }
            keys
        }
    };
    Some((verb, names))
}

pub(crate) struct Action {
    server: String,
    query: Value,
    pending: Pending<Value>,
    started: Instant,
}

pub(crate) fn prepare(s: &State, target: &Target, text: &str) -> Option<Action> {
    let chat = s.chat.as_ref()?;
    if !ready(s)
        || chat.archive
        || chat.launching
        || chat.panel == Panel::Request
        || chat.target.as_ref() != Some(target)
        || blocking(s).is_some()
        || agent(s)?.id != chat.owner
        || !draft_images(s, false, target).is_empty()
    {
        return None;
    }
    let server = server_of(&chat.owner);
    let worker = s.server_worker.as_ref()?;
    let host = worker.reference_host(server)?;
    // Do not infer "both" from an older transcript page or while a more
    // recent user submission still has no corresponding transcript entry.
    let context = if !chat.history && chat.outbox.is_empty() {
        chat.entries.as_slice()
    } else {
        &[]
    };
    let (verb, names) = command(text, context, &host)?;
    let query = json!({"action":"feature_chat_targets","host":host,"conversation":local(&chat.owner),
        "verb":verb,"names":names});
    let pending = worker.workflow(server, query.clone()).ok()?;
    Some(Action {
        server: server.into(),
        query,
        pending,
        started: Instant::now(),
    })
}

impl Action {
    fn advance(&mut self, s: &State) -> Result<Option<String>, String> {
        let response = match self.pending.try_recv() {
            Ok(r) => r?,
            Err(TryRecvError::Empty) => return Ok(None),
            Err(_) => return Err("Connection lost. Check Trails before retrying.".into()),
        };
        if self.query["action"] == "feature_chat_targets" {
            let worker = s.server_worker.as_ref().ok_or("Disconnected")?;
            if self.started.elapsed() > Duration::from_secs(30)
                || worker.reference_host(&self.server).as_deref() != self.query["host"].as_str()
            {
                return Err("Chat request expired or host changed. Check Trails.".into());
            }
            self.query = json!({"action":"feature_chat_resume","receipt":response["receipt"]});
            self.pending = worker
                .workflow(&self.server, self.query.clone())
                .map_err(|e| e.to_string())?;
            return Ok(None);
        }
        let items = response["results"]
            .as_array()
            .ok_or("Check the current Trail status.")?;
        Ok(Some(
            items
                .iter()
                .map(|r| {
                    let name = r["name"].as_str().unwrap_or("Feature");
                    if r["queued"] == true {
                        format!("{name} queued")
                    } else {
                        format!("{name} · {}", r["error"].as_str().unwrap_or("Check Trails"))
                    }
                })
                .collect::<Vec<_>>()
                .join(" · "),
        ))
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut messages = Vec::new();
    for mut action in std::mem::take(&mut s.chat_trail_actions) {
        match action.advance(s) {
            Ok(None) => s.chat_trail_actions.push(action),
            Ok(Some(message)) | Err(message) => messages.push(message),
        }
    }
    if !s.chat_trail_actions.is_empty() {
        tx.wake_after(Duration::from_millis(100));
    }
    if messages.is_empty() {
        return false;
    }
    s.notice = format!("Trails · {}", messages.join(" · "));
    tx.announce(&s.notice, rune::LiveRegion::Polite);
    true
}

#[cfg(test)]
pub(crate) fn fixture() -> Action {
    let (_, pending) = std::sync::mpsc::channel();
    Action {
        server: String::new(),
        query: Value::Null,
        pending,
        started: Instant::now(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_chat_commands_only() {
        for (line, verb, expected) in [
            ("Resume DEV-1001.", "resume", vec!["DEV-1001"]),
            (
                "Okay, can you please retry baseline for dev-9?",
                "retry baseline",
                vec!["DEV-9"],
            ),
            (
                "Go ahead and resume DEV-1 and DEV-2 for me.",
                "resume",
                vec!["DEV-1", "DEV-2"],
            ),
            (
                "Retry collie://k7m2/trail/feature-abc",
                "retry",
                vec!["feature-abc"],
            ),
        ] {
            let (action, names) = command(line, &[], "k7m2").unwrap();
            assert_eq!(action, verb);
            assert_eq!(names, expected);
        }
        for line in [
            "Should we resume DEV-1001?",
            "Resume DEV-1001?",
            "Don't resume DEV-1001",
            "Resume DEV-1 if it is safe",
            "Please explain how to resume DEV-1",
            "Approve the plan",
            "Resume collie://abcd/trail/feature-abc",
            "Resume collie://k7m2/trail/feature-abc/step/a",
            "Resume DEV-1 and DEV-1",
            "Resume DEV-1 and DEV-2 and DEV-3",
            "Retry both DEV-1",
            "Resume DEV-1\nDon't do this",
            "Resume both",
            "Resume all",
        ] {
            assert!(command(line, &[], "k7m2").is_none(), "{line}");
        }
    }

    #[test]
    fn both_requires_two_previously_named_targets_in_the_current_exchange() {
        let mut entries = super::super::tests::page(0, 2).entries;
        entries[0].text = "Look at DEV-1 and DEV-2".into();
        entries[1].kind = Kind::Assistant;
        entries[1].text = "Both DEV-1 and DEV-2 failed.".into();
        let parse = |e: &[Entry]| command("Resume both of those", e, "k7m2");
        assert_eq!(parse(&entries).unwrap().1, ["DEV-1", "DEV-2"]);
        for reply in [
            "DEV-1",
            "DEV-1 DEV-3",
            "DEV-1 DEV-2 DEV-3",
            "DEV-1 and DEV-2 collie://else/trail/feature-other",
        ] {
            entries[1].text = reply.into();
            assert!(parse(&entries).is_none());
        }
        entries[0].text = "collie://k7m2/trail/feature-a collie://k7m2/trail/feature-b".into();
        entries[1].text =
            "[DEV-1](collie://k7m2/trail/feature-a) [DEV-2](collie://k7m2/trail/feature-b)".into();
        assert_eq!(parse(&entries).unwrap().1, ["feature-a", "feature-b"]);
    }
}
