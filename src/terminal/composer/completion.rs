//! Completion is an edit to the focused draft. Only the existing Send path
//! can deliver text to Rex.
use crate::{
    State,
    command_ui::navigation,
    theme,
    ui::{chrome_button, color, label, type_scale},
};
use collie::{
    backend::Target,
    server_api::{Provider, chat::Pending},
};
use collie_protocol::chat::{Completion, completion_name};
use rune::{Align, El, Key, KeyEvent, Side, TextEdit, Tx, col};
use std::{
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

const INPUT: &str = "compact-terminal-input";
const LIST: &str = "composer-suggestions";
const RETROS: [(&str, &str); 2] = [
    ("collie-retro", "Reflect on this session and save learnings"),
    ("collie-retro-consume", "Review or apply accepted improvements"),
];

// Selection only edits the draft. Expand on Send so both providers receive
// the same request, including on hosts without a personal slash command.
pub(super) fn retro_prompt(text: &str) -> Option<String> {
    let head = text.split_whitespace().next()?.strip_prefix('/')?;
    let (name, _) = RETROS.iter().find(|(name, _)| *name == head)?;
    let flag = if *name == "collie-retro-consume" { " --consume" } else { "" };
    Some(format!("Follow `collie retro skill{flag}` on this host for {}", text.trim()))
}

const CODEX: &[(&str, &str)] = &[
    ("compact", "Summarize this conversation"),
    ("diff", "Show changes in Terminal"),
    ("export", "Save this conversation as Markdown"),
    ("fork", "Branch this conversation"),
    ("goal", "Set a goal for the conversation"),
    ("hooks", "Inspect hooks in Terminal"),
    ("init", "Create an AGENTS.md file"),
    ("mcp", "Inspect connected MCP servers"),
    ("mention", "Mention a file"),
    ("model", "Choose model and effort"),
    ("new", "Start a conversation"),
    ("permissions", "Configure permissions in Terminal"),
    ("plan", "Switch to plan mode"),
    ("plugins", "Manage plugins in Terminal"),
    ("rename", "Rename this conversation"),
    ("resume", "Resume a conversation in Terminal"),
    ("review", "Review code changes"),
    ("skills", "Browse skills in Terminal"),
    ("status", "Show session information in Terminal"),
    ("theme", "Choose a theme in Terminal"),
    ("usage", "Show usage in Terminal"),
];
const CLAUDE: &[(&str, &str)] = &[
    ("clear", "Start a new conversation"),
    ("compact", "Summarize this conversation"),
    ("context", "Show context usage"),
    ("help", "Open help in Terminal"),
    ("model", "Choose model and effort"),
    ("permissions", "Configure permissions in Terminal"),
    ("skills", "Browse skills in Terminal"),
    ("theme", "Choose a theme in Terminal"),
    ("terminal-setup", "Configure terminal shortcuts"),
];

#[derive(PartialEq, Eq, Clone)]
struct Owner {
    target: Target,
    review: bool,
    id: String,
    provider: Provider,
    cwd: String,
    scope: String,
}

#[derive(PartialEq, Eq, Clone)]
struct Token {
    start: usize,
    end: usize,
    prefix: char,
    query: String,
}

fn token(d: &TextEdit, provider: Provider) -> Option<Token> {
    if d.is_composing() || d.anchor != d.focus {
        return None;
    }
    let before = d.text.get(..d.focus)?;
    let word = before.rsplit(char::is_whitespace).next()?;
    let start = d.focus - word.len();
    let prefix = word.chars().next()?;
    match prefix {
        '/' if start == 0 => {}
        '$' if provider == Provider::Codex => {}
        _ => return None,
    }
    let query = &word[1..];
    if !query.is_empty() && !completion_name(query) {
        return None;
    }
    let tail = &d.text[d.focus..];
    let end = d.focus
        + tail
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(b))
            .count();
    Some(Token {
        start,
        end,
        prefix,
        query: query.into(),
    })
}

fn current(s: &State, tx: &Tx) -> Option<(Owner, Token)> {
    if tx.focused() != Some(INPUT) || s.window_focused == Some(false) || s.retry_send.is_some() {
        return None;
    }
    let review = tx.focus_within("review-agent");
    let (target, drafts) = if review {
        if navigation::review_handoff_pending(s) {
            return None;
        }
        (&s.review_agent_route()?.target, &s.compact_review_drafts)
    } else {
        if navigation::command_handoff_pending(s)
            // Only a live provider prompt takes the next keys. A Collie decision or an
            // asynchronous question leaves the conversation free for commands.
            || (crate::chat::visible(s) && crate::chat::guarded(s))
        {
            return None;
        }
        (s.snapshot.selected.as_ref()?, &s.compact_drafts)
    };
    let draft = drafts.get(target)?;
    let mut agents = s
        .attention
        .agents
        .iter()
        .filter(|a| a.target == *target && !a.background_viewer && a.archived_at.is_none());
    let agent = agents.next()?;
    if agent.starting
        || agents.next().is_some()
        || super::sending(s, review, target)
        || crate::chat::input_owner(s, target).is_some_and(|owner| owner != agent.id)
    {
        return None;
    }
    let token = token(draft, agent.provider)?;
    Some((
        Owner {
            target: target.clone(),
            review,
            id: agent.id.clone(),
            provider: agent.provider,
            cwd: agent.cwd.clone(),
            scope: s.command.chat_scope(),
        },
        token,
    ))
}

#[derive(Default)]
pub(crate) struct Menu {
    owner: Option<Owner>,
    pending: Option<Pending<Vec<Completion>>>,
    loaded: Option<Instant>,
    catalog: Vec<Completion>,
    token: Option<Token>,
    matches: Vec<Completion>,
    selected: usize,
    dismissed: bool,
}

fn ranked(provider: Provider, t: &Token, catalog: &[Completion]) -> Vec<Completion> {
    let mut items = if provider == Provider::Codex && t.prefix == '/' {
        vec![]
    } else {
        catalog.to_vec()
    };
    if t.prefix == '/' {
        for &(name, description) in if provider == Provider::Codex {
            CODEX
        } else {
            CLAUDE
        } {
            if !items.iter().any(|c| c.name == name) {
                items.push(Completion {
                    name: name.into(),
                    description: description.into(),
                })
            }
        }
        for (name, description) in collie::server_api::flock::COMMANDS.into_iter().chain(RETROS) {
            // The slash namespace belongs to the local command on both
            // providers. Never offer a lookalike that cannot be submitted.
            items.retain(|c| c.name != name);
            items.push(Completion {
                name: name.into(),
                description: description.into(),
            });
        }
    }
    let query = t.query.to_ascii_lowercase();
    items.retain(|c| completion_name(&c.name) && c.name.to_ascii_lowercase().contains(&query));
    items.sort_by_cached_key(|c| {
        let name = c.name.to_ascii_lowercase();
        // Preserve the existing keyboard order for a bare slash.
        let retro = query.is_empty() && RETROS.iter().any(|(cmd, _)| *cmd == name);
        (retro, name != query, !name.starts_with(&query), name)
    });
    items
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some((owner, t)) = current(s, tx) else {
        let m = &mut s.completion;
        m.matches.clear();
        return m.token.take().is_some();
    };
    if s.completion.owner.as_ref() != Some(&owner) {
        s.completion = Menu {
            owner: Some(owner.clone()),
            ..Default::default()
        };
    }
    let chat = crate::chat::active(s);
    let m = &mut s.completion;
    let edited = m.token.as_ref() != Some(&t);
    let mut changed = edited;
    if changed {
        m.dismissed = false;
        if m.token.is_none()
            && m.loaded
                .is_none_or(|when| when.elapsed() > Duration::from_secs(60))
        {
            m.loaded = None;
            m.catalog.clear();
        }
        m.token = Some(t.clone());
    }
    if m.dismissed {
        return false;
    }
    if m.loaded.is_none()
        && m.pending.is_none()
        && (t.prefix == '$' || owner.provider == Provider::Claude)
    {
        if !s.demo {
            m.pending = s
                .server_worker
                .as_ref()
                .and_then(|w| w.completions(&owner.id).ok());
        }
        if m.pending.is_none() {
            m.loaded = Some(Instant::now())
        }
    }
    if let Some(pending) = &m.pending {
        match pending.try_recv() {
            Err(TryRecvError::Empty) => tx.wake_after(Duration::from_millis(40)),
            result => {
                m.catalog = result.ok().and_then(Result::ok).unwrap_or_default();
                m.pending = None;
                m.loaded = Some(Instant::now());
                changed = true;
            }
        }
    }
    if changed {
        // A late catalog must not change a row the user already navigated to.
        let mut matches = ranked(owner.provider, &t, &m.catalog);
        if t.prefix == '/' {
            let host = collie::server_id::server_of(&owner.id);
            let workflows = s
                .server_worker
                .as_ref()
                .is_some_and(|w| w.supports_workflows(host));
            let native = s.server_worker.as_ref().is_some_and(|w| w.supports_flock(host));
            matches.retain(|item| {
                if RETROS.iter().any(|(name, _)| item.name == *name) {
                    return !owner.review && chat;
                }
                !local(item) || supported(&item.name, workflows, native)
            });
        }
        m.selected = if edited || m.selected == 0 {
            0
        } else {
            m.matches
                .get(m.selected)
                .and_then(|old| matches.iter().position(|item| item.name == old.name))
                .unwrap_or(0)
        };
        m.matches = matches;
        tx.scroll_to_y(LIST, (m.selected.saturating_sub(2) * 48) as f32);
    }
    changed
}

fn apply(draft: &mut TextEdit, t: &Token, name: &str) {
    let suffix = if draft.text[t.end..].starts_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    draft.set_selection(t.start, t.end);
    draft.insert(&format!("{}{name}{suffix}", t.prefix));
}

fn local(item: &Completion) -> bool {
    collie::server_api::flock::COMMANDS.contains(&(item.name.as_str(), item.description.as_str()))
}

fn supported(name: &str, workflows: bool, native: bool) -> bool {
    match name {
        "trails" | "collie-workflows" => workflows,
        _ => native,
    }
}

fn choose(s: &mut State, tx: &mut Tx, index: usize) -> bool {
    let Some((owner, t)) = current(s, tx) else {
        return false;
    };
    let m = &mut s.completion;
    if m.dismissed || m.owner.as_ref() != Some(&owner) || m.token.as_ref() != Some(&t) {
        return false;
    }
    let Some(item) = m.matches.get(index) else {
        return m.pending.is_some();
    };
    let draft = if owner.review {
        &mut s.compact_review_drafts
    } else {
        &mut s.compact_drafts
    };
    if t.prefix == '/' && local(item) {
        let input = draft.get_mut(&owner.target).unwrap();
        let line = format!("/{}{}", item.name, &input.text[t.end..]);
        m.dismissed = true;
        return intercept(s, tx, owner.review, &owner.target, &line);
    }
    apply(draft.get_mut(&owner.target).unwrap(), &t, &item.name);
    m.dismissed = true;
    super::draft_changed(s, owner.review, &owner.target);
    tx.instant();
    true
}

pub(super) fn intercept(
    s: &mut State,
    tx: &mut Tx,
    review: bool,
    target: &Target,
    line: &str,
) -> bool {
    let Some(command) = collie::server_api::flock::command(line) else {
        return false;
    };
    if !crate::chat::draft_images(s, review, target).is_empty() || super::attaching(s, target) {
        s.notice = "Remove attachments before opening Trails. Your draft is unchanged.".into();
        return true;
    }
    let mut agents = s
        .attention
        .agents
        .iter()
        .filter(|a| a.target == *target && !a.background_viewer && a.archived_at.is_none());
    let Some(agent) = agents.next() else {
        s.notice = "Open Trails from a connected Collie task.".into();
        return true;
    };
    let id = agent.id.clone();
    let host = collie::server_id::server_of(&id);
    if agent.starting
        || agents.next().is_some()
        || crate::chat::input_owner(s, target).is_some_and(|other| other != id)
        || !s.server_worker.as_ref().is_some_and(|w| {
            // The two bare entry points work on older workflow-only hosts.
            let bare = line.split_whitespace().nth(1).is_none();
            let native = w.supports_flock(host);
            if bare {
                supported(command, w.supports_workflows(host), native)
            } else {
                native
            }
        })
    {
        s.notice = "Trails is unavailable for this task. Check its Collie Server version.".into();
        return true;
    }
    let cwd = agent.cwd.clone();
    let q = match collie::server_api::flock::parse(line, &cwd) {
        Ok(q) => q,
        Err(e) => {
            s.notice = format!("Trails · {e}");
            return true;
        }
    };
    if let Some(input) = super::drafts_mut(s, review).get_mut(target) {
        input.set_selection(0, input.text.len());
        input.insert("");
    }
    s.completion.dismissed = true;
    super::draft_changed(s, review, target);
    crate::workflows_ui::launch(s, tx, &id, &cwd, q);
    true
}

pub(crate) fn accept(s: &mut State, tx: &mut Tx) -> bool {
    poll(s, tx);
    choose(s, tx, s.completion.selected)
}

pub(crate) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if tx.focused() != Some(INPUT)
        || event.mods != Default::default()
        || !matches!(
            event.key,
            Key::Escape | Key::Up | Key::Down | Key::Tab | Key::Enter
        )
    {
        return false;
    }
    poll(s, tx);
    let m = &mut s.completion;
    if m.dismissed || m.token.is_none() || (m.matches.is_empty() && m.pending.is_none()) {
        return false;
    }
    let n = m.matches.len();
    match event.key {
        Key::Escape => m.dismissed = true,
        Key::Enter | Key::Tab => return choose(s, tx, s.completion.selected),
        Key::Up | Key::Down if n > 0 => {
            m.selected = (m.selected + if event.key == Key::Down { 1 } else { n - 1 }) % n;
            tx.scroll_into_view_in(LIST, format!("completion-{}", m.selected));
        }
        _ => return false,
    }
    tx.instant();
    true
}

pub(crate) fn field(s: &State, input: El) -> El {
    let m = &s.completion;
    let input = input.on_input_selection(|_: &mut State, tx| tx.request_poll());
    if m.token.is_some() && !m.dismissed && !m.matches.is_empty() {
        input
            .controls(LIST)
            .active_descendant(format!("completion-{}", m.selected))
    } else {
        input
    }
}

pub(crate) fn view(s: &State, width: f32, height: f32) -> Option<El> {
    let m = &s.completion;
    let t = m.token.as_ref()?;
    if m.dismissed || (m.matches.is_empty() && m.pending.is_none()) {
        return None;
    }
    let mut menu = col()
        .key(LIST)
        .role("menu")
        .label("Commands and skills")
        .anchored_fit(INPUT, Side::Top, Align::Start, 6.)
        .w((width - 24.).clamp(120., 420.))
        .max_h((height * 0.42).clamp(60., 252.))
        .padding(4.)
        .radius(8.)
        .border(1., color(theme::BORDER))
        .fill(color(theme::PANEL))
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(5.);
    if m.matches.is_empty() {
        menu = menu.child(label("Loading suggestions…").padding(10.));
    }
    for (i, item) in m.matches.iter().enumerate() {
        let name = format!("{}{}", t.prefix, item.name);
        let expected = item.name.clone();
        let button = chrome_button(
            &format!("completion-{i}"),
            "",
            m.selected == i,
            move |s, tx| {
                if s.completion
                    .matches
                    .get(i)
                    .is_some_and(|c| c.name == expected)
                {
                    choose(s, tx, i);
                }
            },
        )
        .preserve_focus_on_press(true)
        .focusable(false)
        .h(48.)
        .w_full()
        .label(format!("{name} {}", item.description))
        .child(
            col()
                .min_w(0.)
                .grow(1.)
                .child(
                    label(name)
                        .font(type_scale::emphasis())
                        .color(color(theme::TEXT))
                        .truncate(),
                )
                .children((!item.description.is_empty()).then(|| {
                    label(&item.description)
                        .font(type_scale::metadata())
                        .truncate()
                })),
        );
        menu = menu.child(button);
    }
    Some(menu)
}

#[cfg(feature = "desktop")]
pub(crate) fn fixture_ready(s: &State) -> bool {
    matches!(s.completion.matches.as_slice(), [item] if item.name == "fixture-review")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retro_suggestions_are_editable_and_expand_only_exact_commands() {
        for provider in [Provider::Claude, Provider::Codex] {
            let t = token(&TextEdit::new("/collie-ret"), provider).unwrap();
            let items = ranked(provider, &t, &[Completion {
                name: "collie-retro".into(), description: "Personal".into(),
            }]);
            assert_eq!(items.len(), 2);
            assert!(items.iter().all(|item| !local(item)));
        }
        let request = "/collie-retro focus on step 2";
        let prompt = retro_prompt(request).unwrap();
        assert!(prompt.contains("retro skill`") && prompt.ends_with(request));
        assert!(retro_prompt("/collie-retro-consume --pending").unwrap().contains("skill --consume"));
        for other in ["/retro", "/retro-consume", "/collie-retros", "Explain /collie-retro"] {
            assert!(retro_prompt(other).is_none());
        }
    }

    #[test]
    fn discovery_reserves_only_local_names_on_both_providers() {
        let catalog = ["trail-review", "collie-workflows", "review-flow"].map(|name| Completion {
            name: name.into(),
            description: "Personal".into(),
        });
        for provider in [Provider::Claude, Provider::Codex] {
            let t = token(&TextEdit::new("/"), provider).unwrap();
            let items = ranked(provider, &t, &catalog);
            assert!(!items.iter().any(|item| item.name.starts_with("flock")));
            for (name, _) in collie::server_api::flock::COMMANDS {
                let mut matches = items.iter().filter(|item| item.name == name);
                assert!(local(matches.next().unwrap()));
                assert!(matches.next().is_none());
                assert!(!supported(name, false, false));
                assert_eq!(
                    supported(name, true, false),
                    matches!(name, "trails" | "collie-workflows")
                );
                assert!(supported(name, true, true));
            }
            if provider == Provider::Claude {
                assert!(
                    items
                        .iter()
                        .any(|item| item.name == "review-flow" && !local(item))
                );
            }
        }
    }

    #[test]
    fn only_complete_in_the_intended_context() {
        for text in [
            "before /co",
            "path/to",
            "a$co",
            "$9.00 ",
            "/model foo",
            "/path/to",
            "$$",
        ] {
            assert!(
                token(&TextEdit::new(text), Provider::Codex).is_none(),
                "{text}"
            );
        }
        assert!(token(&TextEdit::new("$co"), Provider::Claude).is_none());
        let mut draft = TextEdit::new("é $co");
        draft.set_selection(1, draft.text.len());
        assert!(token(&draft, Provider::Codex).is_none());
    }

    #[test]
    fn mid_draft_edit_preserves_arguments_and_ranks_prefix_first() {
        let mut draft = TextEdit::new("é $codex with arguments");
        let caret = "é $co".len();
        draft.set_selection(caret, caret);
        let t = token(&draft, Provider::Codex).unwrap();
        let catalog = ["a-code", "code", "co"].map(|name| Completion {
            name: name.into(),
            description: String::new(),
        });
        let ranked = ranked(Provider::Codex, &t, &catalog);
        assert_eq!(
            ranked.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            ["co", "code", "a-code"]
        );
        apply(&mut draft, &t, "code");
        assert_eq!(draft.text, "é $code with arguments");
    }
}
