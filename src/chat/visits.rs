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
    current: Option<(String, Target, String)>,
    pending: bool,
    completion: Option<(String, Target, Instant)>,
}

pub(crate) fn completed(s: &mut State, id: String, target: Target) {
    s.chat_routing.completion = Some((id, target, Instant::now() + Duration::from_secs(8)));
}

pub(super) fn save(s: &mut State, mode: Option<bool>) {
    let Some(c) = &s.chat else { return };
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
    if jump.is_some() {
        c.generation = c.visit.generation.clone();
    }
    s.chat = Some(c);
    if remember {
        save(s, Some(true));
    }
    tx.focus_when_shown(LOG, false);
    if let Some(offset) = jump {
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
        tx.scroll_to_bottom_instant(LOG);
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
    let current = agent(s).map(|a| (s.command.chat_scope(), a.target.clone(), a.id.clone()));
    let changed = current != s.chat_routing.current;
    if changed {
        save(s, None);
        s.chat = None;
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
    if s.today.open || s.epic.open || s.review.open || s.show_notifications {
        return changed;
    }
    let restore = std::mem::take(&mut s.chat_routing.pending);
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
