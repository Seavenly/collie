//! Only opaque coordinates live in preferences. Never persist transcript text.
use super::*;
use command_ui::CommandView;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub(crate) struct Visit {
    pub chat: Option<bool>,
    pub quiet: bool,
    pub permissions: bool,
    pub generation: String,
    pub reading: Option<u64>,
    pub inset: i32,
    pub read_through: Option<u64>,
    pub marks: Vec<(u64, u32)>,
}

#[derive(Default)]
pub(crate) struct Routing {
    pub(crate) wake: Option<rune::Waker>,
    current: Option<(String, Target, String)>,
    recent: std::collections::VecDeque<Cached>,
    pending: bool,
    completion: Option<(String, Target, Instant)>,
}

// Keep only completed tail windows, never UI actions, requests, drafts or
// credentials. The cursor is usable before validation, the content is not.
pub(super) struct Cached {
    scope: String,
    owner: String,
    target: Target,
    pub(super) page: Page,
    pub(super) thumbnails: images::Thumbnails,
}

impl Cached {
    fn matches(&self, chat: &Chat) -> bool {
        self.scope == chat.scope && self.owner == chat.owner
            && Some(&self.target) == chat.target.as_ref()
    }
}

pub(super) fn retire(s: &mut State) {
    let Some(mut c) = s.chat.take() else { return };
    if c.archive || c.launching || !c.validated || c.history || c.error.is_some()
        || c.entries.is_empty() || c.generation.is_empty() || c.end != c.source_end
    {
        return;
    }
    let recent = &mut s.chat_routing.recent;
    recent.retain(|item| !item.matches(&c) && item.scope == c.scope);
    let Some(target) = c.target else { return };
    c.thumbnails.park();
    recent.push_front(Cached {
        scope: c.scope, owner: c.owner, target, thumbnails: c.thumbnails,
        page: Page {
            generation: c.generation, start: c.start, end: c.end,
            source_end: c.source_end, newer: false, entries: c.entries, usage: c.usage,
        },
    });
    // Each window is already bounded (WINDOW_ENTRIES and WINDOW_BYTES) plus one record.
    recent.truncate(3);
}

pub(crate) fn completed(s: &mut State, id: String, target: Target) {
    s.chat_routing.completion = Some((id, target, Instant::now() + Duration::from_secs(8)));
}

pub(super) fn save(s: &mut State, mode: Option<bool>) {
    let Some(c) = &s.chat else { return };
    if c.launching {
        return;
    }
    let id = c.owner.clone();
    let mut v = c.visit.clone();
    if let Some(mode) = mode
        && !c.archive
    {
        v.chat = Some(mode);
    }
    if c.validated
        && !c.generation.is_empty()
        && c.generation == v.generation
        && !c.search
        && c.panel == Panel::None
        && !matches!(c.request, ReadPage::Jump(_) | ReadPage::Latest)
    {
        if !c.away && !c.history && c.restore.is_none() {
            v.read_through = Some(c.end);
        }
        v.inset = c.inset;
        v.reading = if c.away || c.history || c.restore.is_some() {
            c.anchor.or_else(|| c.entries.first().map(|e| e.offset))
        } else {
            None
        };
    }
    v.quiet = c.quiet;
    let scope = c.scope.clone();
    if c.visit != v || s.command.chat_visit(&id) != v {
        s.chat.as_mut().unwrap().visit = v.clone();
        CommandView::save_chat(s, scope, id, v);
    }
}

pub(super) fn open_launch(s: &mut State, owner: String, tx: &mut Tx) {
    let Some(target) = s.snapshot.selected.clone() else { return };
    let scope = s.command.chat_scope();
    s.chat_routing.current = Some((scope.clone(), target.clone(), owner.clone()));
    s.chat_routing.pending = false;
    terminal::search::reset(s);
    s.chat = Some(Chat {
        scope, target: Some(target), owner, launching: true, ..Default::default()
    });
    tx.focus_when_shown("compact-terminal-input", false);
}

pub(super) fn open(s: &mut State, a: hq::Agent, remember: bool, latest: bool, tx: &mut Tx) {
    let archive = a.archived_at.is_some();
    let mut visit = s.command.chat_visit(&a.id);
    if remember && !archive {
        visit.chat = Some(true);
    }
    let jump = (!latest).then_some(visit.reading).flatten();
    let mut c = Chat {
        scope: s.command.chat_scope(),
        owner: a.id.clone(),
        target: Some(a.target.clone()),
        revision: a.phase_revision,
        archive,
        quiet: visit.quiet,
        restore: jump.map(|at| (at, visit.inset)),
        visit,
        ..Default::default()
    };
    if !archive {
        s.chat_routing.current = Some((c.scope.clone(), a.target, a.id));
        terminal::search::reset(s);
    }
    retire(s);
    if !archive && !latest
        && let Some(i) = s.chat_routing.recent.iter().position(|item| item.matches(&c)
            && item.page.generation == c.visit.generation
            && jump.is_none_or(|at| item.page.entries.iter().any(|entry| entry.offset == at)))
    {
        c.cached = s.chat_routing.recent.remove(i);
    }
    let fetch_anchor = jump.filter(|_| c.cached.is_none());
    if fetch_anchor.is_some() {
        c.generation = c.visit.generation.clone();
    }
    s.chat = Some(c);
    if remember {
        save(s, Some(true));
    }
    tx.focus_when_shown(LOG, false);
    if let Some(offset) = fetch_anchor {
        super::jump(s, offset, tx);
    } else {
        read_page(
            s,
            if latest {
                ReadPage::Latest
            } else {
                ReadPage::Next
            },
            tx,
        );
        if jump.is_none() {
            tx.scroll_to_bottom_instant(LOG);
        }
    }
}

pub(crate) fn archived(s: &mut State, id: &str, at: u64, tx: &mut Tx) {
    let Some(a) = s
        .archive
        .agents
        .iter()
        .find(|a| a.id == id && a.archived_at == Some(at) && !a.starting && !a.archive_cleaning)
        .cloned()
    else {
        return;
    };
    save(s, None);
    s.chat_routing.current = None;
    open(s, a, false, false, tx);
}

pub(crate) fn close_archive(s: &mut State, tx: &mut Tx) {
    save(s, None);
    s.chat = None;
    tx.focus_when_shown("sidebar-archive-toggle", false);
}

pub(crate) fn route(s: &mut State, tx: &mut Tx) -> bool {
    if s.chat.as_ref().is_some_and(|c| c.archive) {
        if reader(s).is_none() || s.chat.as_ref().unwrap().scope != s.command.chat_scope() {
            close_archive(s, tx);
            return true;
        }
        return false;
    }
    let launch = launch_owner(s);
    let current = agent(s)
        .map(|a| (s.command.chat_scope(), a.target.clone(), a.id.clone()))
        .or_else(|| Some((s.command.chat_scope(), s.snapshot.selected.clone()?, launch.clone()?)));
    // Adopt the registered owner in place. Keep the first send and its
    // receipt until the provider confirms it. Never submit it a second time.
    if let Some(a) = agent(s).filter(|a| a.provider == hq::Provider::Codex)
        && let Some(c) = s.chat.as_ref().filter(|c| c.launching)
        && c.scope == s.command.chat_scope()
        && c.target.as_ref() == Some(&a.target)
    {
        let owner = a.id.clone();
        let revision = a.phase_revision;
        let c = s.chat.as_mut().unwrap();
        c.owner = owner;
        c.revision = revision;
        c.launching = false;
        s.chat_routing.current = current;
        s.chat_routing.pending = false;
        save(s, Some(true));
        read_page(s, ReadPage::Next, tx);
        return true;
    }
    let changed = current != s.chat_routing.current;
    if changed {
        save(s, None);
        retire(s);
        s.chat_routing.current = current.clone();
        s.chat_routing.pending = current.is_some();
    }
    if s.chat_routing
        .completion
        .as_ref()
        .is_some_and(|(_, _, until)| Instant::now() > *until)
    {
        s.chat_routing.completion = None;
    }
    let Some((_, target, id)) = current else {
        return changed;
    };
    let notify = s
        .chat_routing
        .completion
        .as_ref()
        .is_some_and(|(owner, t, _)| *owner == id && *t == target);
    if s.today.open || s.trails.open || s.epic.open || s.review.open || s.show_notifications {
        return changed;
    }
    let restore = std::mem::take(&mut s.chat_routing.pending);
    if let Some(owner) = launch {
        if restore && !s.demo && s.command.chat_default() {
            open_launch(s, owner, tx);
            return true;
        }
        return changed;
    }
    if notify {
        s.chat_routing.completion = None;
    }
    if !s.demo
        && (notify
            || (restore
                && s.command
                    .chat_visit(&id)
                    .chat
                    .unwrap_or(s.command.chat_default())))
    {
        if notify {
            s.hide_report();
        }
        open(s, agent(s).unwrap().clone(), false, notify, tx);
        return true;
    }
    changed
}

#[test]
fn cached_rows_stay_private_until_a_matching_cursor_is_confirmed() {
    let make = || Chat {
        cached: Some(Cached {
            target: Target { session: "s".into(), block: "b".into() },
            owner: "agent".into(),
            scope: "server".into(),
            page: super::tests::page(8, 10),
            thumbnails: Default::default(),
        }),
        ..Default::default()
    };
    let mut chat = make();
    assert!(chat.entries.is_empty() && !chat.validated);
    assert_eq!(ReadPage::Next.cursor(&chat), Some(("original", 10, false)));
    assert!(chat.merge(super::tests::page(10, 11)));
    assert_eq!(chat.entries.len(), 3);
    let mut replaced = make();
    let mut other = super::tests::page(10, 11);
    other.generation = "replacement".into();
    replaced.merge(other);
    assert_eq!(replaced.entries.len(), 1);
    let mut truncated = make();
    truncated.merge(super::tests::page(0, 1));
    assert_eq!(truncated.entries.len(), 1);
}
