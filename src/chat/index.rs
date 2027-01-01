//! Search one bounded window at a time. Replacing the receiver cancels
//! delivery for an obsolete query or visit. Text never goes in a URL.
use super::*;
use crate::ui::LiteralQuery;
use collie_protocol::chat::Kind;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Panel {
    #[default]
    None,
    Menu,
    Changes,
    Activity,
    Saved,
    Report,
    Request,
}
#[derive(Default)]
pub(super) struct Index {
    pub hits: Vec<Entry>,
    pub saved: saved::Saved,
    pub cursor: Option<(u64, u32)>,
    pub before: Option<u64>,
    pub error: Option<String>,
    pub pending: Option<server_api::chat::Pending>,
    pub due: Option<Instant>,
    pub paused: bool,
    pub outputs: std::collections::HashMap<String, Option<Entry>>,
    lookup: Option<(String, u64, server_api::chat::Pending)>,
}

impl Chat {
    pub(super) fn reveal_at(&mut self, offset: u64) {
        self.reveal = Some(offset);
        for e in self.entries.iter().filter(|e| e.offset == offset) {
            self.expanded.insert((e.offset, e.index));
        }
    }
    pub(super) fn mode(&self) -> Option<&'static str> {
        match self.panel {
            Panel::Changes => Some("changes"),
            Panel::Activity => Some("agents"),
            _ if self.search && self.query.text.trim().is_empty() => Some("prompts"),
            _ if self.search => Some("find"),
            _ => None,
        }
    }
    pub(super) fn reset_index(&mut self, tx: &mut Tx) {
        self.index = Index::default();
        let delay = if self.mode() == Some("find") {
            Duration::from_millis(280)
        } else {
            Duration::ZERO
        };
        self.index.due = Some(Instant::now() + delay);
        tx.wake_after(delay);
        tx.scroll_to_y("chat-index", 0.);
    }
}

pub(super) fn hit_key((offset, index): (u64, u32)) -> String {
    format!("chat-hit/{offset}/{index}")
}

// Rendering and keyboard navigation must agree on order, including in the
// offline demo where entries stand in for a server-side scan.
pub(super) fn hits<'a>(
    c: &'a Chat,
    demo: bool,
    mode: &str,
    query: &mut LiteralQuery,
) -> Vec<&'a Entry> {
    if !demo {
        return c.index.hits.iter().collect();
    }
    c.entries
        .iter()
        .rev()
        .filter(|e| match mode {
            "prompts" => e.kind == Kind::User,
            "changes" => e.kind == Kind::Patch,
            "agents" => e.kind == Kind::Agent,
            _ => query.matches(&e.title) || query.matches(&e.text),
        })
        .collect()
}

pub(super) fn input_key(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    use rune::Key;
    if event.mods != Default::default() {
        return false;
    }
    if event.key == Key::Escape {
        return back(s, tx);
    }
    if !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
        return false;
    }
    let Some(c) = s.chat.as_mut().filter(|c| c.search) else {
        return false;
    };
    let mut query = LiteralQuery::new(c.query.text.trim());
    let rows = hits(c, s.demo, c.mode().unwrap(), &mut query);
    if rows.is_empty() {
        // Never let Return during debounce reach the message composer.
        return true;
    }
    let current = rows
        .iter()
        .position(|e| c.index.cursor == Some((e.offset, e.index)));
    let last = rows.len() - 1;
    let next = match event.key {
        Key::Up => current.map_or(last, |i| i.saturating_sub(1)),
        Key::Down => current.map_or(0, |i| (i + 1).min(last)),
        _ => {
            if !tx.key_repeat() {
                let offset = rows[current.unwrap_or(0)].offset;
                jump(s, offset, tx);
            }
            return true;
        }
    };
    let key = (rows[next].offset, rows[next].index);
    c.index.cursor = Some(key);
    tx.scroll_into_view_in("chat-index", hit_key(key));
    true
}

pub(super) fn panel(s: &mut State, panel: Panel, tx: &mut Tx) {
    if let Some(c) = s.chat.as_mut() {
        c.jumps.cancel();
        c.panel = panel;
        if panel != Panel::Request {
            c.reply_to = None;
        }
        c.search = false;
        c.reset_index(tx);
        tx.focus_when_shown(
            if panel == Panel::None {
                LOG
            } else {
                "chat-index"
            },
            false,
        );
        if panel == Panel::None && (c.away || c.history) {
            // Closing a panel is not a jump. Preserve the exact line even
            // when a single answer is several viewports tall.
            tx.scroll_to_instant(LOG, 0., c.viewport.offset());
        }
    }
}

// Resolve a historical call only when expanded. Search backwards in bounded
// windows, keep one lookup in flight and discard it when the panel changes.
fn output(c: &mut Chat, worker: &server_api::Worker, tx: &mut Tx) -> bool {
    let idx = &mut c.index;
    let (call, before) = if let Some((call, before, rx)) = idx.lookup.take() {
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                idx.lookup = Some((call, before, rx));
                tx.wake_after(Duration::from_millis(80));
                return false;
            }
            Ok(Ok(page)) if page.generation == c.generation && page.start < before => {
                if let Some(result) = page
                    .entries
                    .into_iter()
                    .find(|e| e.kind == Kind::Result && e.call == call)
                {
                    idx.outputs.insert(call, Some(result));
                    return true;
                }
                (call, Some(page.start))
            }
            _ => {
                idx.outputs.insert(call, None);
                return true;
            }
        }
    } else {
        let Some(e) = idx.hits.iter().find(|e| {
            !e.call.is_empty()
                && c.expanded.contains(&(e.offset, e.index))
                && !idx.outputs.contains_key(&e.call)
                && !c
                    .entries
                    .iter()
                    .any(|r| r.kind == Kind::Result && r.call == e.call)
        }) else {
            return false;
        };
        (e.call.clone(), None)
    };
    let Some(hit) = idx
        .hits
        .iter()
        .find(|e| e.call == call && c.expanded.contains(&(e.offset, e.index)))
    else {
        return false;
    };
    if before.is_none_or(|p| p > hit.offset)
        && let Ok(rx) = worker.chat_index(&c.owner, &c.generation, before, "output", &call)
    {
        idx.lookup = Some((call, before.unwrap_or(u64::MAX), rx));
        tx.wake_after(Duration::from_millis(80));
        return false;
    }
    idx.outputs.insert(call, None);
    true
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let c = s.chat.as_mut().unwrap();
    if c.panel == Panel::Saved {
        return saved::poll(c, s.server_worker.as_ref(), tx);
    }
    let Some(mode) = c.mode() else { return false };
    if matches!(mode, "agents" | "changes")
        && let Some(worker) = &s.server_worker
        && output(c, worker, tx)
    {
        return true;
    }
    let idx = &mut c.index;
    if let Some(rx) = &idx.pending {
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                tx.wake_after(Duration::from_millis(75));
                return false;
            }
            Err(_) => Err("Search disconnected".into()),
            Ok(r) => r,
        };
        idx.pending = None;
        match result {
            Ok(page)
                if page.generation == c.generation && idx.before.is_none_or(|b| page.start < b) =>
            {
                idx.before = Some(page.start);
                idx.hits.extend(page.entries.into_iter().rev());
                if page.start > 0 {
                    if idx.hits.len() >= 80
                        || idx.hits.iter().map(|e| e.text.len()).sum::<usize>() > 512 * 1024
                    {
                        idx.paused = true;
                    } else {
                        idx.due = Some(Instant::now());
                        tx.wake_after(Duration::ZERO);
                    }
                }
            }
            Ok(_) => idx.error = Some("The conversation changed. Reopen Find.".into()),
            Err(e) => idx.error = Some(e),
        }
        return true;
    }
    if c.generation.is_empty() || idx.due.is_none() {
        return false;
    }
    let delay = idx.due.unwrap().saturating_duration_since(Instant::now());
    if !delay.is_zero() {
        tx.wake_after(delay);
        return false;
    }
    idx.due = None;
    if c.query.text.trim().len() > 1024 && mode == "find" {
        idx.error = Some("Use a shorter search.".into());
    } else {
        idx.pending = s.server_worker.as_ref().and_then(|w| {
            w.chat_index(
                &c.owner,
                &c.generation,
                idx.before,
                mode,
                c.query.text.trim(),
            )
            .ok()
        });
        if idx.pending.is_none() {
            idx.error = Some("Reconnect to search this conversation.".into());
        }
        tx.wake_after(Duration::from_millis(70));
    }
    true
}

pub(super) fn jump(s: &mut State, offset: u64, tx: &mut Tx) {
    let Some(c) = s.chat.as_mut() else { return };
    c.jumps.cancel();
    c.panel = Panel::None;
    c.search = false;
    c.index = Index::default();
    let offset = c
        .entries
        .iter()
        .find(|e| e.offset == offset && e.kind == Kind::Result)
        .and_then(|result| {
            c.entries
                .iter()
                .find(|e| e.kind != Kind::Result && !e.call.is_empty() && e.call == result.call)
        })
        .map_or(offset, |e| e.offset);
    tx.focus_when_shown(LOG, false);
    if c.entries.iter().any(|e| e.offset == offset) {
        c.anchor = Some(offset);
        c.reveal_at(offset);
        if matches!(c.request, ReadPage::Jump(_) | ReadPage::Latest) {
            c.pending = None;
            c.request = ReadPage::Next;
            c.error = None;
        }
        tx.scroll_center_in_instant(LOG, format!("chat-row/{offset}"));
        return;
    }
    if c.generation.is_empty() {
        return;
    }
    read_page(s, ReadPage::Jump(offset), tx);
}

pub(super) fn mark(s: &mut State, key: (u64, u32), tx: &mut Tx) {
    if let Some(c) = &mut s.chat {
        if let Some(i) = c.visit.marks.iter().position(|m| *m == key) {
            c.visit.marks.remove(i);
            tx.announce("Removed from saved messages", rune::LiveRegion::Polite);
        } else {
            c.visit.marks.push(key);
            tx.announce("Message saved", rune::LiveRegion::Polite);
        }
        visits::save(s, None);
    }
}

pub(super) fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::User => "You",
        Kind::Assistant => "Reply",
        Kind::Progress => "Update",
        Kind::Plan => "Plan",
        Kind::Patch => "Edit",
        Kind::Agent => "Agent",
        Kind::Result => "Output",
        Kind::Notice => "Notice",
        Kind::Tool => "Tool",
    }
}
