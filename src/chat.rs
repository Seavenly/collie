//! A Chat visit follows one verified conversation in one Rex block. The
//! terminal keeps ownership of input, draft persistence and send receipts.
mod activity;
mod attachments;
mod changes;
mod delivery;
pub(crate) mod trail_actions;
mod report;
mod saved;
pub(crate) use attachments::{attach, Attachment, draft_images, view as image_strip};
pub(crate) use images::{navigate as image_key, viewer as image_viewer, viewer_open};
mod images;
mod index;
mod jumps;
pub(crate) mod markup;
mod panels;
mod model;
pub(crate) use model::{dialog as model_dialog, open as open_model, picking};
mod permission;
mod status;
pub(crate) use status::{desktop as status, handle as status_handle};
pub(crate) mod transfer;
mod visits;
pub(crate) use delivery::{expire, receipt, sent};
use index::{Panel, jump};
pub(crate) use panels::archive_view;
pub(crate) use visits::{
    Routing, Visit, archived, completed, open_agent, remember_link, return_link,
};
#[cfg(feature = "desktop")]
pub(crate) mod proof;
mod view;
use crate::{State, command_ui, terminal};
use collie::{
    backend::Target,
    server_api::{self, AgentPhase},
};
use collie_protocol::chat::{Entry, PENDING_GENERATION, Page};
use rune::{TextEdit, Tx};
use std::{
    collections::HashSet,
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};
pub(crate) use view::{body, button, context_handle, menu_button, search_button};

pub(crate) const LOG: &str = "chat-history";
/// The transcript's reading width, which the desktop composer shares.
pub(crate) const COLUMN_WIDTH: f32 = 780.;
/// How much transcript stays loaded around the reader. Every row is laid out
/// on each rebuild, so a keystroke costs about 7 ms at 1000 entries on an
/// Apple silicon Mac and 18 ms at 2000. Phones keep the smaller window.
const WINDOW_ENTRIES: usize = if cfg!(feature = "desktop") { 1000 } else { 300 };
const WINDOW_BYTES: usize = if cfg!(feature = "desktop") { 4 } else { 1 } * 1024 * 1024;
const QUERY: &str = "chat-query";
#[derive(Default)]
pub(crate) struct Chat {
    scope: String,
    cached: Option<visits::Cached>,
    archive: bool,
    bridge: permission::Bridge,
    report: report::Preview,
    attached: Vec<((u64, u32), Vec<attachments::Attachment>)>,
    visit: Visit,
    anchor: Option<u64>,
    inset: i32,
    restore: Option<(u64, i32)>,
    first_unread: Option<(u64, u32)>,
    viewport_top: f32,
    viewport_height: f32,
    column_width: f32,
    thumbnails: images::Thumbnails,
    detail: activity::Detail,
    viewport: crate::ui::controls::ListViewport,
    request: ReadPage,
    outbox: Vec<delivery::Outgoing>,
    ack: Option<(u64, u32)>,
    reply_to: Option<String>,
    confirmed_replies: Vec<String>,
    panel: Panel,
    picker: model::Picker,
    reveal: Option<u64>,
    index: index::Index,
    jumps: jumps::Jumps,
    usage: collie_protocol::chat::Usage,
    limit: status::Limit,
    chosen: Option<status::Chosen>,
    unread: usize,
    clock: u64,
    saved_at: Option<Instant>,
    owner: String,
    launching: bool,
    // A fresh Codex session can legitimately wait indefinitely for its first input.
    first_delivery: Option<Instant>,
    startup_delayed: bool,
    target: Option<Target>,
    history: bool,
    queue_older: bool,
    image: Option<images::Image>,
    validated: bool,
    generation: String,
    entries: Vec<Entry>,
    start: u64,
    end: u64,
    source_end: u64,
    pending: Option<server_api::chat::Pending<(Page, bool)>>,
    waiting: bool,
    fallback_until: Option<Instant>,
    due: Option<Instant>,
    revision: u64,
    error: Option<String>,
    expanded: HashSet<(u64, u32)>,
    groups: HashSet<(u64, u32)>,
    search: bool,
    query: TextEdit,
    away: bool,
    quiet: bool,
    stopped: Option<u64>,
    selected: Option<((u64, u32), String)>,
}

// Before Codex creates a conversation, Rex still identifies the live
// Collie launcher. Never infer ownership from a tab label or terminal text.
fn launch_owner(s: &State) -> Option<String> {
    let target = s.snapshot.selected.as_ref()?;
    if s.attention.agents.iter().any(|a| a.target == *target && a.archived_at.is_none())
        || s.attention.questions.iter().any(|q| q.target == *target)
    {
        return None;
    }
    let block = crate::ui::terminal_for(s, target)?;
    let [status] = block.statuses.as_slice() else { return None };
    let owner = status.owner.as_ref()?;
    if !block.warning.is_empty() || status.application() != "codex"
        || owner.name != "collie-server" || owner.pid == 0
    {
        return None;
    }
    let id = format!("launch/{}", owner.pid);
    // A working status can race ahead of registration after the first send.
    let waiting = status.state == "working" && s.chat.as_ref().is_some_and(|c| {
        c.launching && c.owner == id && c.target.as_ref() == Some(target)
            && c.scope == s.command.chat_scope() && !c.outbox.is_empty()
    });
    (status.state == "idle" || waiting).then_some(id)
}

pub(crate) fn available(s: &State) -> bool {
    agent(s).is_some() || launch_owner(s).is_some()
}

pub(crate) fn input_owner<'a>(s: &'a State, target: &Target) -> Option<&'a str> {
    let c = s.chat.as_ref()?;
    (visible(s) && c.target.as_ref() == Some(target)).then_some(c.owner.as_str())
}

pub(crate) fn launching(s: &State) -> bool {
    s.chat.as_ref().is_some_and(|c| c.launching) && visible(s)
}

pub(crate) fn agent(s: &State) -> Option<&server_api::Agent> {
    let target = s.snapshot.selected.as_ref()?;
    let mut candidates = s
        .attention
        .agents
        .iter()
        .filter(|a| &a.target == target && !a.background_viewer && a.archived_at.is_none());
    let a = candidates.next()?;
    (!a.starting && candidates.next().is_none()).then_some(a)
}

fn reader(s: &State) -> Option<&server_api::Agent> {
    if let Some(c) = s.chat.as_ref().filter(|c| c.archive) {
        return s
            .archive
            .agents
            .iter()
            .find(|a| a.id == c.owner && a.archived_at.is_some() && !a.starting);
    }
    agent(s)
}

pub(crate) fn active(s: &State) -> bool {
    !s.today.open
        && !s.trails.open && !s.epic.open
        && !s.review.open
        && s.chat.as_ref().is_some_and(|c| {
            !c.archive
                && c.target == s.snapshot.selected
                && if c.launching {
                    launch_owner(s).as_ref() == Some(&c.owner)
                } else {
                    agent(s).is_some_and(|a| a.id == c.owner)
                }
        })
}

fn can_offer_stop(s: &State) -> bool {
    visible(s)
        && s.chat
            .as_ref()
            .is_some_and(|c| !c.search && c.panel == Panel::None)
        && agent(s).is_some_and(|a| a.phase == AgentPhase::Working)
        && blocking(s).is_none()
}

pub(crate) fn visible(s: &State) -> bool {
    #[cfg(collie_webview)]
    if s.html.open() {
        return false;
    }
    active(s)
}

pub(crate) fn toggle(s: &mut State, tx: &mut Tx) {
    command_ui::terminal_tools::reset(s);
    if active(s) {
        crate::ui::close_expanded_terminal_draft(s, tx);
        if let Some(c) = &s.chat
            && c.visit.permissions
            && !c.bridge.posting
            && let Some(q) = blocking(s).filter(|q| q.kind == "approval")
            && let Some(w) = &s.server_worker
        {
            let _ = w.chat_permission(&c.owner, Some(&q.id), "terminal");
        }
        visits::save(s, Some(false));
        visits::retire(s);
        tx.focus_when_shown("terminal", false);
    } else if let Some(a) = agent(s).cloned() {
        visits::open(s, a, true, false, tx);
    } else if let Some(owner) = launch_owner(s) {
        visits::open_launch(s, owner, tx);
    }
}

pub(crate) fn archive_visible(s: &State) -> bool {
    s.chat.as_ref().is_some_and(|c| c.archive && reader(s).is_some())
}

pub(crate) fn can_find(s: &State) -> bool {
    ((visible(s) && !launching(s) && !picking(s)) || archive_visible(s))
        && !viewer_open(s)
}

pub(crate) fn finding(s: &State) -> bool {
    visible(s) && s.chat.as_ref().is_some_and(|c| c.search)
}

pub(crate) fn find(s: &mut State, tx: &mut Tx) {
    if !can_find(s) {
        return;
    }
    if visible(s) {
        crate::ui::close_expanded_terminal_draft(s, tx);
    }
    if let Some(c) = &mut s.chat {
        if !c.search {
            c.panel = Panel::None;
            c.jumps.cancel();
            c.search = true;
            c.reset_index(tx);
        }
        c.query.set_selection(0, c.query.text.len());
        tx.focus_when_shown(QUERY, false);
    }
}

pub(crate) fn back(s: &mut State, tx: &mut Tx) -> bool {
    let archive = s.chat.as_ref().is_some_and(|c| c.archive);
    if !visible(s) && !archive {
        return false;
    }
    if s.chat.as_ref().is_some_and(|c| c.image.is_some()) {
        images::close(s, tx);
    } else if s.chat.as_ref().is_some_and(|c| c.selected.is_some()) {
        tx.clear_text_selection();
    } else if picking(s) {
        model::close(s, tx);
    } else if s.chat
        .as_ref()
        .is_some_and(|c| c.search || c.panel != Panel::None)
    {
        index::panel(s, Panel::None, tx);
    } else if let Some(id) = s.chat.as_ref().map(|c| c.owner.clone())
        && visits::return_link(s, &id, tx)
    {
        return true;
    } else if archive {
        visits::close_archive(s, tx);
    } else {
        toggle(s, tx)
    }
    true
}

// Keep the request until its page actually arrives. A retry after losing
// the connection must use the same direction and destination.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ReadPage {
    #[default]
    Next,
    Earlier,
    Latest,
    Jump(u64),
}

impl ReadPage {
    fn cursor(self, chat: &Chat) -> Option<(&str, u64, bool)> {
        if self == Self::Next && let Some(cached) = &chat.cached {
            return Some((&cached.page.generation, cached.page.end, false));
        }
        if chat.generation.is_empty() {
            return None;
        }
        let offset = match self {
            Self::Latest => return None,
            Self::Earlier => chat.start,
            Self::Next => chat.end,
            Self::Jump(at) => at,
        };
        Some((&chat.generation, offset, self == Self::Earlier))
    }
}

/// Whether the Load earlier row at `rect` lies within a screen above the
/// visible transcript, so the previous page arrives before the reader does.
/// A failed read waits for the button rather than retrying as it scrolls.
/// Only an idle tail poll gives way, and a tail page queues the load: a
/// jump or another deliberate read in flight must never be replaced. A
/// reading position being restored lands first, so the prepended page is
/// anchored to it instead of shifting it.
fn near_top(c: &Chat, [_, y, _, h]: [f32; 4]) -> bool {
    c.start > 0
        && c.validated
        && c.restore.is_none()
        && c.error.is_none()
        && c.viewport_height > 0.
        && (c.pending.is_none() || c.waiting || c.request == ReadPage::Next)
        && y + h >= c.viewport_top - c.viewport_height
}

fn read_page(s: &mut State, request: ReadPage, tx: &mut Tx) {
    let Some(c) = s.chat.as_mut() else { return };
    if s.demo || c.launching {
        return;
    }
    if c.pending.is_some() && !c.waiting {
        if c.request == request {
            return;
        }
        if request == ReadPage::Earlier && c.request == ReadPage::Next {
            c.queue_older = true;
            return;
        }
    }
    // A deliberate navigation replaces the previous receiver. Its late
    // response must never move the reader away from the new destination.
    c.request = request;
    c.queue_older = false;
    c.waiting = request == ReadPage::Next && c.validated && !c.history && !c.archive
        && c.end == c.source_end && c.error.is_none()
        && c.fallback_until.is_none_or(|t| Instant::now() >= t)
        && s.chat_routing.wake.is_some();
    c.pending = s.server_worker.as_ref().and_then(|w| {
        w.transcript(&c.owner, request.cursor(c), c.waiting, s.chat_routing.wake.clone()).ok()
    });
    if c.pending.is_none() {
        c.error = Some(match request {
            ReadPage::Jump(_) => "Reconnect to open this message.",
            ReadPage::Latest => "Reconnect to load the latest messages.",
            ReadPage::Earlier => "Reconnect to load earlier messages.",
            ReadPage::Next => "Connect Collie Server to read this conversation.",
        }.into());
        let delay = Duration::from_secs(8);
        c.due = Some(Instant::now() + delay);
        tx.wake_after(delay);
    } else {
        tx.wake_after(Duration::from_millis(60));
    }
}

fn retry_page(s: &mut State, tx: &mut Tx) {
    if let Some(c) = &s.chat {
        read_page(s, c.request, tx);
    }
}

impl Chat {
    fn context(&self) -> Option<(u64, u64)> {
        let used = self.usage.tokens?;
        let limit = self.usage.window.or_else(|| self.limit.of(self.usage.model.as_deref()))?;
        (limit > 0 && used <= limit).then_some((used, limit))
    }

    fn apply_page(&mut self, page: Page, tx: &mut Tx) -> bool {
        // Automatic scroll anchoring pauses during a drag or fling. Keep the
        // current row in place when older messages arrive mid-gesture.
        if self.request == ReadPage::Earlier
            && page.generation == self.generation
            && page.end == self.start
            && self.away
            && let Some(at) = self.anchor
        {
            tx.keep_on_screen(format!("chat-row/{at}"));
        }
        self.merge(page)
    }

    fn merge(&mut self, mut page: Page) -> bool {
        let mut restored = false;
        if let Some(cached) = self.cached.take()
            && self.request == ReadPage::Next
            && cached.page.generation == page.generation
            && cached.page.end == page.start && page.source_end >= cached.page.end
        {
            self.merge(cached.page);
            self.thumbnails = cached.thumbnails;
            self.away = self.restore.is_some();
            restored = true;
        }
        let previous = self.usage.clone();
        self.validated = true;
        self.source_end = page.source_end.max(page.end);
        let replaced = self.generation != page.generation;
        if replaced {
            self.jumps = Default::default();
            self.usage = Default::default();
            self.thumbnails = Default::default();
            self.detail = Default::default();
            self.ack = None;
            self.reply_to = None;
            self.confirmed_replies.clear();
            // The first real transcript can acknowledge a send made on the empty page.
            if !self.generation.is_empty() && self.generation != PENDING_GENERATION {
                self.outbox.clear();
            }
            self.attached.clear();
            self.index = Default::default();
            if self.mode().is_some() {
                self.index.due = Some(Instant::now());
            }
        }
        if !page.newer && self.request != ReadPage::Earlier {
            self.jumps.observe(&page);
        }
        if self.visit.generation != page.generation {
            self.visit.generation = page.generation.clone();
            self.visit.marks.clear();
            self.visit.reading = None;
            self.visit.read_through = None;
            self.restore = None;
            self.first_unread = None;
            self.unread = 0;
        }
        if matches!(self.request, ReadPage::Next | ReadPage::Latest) {
            if page.usage.model.is_some() && self.usage.model != page.usage.model {
                self.usage = Default::default();
            }
            if page.usage.model.is_some() {
                self.usage.model = page.usage.model.take();
                self.usage.effort = page.usage.effort.take();
            }
            if page.usage.tokens.is_some() {
                self.usage.tokens = page.usage.tokens;
                self.usage.window = page.usage.window;
            }
            if self.request == ReadPage::Next
                && (restored || self.away || self.entries.is_empty() || self.history)
            {
                let boundary = self.visit.read_through.unwrap_or(self.end);
                if self.visit.read_through.is_some() || (!replaced && self.away) {
                    for entry in &page.entries {
                        if entry.offset >= boundary
                            && matches!(
                                entry.kind,
                                collie_protocol::chat::Kind::Assistant
                                    | collie_protocol::chat::Kind::User
                            )
                        {
                            self.first_unread.get_or_insert((entry.offset, entry.index));
                            self.unread += 1;
                        }
                    }
                }
            }
            self.acknowledge(&page);
        }
        let reset = replaced
            || matches!(self.request, ReadPage::Jump(_) | ReadPage::Latest)
            || (if self.request == ReadPage::Earlier {
                page.end != self.start
            } else {
                page.start != self.end
            });
        if reset {
            self.entries.clear();
            self.image = None;
            self.expanded.clear();
            self.groups.clear();
            self.selected = None;
            self.generation = page.generation;
            self.start = page.start;
            self.end = page.end;
            self.away = false;
            self.history = false;
        }
        let changed = restored || reset || !page.entries.is_empty() || self.start > page.start;
        if self.request == ReadPage::Earlier && !reset {
            self.start = page.start;
            page.entries.append(&mut self.entries);
            self.entries = page.entries;
        } else {
            self.end = page.end;
            self.entries.extend(page.entries);
        }
        if changed {
            let reading = (self.away || self.image.is_some()) && !self.history;
            self.trim_window(!reset && (self.request == ReadPage::Earlier || reading));
        }
        changed
            || previous != self.usage
    }

    // Keep whole JSONL records together. When reading far back, page forward
    // explicitly so a busy agent cannot evict the passage under the reader.
    fn trim_window(&mut self, older: bool) {
        let mut bytes = 0;
        let len = self.entries.len();
        for n in 0..len {
            let i = if older { n } else { len - 1 - n };
            let e = &self.entries[i];
            bytes += e.text.len() + e.call.len() + e.title.len();
            if n == 0 || (bytes <= WINDOW_BYTES && n < WINDOW_ENTRIES) {
                continue;
            }
            // Exclude the entire record that crossed the budget, including
            // blocks already counted on the retained side of the boundary.
            let cut = if older {
                self.entries
                    .partition_point(|entry| entry.offset < e.offset)
            } else {
                self.entries
                    .partition_point(|entry| entry.offset <= e.offset)
            };
            if cut == 0 || cut == len {
                break;
            }
            let boundary = self.entries[cut].offset;
            if older {
                self.end = boundary;
                self.history = true;
                self.entries.truncate(cut);
            } else {
                self.start = boundary;
                self.entries.drain(..cut);
            }
            self.groups
                .retain(|(pos, _)| (self.start..self.end).contains(pos));
            self.expanded
                .retain(|(pos, _)| (self.start..self.end).contains(pos));
            self.selected = None;
            // The viewer owns its image independently of the paged rows.
            // Only a transcript reset or explicit dismissal should close it.
            break;
        }
    }
}

fn latest(s: &mut State, tx: &mut Tx) {
    if let Some(c) = &mut s.chat {
        c.jumps.cancel();
        c.queue_older = false;
        if c.history || matches!(c.request, ReadPage::Jump(_) | ReadPage::Earlier | ReadPage::Latest) {
            // Keep the current passage visible until the tail actually arrives.
            read_page(s, ReadPage::Latest, tx);
            return;
        }
        c.unread = 0;
        c.first_unread = None;
        c.away = false;
        c.anchor = None;
    }
    tx.scroll_to_bottom(LOG);
}

pub(crate) fn remember(s: &mut State) {
    visits::save(s, None);
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let routed = visits::route(s, tx);
    let Some(chat) = s.chat.as_ref() else {
        return routed;
    };
    if (!visible(s) && !chat.archive) || s.demo || s.window_focused == Some(false) {
        return routed;
    }
    if routed {
        tx.wake_after(Duration::ZERO);
        return true;
    }
    if chat.launching {
        if let Some(sent) = chat.first_delivery.filter(|_| !chat.startup_delayed) {
            let grace = Duration::from_secs(15);
            if sent.elapsed() >= grace {
                s.chat.as_mut().unwrap().startup_delayed = true;
                return true;
            }
            tx.wake_after(grace.saturating_sub(sent.elapsed()));
        }
        return false;
    }
    let Some(a) = reader(s) else { return false };
    #[cfg(all(target_os = "android", collie_webview))]
    if !crate::android_host::interest().visible {
        return false;
    }
    let working = !chat.archive && a.phase == AgentPhase::Working;
    let revision = a.phase_revision;
    if model::poll(s, tx) || status::poll(s, tx) || jumps::poll(s, tx) || permission::poll(s, tx) || index::poll(s, tx) || report::poll(s, tx) {
        tx.wake_after(Duration::ZERO);
        return true;
    }
    if s.chat
        .as_ref()
        .unwrap()
        .saved_at
        .is_none_or(|t| t.elapsed() > Duration::from_secs(4))
    {
        visits::save(s, None);
        s.chat.as_mut().unwrap().saved_at = Some(Instant::now());
    }
    let c = s.chat.as_mut().unwrap();
    if working {
        let now = crate::ui::unix_time();
        tx.wake_after(Duration::from_secs(1));
        if c.clock != now {
            c.clock = now;
            tx.wake_after(Duration::ZERO);
            return true;
        }
    }
    if c.image.is_none() && !c.search && c.panel == Panel::None {
        c.thumbnails
            .start(s.server_worker.as_ref(), &c.owner, &c.generation, tx);
    }
    if images::poll(c, tx) || c.thumbnails.poll(tx) || c.detail.poll(tx) {
        return true;
    }
    let now = Instant::now();
    if let Some(pending) = &c.pending {
        let result = match pending.try_recv() {
            Err(TryRecvError::Empty) => {
                if !c.waiting { tx.wake_after(Duration::from_millis(80)); }
                return false;
            }
            Err(TryRecvError::Disconnected) => Err("The chat connection closed.".into()),
            Ok(result) => result,
        };
        c.pending = None;
        let mut changed = c.request != ReadPage::Next || c.error.is_some();
        let mut resolution_error = None;
        let delay = match result {
            Ok((page, watch_available)) => {
                let newer = page.newer;
                c.error = None;
                if c.request == ReadPage::Latest {
                    c.unread = 0;
                    c.first_unread = None;
                    c.away = false;
                    c.anchor = None;
                    tx.scroll_to_bottom_instant(LOG);
                }
                let advancing = c.history && c.request == ReadPage::Next;
                let jump = match c.request {
                    ReadPage::Jump(at) if c.generation == page.generation => Some(at),
                    _ => None,
                };
                let reopening = !c.validated && c.request == ReadPage::Next;
                changed |= c.apply_page(page, tx);
                for id in c.confirmed_replies.drain(..) {
                    if let Some(worker) = &s.server_worker
                        && s.attention.questions.iter().any(|q| {
                            q.id == id && q.asynchronous && q.kind == "question"
                                && q.decision().is_none()
                                && q.agent.as_deref() == Some(&c.owner)
                                && Some(&q.target) == c.target.as_ref()
                        })
                        && let Err(error) = worker.resolve(&id)
                    {
                        resolution_error = Some(error.to_string());
                    }
                }
                if reopening && c.restore.is_none() && c.first_unread.is_some() {
                    tx.scroll_center_in_instant(LOG, "chat-unread");
                }
                if c.index.due.is_some() {
                    tx.wake_after(Duration::ZERO);
                }
                c.request = ReadPage::Next;
                let cached_anchor = c.restore.filter(|_| reopening).map(|(at, _)| at);
                if let Some(at) = jump.or(cached_anchor) {
                    if jump.is_some() {
                        c.history = newer;
                    }
                    if !c.entries.iter().any(|e| e.offset == at) {
                        c.restore = None;
                    }
                    c.anchor = Some(at);
                    if let Some((_, inset)) = c.restore.filter(|(pos, _)| *pos == at) {
                        c.reveal = Some(at);
                        if inset <= 0 {
                            c.restore = None;
                            tx.scroll_key_to(format!("chat-row/{at}"), -(inset as f32));
                        } else {
                            tx.scroll_to_instant(LOG, 0., 0.);
                        }
                    } else {
                        c.reveal_at(at);
                        tx.scroll_center_in_instant(LOG, format!("chat-row/{at}"));
                    }
                }
                if advancing && !newer && jump.is_none() {
                    c.history = false;
                    changed = true;
                }
                if !c.history && (newer || (watch_available && !c.archive && c.end == c.source_end
                    && s.chat_routing.wake.is_some() && c.fallback_until.is_none_or(|t| now >= t))) {
                    Duration::ZERO
                } else if working
                    || c.outbox
                        .iter()
                        .any(|m| m.sent_at.elapsed() < Duration::from_secs(30))
                {
                    Duration::from_millis(1250)
                } else {
                    Duration::from_secs(12)
                }
            }
            Err(_) if c.waiting => {
                // A proxy may time out long requests. Retry a normal page
                // immediately without disabling the validated composer.
                c.fallback_until = Some(now + Duration::from_secs(120));
                Duration::ZERO
            }
            Err(error) => {
                changed = true;
                c.error = Some(error);
                Duration::from_secs(10)
            }
        };
        c.waiting = false;
        if std::mem::take(&mut c.queue_older) && c.start > 0 {
            read_page(s, ReadPage::Earlier, tx);
            return true;
        }
        c.due = Some(now + delay);
        tx.wake_after(delay);
        if c.revision != revision {
            tx.wake_after(Duration::ZERO)
        }
        if let Some(error) = resolution_error {
            command_ui::navigation::set_feedback(s, error, tx);
        }
        return changed;
    }
    if c.error.is_none() && (c.history || (c.archive && !c.generation.is_empty())) {
        return false;
    }
    if c.revision != revision || c.due.is_none_or(|t| now >= t) {
        c.revision = revision;
        let retrying = c.error.is_some();
        retry_page(s, tx);
        return retrying || s.chat.as_ref().is_some_and(|c| c.pending.is_none());
    }
    false
}

fn quote(s: &mut State, key: (u64, u32), selection: Option<&str>, tx: &mut Tx) {
    if !visible(s) {
        return;
    }
    let c = s.chat.as_mut().unwrap();
    let Some(entry) = c.entries.iter().find(|e| (e.offset, e.index) == key) else {
        return;
    };
    let body = attachments::copy_text(entry);
    let source = selection.unwrap_or(&body);
    let quote = source
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    c.selected = None;
    tx.clear_text_selection();
    let target: Target = s.snapshot.selected.clone().unwrap();
    let draft = s.compact_drafts.entry(target.clone()).or_default();
    let prefix = if draft.text.is_empty() { "" } else { "\n\n" };
    *draft = TextEdit::new(format!("{}{prefix}{quote}\n", draft.text));
    if s.compact_layout && quote.len() > 70 {
        s.expanded_terminal_draft = Some((false, target.clone()));
    }
    terminal::composer::draft_changed(s, false, &target);
    tx.focus("compact-terminal-input", false);
}

pub(crate) fn blocking(s: &State) -> Option<&server_api::Question> {
    let a = agent(s)?;
    s.attention
        .questions
        .iter()
        .filter(|q| {
            q.target == a.target
                && q.agent.as_deref().is_none_or(|id| id == a.id)
                && q.kind != "reply"
                && !q.decision().is_some_and(|d| d.state == "answered")
        })
        // A background question must never mask a real terminal prompt.
        .min_by_key(|q| (q.kind != "approval", q.asynchronous, q.decision().is_some(), q.created))
}

/// A structured provider prompt may interpret Return as permission. Never
/// submit the draft or an empty Return behind that prompt.
pub(crate) fn guarded(s: &State) -> bool {
    blocking(s).is_some_and(|q| {
        q.decision().is_none()
            && (q.kind == "approval" || (q.kind == "question" && !q.asynchronous))
    })
}

pub(crate) fn ready(s: &State) -> bool {
    visible(s)
        && s.server_error.is_none()
        && s.snapshot.selected.as_ref().is_some_and(|t| {
            s.server_worker
                .as_ref()
                .is_some_and(|w| w.attention_ready_for(collie::server_id::server_of(&t.session)))
        })
        && s.chat
            .as_ref()
            .is_some_and(|c| if c.launching {
                c.outbox.is_empty()
            } else {
                c.validated && !c.generation.is_empty() && c.error.is_none()
            })
        && terminal::input_allowed(s)
        && s.selecting.is_none()
        && s.snapshot.selected.as_ref().is_some_and(|t|
            s.snapshot.chat_control(t, s.snapshot.connection_epoch, s.selection_request))
}

pub(crate) fn intercept(s: &mut State, tx: &mut Tx) -> bool {
    if !guarded(s) {
        return false;
    }
    if let Some(q) = blocking(s) {
        let id = q.id.clone();
        open_request(s, &id, tx);
    }
    true
}

fn open_request(s: &mut State, id: &str, tx: &mut Tx) {
    if !visible(s) {
        return;
    }
    let Some(q) = blocking(s).filter(|q| q.id == id) else {
        return;
    };
    if q.decision().is_some() {
        crate::decisions::select(s, tx, id);
        return;
    }
    if q.kind == "approval"
        && s.chat
            .as_ref()
            .and_then(|c| c.bridge.prompt.as_ref())
            .is_none_or(|p| p.question != id)
    {
        toggle(s, tx);
    } else {
        let reply = q.asynchronous && q.kind == "question";
        s.chat.as_mut().unwrap().reply_to = reply.then(|| id.to_owned());
        index::panel(s, Panel::Request, tx);
        if reply {
            tx.focus_when_shown("compact-terminal-input", false);
        }
    }
}

pub(crate) fn stop_action(s: &State) -> Option<(&str, u64, bool)> {
    if !can_offer_stop(s) {
        return None;
    }
    let a = agent(s)?;
    Some((
        &a.id,
        a.phase_revision,
        s.chat.as_ref()?.stopped == Some(a.phase_revision),
    ))
}

pub(crate) fn stop(s: &mut State, owner: &str, revision: u64, tx: &mut Tx) {
    if stop_action(s) == Some((owner, revision, false))
        && ready(s)
        && terminal::interrupt_agent(s, tx)
    {
        s.chat.as_mut().unwrap().stopped = Some(revision);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collie_protocol::chat::Kind;

    #[test]
    fn earlier_pages_load_within_a_screen_of_the_top() {
        let make = |start, error: Option<&str>, viewport_height| Chat {
            start, error: error.map(Into::into), viewport_top: 100., viewport_height,
            validated: true, ..Default::default()
        };
        let c = make(5, None, 600.);
        // The Load earlier row's rect, in window points.
        assert!(!near_top(&c, [0., -1000., 300., 30.]), "Two screens above stays idle");
        assert!(near_top(&c, [0., -480., 300., 30.]), "Within a screen of the top loads");
        assert!(near_top(&c, [0., 120., 300., 30.]), "A visible row loads");
        let visible = [0., 120., 300., 30.];
        assert!(!near_top(&make(0, None, 600.), visible), "Nothing earlier");
        assert!(!near_top(&make(5, Some("offline"), 600.), visible),
            "A failed read waits for the button instead of retrying on every frame");
        assert!(!near_top(&make(5, None, 0.), visible), "Before layout");
        let restoring = Chat { restore: Some((7, 0)), ..make(5, None, 600.) };
        assert!(!near_top(&restoring, visible), "A restored position lands before the page above it");
        let cached = Chat { validated: false, ..make(5, None, 600.) };
        assert!(!near_top(&cached, visible), "An unvalidated cached passage waits");
    }

    #[test]
    fn desktop_keeps_a_longer_window_than_phones() {
        let mut c = Chat::default();
        c.merge(page(0, 1500));
        assert_eq!(c.entries.len(), if cfg!(feature = "desktop") { 1000 } else { 300 });
        assert_eq!(c.entries.last().unwrap().offset, 1499, "The newest entries stay");
    }

    pub(super) fn page(start: u64, end: u64) -> Page {
        Page {
            generation: "original".into(),
            usage: Default::default(),
            start,
            end,
            newer: false,
            source_end: end,
            entries: (start..end)
                .map(|offset| Entry {
                    offset,
                    index: 0,
                    kind: Kind::User,
                    title: String::new(),
                    text: offset.to_string(),
                    call: String::new(),
                    time: String::new(),
                    failed: false,
                    images: 0,
                    recorded: false,
                    preview: false,
                })
                .collect(),
        }
    }

    #[test]
    fn unread_boundaries_survive_restoration_and_ignore_tool_activity() {
        let mut c = Chat::default();
        c.visit = serde_json::from_str(r#"{"generation":"original","read_through":9}"#).unwrap();
        let mut p = page(7, 12);
        p.entries[2].kind = Kind::Tool;
        c.merge(p);
        assert_eq!(c.first_unread, Some((10, 0)));
        assert_eq!(c.unread, 2);
        c.away = true;
        c.merge(page(12, 13));
        assert_eq!(c.unread, 3);
        let mut p = page(0, 2);
        p.generation = "replaced".into();
        c.merge(p);
        assert_eq!(c.first_unread, None);
        assert_eq!(c.unread, 0);
    }

    #[test]
    fn context_requires_a_valid_paired_measurement() {
        let mut c = Chat::default();
        c.merge(page(0, 1));
        let mut p = page(1, 1);
        p.usage.tokens = Some(25);
        p.usage.window = Some(100);
        assert!(c.merge(p));
        assert_eq!(c.context(), Some((25, 100)));
        let mut p = page(1, 1);
        p.usage.tokens = Some(30);
        assert!(c.merge(p));
        assert_eq!(c.context(), None);
        c.usage.window = Some(20);
        assert_eq!(c.context(), None);
    }

    #[test]
    fn history_window_can_be_read_both_ways_without_splitting_records() {
        let n = WINDOW_ENTRIES as u64;
        let mut c = Chat::default();
        c.merge(page(100, 100 + n));
        c.request = ReadPage::Earlier;
        let mut earlier = page(0, 100);
        let mut second = earlier.entries[99].clone();
        second.index = 1;
        earlier.entries.push(second);
        c.merge(earlier);
        assert!(c.history);
        assert_eq!((c.start, c.end, c.entries.len()), (0, n - 1, WINDOW_ENTRIES));
        c.request = ReadPage::Next;
        c.merge(page(n - 1, n + 99));
        assert_eq!((c.start, c.end), (100, n + 99));
        assert!(c.entries.iter().map(|e| e.offset).eq(100..n + 99));
    }

    #[test]
    fn replacing_a_transcript_clears_the_previous_selection_and_expansions() {
        let mut c = Chat::default();
        c.merge(page(0, 40));
        c.selected = Some(((0, 0), "old".into()));
        c.expanded.insert((2, 0));
        let mut replacement = page(0, 1);
        replacement.generation = "replacement".into();
        c.merge(replacement);
        assert!(c.selected.is_none() && c.expanded.is_empty());
        assert_eq!(c.entries.len(), 1);
        assert_eq!(c.end, 1);
    }
}
