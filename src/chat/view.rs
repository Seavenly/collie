use super::*;
use crate::ui::controls::{ActionIcon, icon_button};
use crate::ui::conversation::{self, ConversationView, Message, ROW_GAP};
use crate::{
    theme,
    ui::{self, chrome_button, color, controls, type_scale},
};
use collie_protocol::chat::Kind;
use rune::{El, col, row, text};
use std::collections::HashMap;

fn terminal_hint(s: &State) -> Option<&'static str> {
    let c = s.chat.as_ref()?;
    if !active(s) || s.server_error.is_some() {
        return None;
    }
    if c.launching {
        return c.startup_delayed.then_some("Codex hasn’t confirmed startup. Check Terminal for a prompt.");
    }
    let a = agent(s)?;
    if guarded(s) && let Some(q) = blocking(s) {
        if q.kind == "approval" {
            if c.bridge.prompt.as_ref().is_none_or(|p| p.question != q.id) {
                return Some("Open Terminal to review the pending approval.");
            }
        } else {
            return Some("Open Terminal to answer the agent’s question.");
        }
    }
    match a.terminal_attention.as_deref() {
        Some("startup") => Some("Startup is taking longer than usual. Check Terminal for a prompt."),
        Some("inbox") => Some("An inbox message is still queued. Check Terminal for a prompt or draft."),
        _ => None,
    }
}

pub(super) fn mark_terminal(s: &State, button: El, inset: f32, key: &str) -> El {
    let Some(hint) = terminal_hint(s) else { return button };
    button.help(hint).label(format!("Terminal. {hint}")).child(
        rune::el()
            .key(key)
            .pin(None, Some(3. + inset), Some(inset), None)
            .size(7., 7.)
            .radius(3.5)
            .fill(color(theme::WORKING))
            .a11y_hidden()
    )
}

pub(crate) fn button(s: &State, folded: bool) -> El {
    let open = active(s);
    let label = if open { "Terminal" } else { "Chat" };
    let mut b = controls::toolbar_button(
        "chat-toggle",
        if folded { "" } else { label },
        false,
        toggle,
    )
    .help(if open {
        "Return to terminal"
    } else {
        "Read the agent conversation"
    })
    .label(label);
    if folded {
        let glyph = if open {
            ui::command_header::terminal_glyph()
        } else {
            chat_glyph()
        };
        b = b.child(glyph);
    }
    if open {
        mark_terminal(s, b, if folded { 5. } else { 0. }, "terminal-attention")
    } else {
        b
    }
}

fn chat_glyph() -> El {
    let ink = color(theme::MUTED);
    let points = [
        [1., 2.],
        [15., 2.],
        [15., 12.],
        [7., 12.],
        [3., 15.],
        [3., 12.],
        [1., 12.],
        [1., 2.],
    ];
    let shape = points.windows(2).fold(rune::Shape::new(), |shape, p| {
        shape.line(p[0], p[1], 1.4, rune::LineCap::Round, ink)
    });
    rune::canvas(shape.line([5., 7.], [11., 7.], 1.4, rune::LineCap::Round, ink))
        .size(16., 16.)
        .a11y_hidden()
}

pub(super) fn tools(c: &Chat) -> HashMap<&str, &Entry> {
    c.entries
        .iter()
        .filter(|e| e.kind == Kind::Result && !e.call.is_empty())
        .map(|e| (e.call.as_str(), e))
        .collect()
}

// Resolve both ends through the laid-out text. Markdown byte offsets differ
// from source offsets, especially for links, tables and styled runs.
fn select_line(key: (u64, u32), press: rune::PointerPress, tx: &mut Tx) {
    let card = format!("chat-message/{}/{}", key.0, key.1);
    tx.element_at_in(
        card.clone(),
        press.x,
        press.y,
        move |_: &mut State, hit, tx| {
            let Some(hit) = hit else {
                tx.select_all_text(card);
                return;
            };
            let [x, _, width, _] = hit.rect();
            let path = hit.path().to_owned();
            tx.text_offset_at(path.clone(), x, press.y, move |_: &mut State, left, tx| {
                tx.text_offset_at(
                    path.clone(),
                    x + width,
                    press.y,
                    move |_: &mut State, right, tx| {
                        if let (Some(a), Some(b)) = (left, right)
                            && a != b
                        {
                            tx.select_text(path, a.min(b)..a.max(b));
                        } else {
                            tx.select_all_text(card);
                        }
                    },
                );
            });
        },
    );
}

fn selection_actions(c: &Chat) -> Option<El> {
    let (key, _) = c.selected.as_ref()?;
    let key = *key;
    let mut bar = row()
        .key("chat-selection")
        .w_full()
        .h(44.)
        .shrink_by(0.)
        .items_center()
        .justify_end()
        .gap(4.)
        .px(6.)
        .fill(color(theme::CHROME))
        .keeps_text_selection();
    if !c.archive {
        bar = bar.child(icon_button(
            "chat-selection-quote",
            "Quote selection",
            ActionIcon::Quote,
            true,
            move |s, tx| {
                if let Some(text) = selected_text(s, key, tx) {
                    quote(s, key, Some(&text), tx);
                }
            },
        ));
    }
    Some(
        bar.child(icon_button(
            "chat-selection-copy",
            "Copy selection",
            ActionIcon::Copy,
            true,
            move |s, tx| {
                if let Some(text) = selected_text(s, key, tx) {
                    command_ui::navigation::copy_and_announce(tx, text, "Copied");
                    tx.clear_text_selection();
                }
            },
        ))
        .child(icon_button(
            "chat-selection-close",
            "Clear selection",
            ActionIcon::Close,
            true,
            |_, tx| tx.clear_text_selection(),
        )),
    )
}

fn selected_text(s: &State, key: (u64, u32), tx: &Tx) -> Option<String> {
    let (current, text) = s.chat.as_ref()?.selected.as_ref()?;
    (*current == key && tx.text_selection()?.text() == text).then(|| text.clone())
}

fn message_menu(s: &mut State, key: (u64, u32), event: rune::PointerEvent, tx: &mut Tx) {
    use rune::{PopupItem, PopupMenu};
    let Some(c) = s.chat.as_ref() else { return };
    let identity = (
        c.scope.clone(),
        c.owner.clone(),
        c.generation.clone(),
        c.archive,
    );
    let selected = c
        .selected
        .as_ref()
        .filter(|(k, _)| *k == key)
        .map(|(_, t)| t.clone());
    let press = event.window();
    let mut menu = PopupMenu::new();
    if event.touch()
        && selected.is_none()
        && c.entries
            .iter()
            .find(|e| (e.offset, e.index) == key)
            .is_some_and(|e| !attachments::display(c, e).0.trim().is_empty())
    {
        menu = menu.item(PopupItem::new("chat-select", "Select text"));
    }
    if !c.archive {
        menu = menu.item(PopupItem::new(
            "chat-quote",
            if selected.is_some() {
                "Quote selection"
            } else {
                "Quote"
            },
        ));
    }
    menu = menu
        .item(PopupItem::new("chat-opinion", "Ask another agent"))
        .item(PopupItem::new(
            "chat-copy",
            if selected.is_some() {
                "Copy selection"
            } else {
                "Copy"
            },
        ))
        .item(PopupItem::new(
            "chat-save",
            if c.visit.marks.contains(&key) {
                "Unsave"
            } else {
                "Save"
            },
        ));
    tx.popup_menu(menu, press, move |s: &mut State, action, tx| {
        let Some(c) = s.chat.as_ref() else { return };
        if c.scope != identity.0
            || c.owner != identity.1
            || c.generation != identity.2
            || c.archive != identity.3
            || (!c.archive && !visible(s))
            || reader(s).is_none()
        {
            return;
        }
        let Some(e) = c.entries.iter().find(|e| (e.offset, e.index) == key) else {
            return;
        };
        match action {
            Some("chat-select") => select_line(key, press, tx),
            Some("chat-opinion") => {
                let excerpt = selected.unwrap_or_else(|| attachments::copy_text(e).into_owned());
                if let Some(source) = reader(s).cloned() {
                    transfer::opinion(s, source, &excerpt, tx);
                }
            }
            Some("chat-save") => index::mark(s, key, tx),
            Some("chat-quote") if !c.archive => quote(s, key, selected.as_deref(), tx),
            Some("chat-copy") => command_ui::navigation::copy_and_announce(
                tx,
                selected.unwrap_or_else(|| attachments::copy_text(e).into_owned()),
                "Copied",
            ),
            _ => {}
        }
    });
}

fn delivery_icon(icon: ActionIcon, label: &str) -> El {
    row().size(18., 20.).shrink_by(0.).center().label(label).help(label)
        .child(controls::action_icon(icon, ui::readable_ink(color(theme::LINK), conversation::prompt_fill(), 3.)))
}

// Inline code that is a whole local address links as written: agents often put a
// `file:///…` or report URL in backticks. A web address in code stays code. Other code
// needs a directory component to read as a path.
fn file_reference(cwd: &str, value: &str) -> Option<String> {
    if let Some(link) = collie::terminal_screen::WebLink::parse(value)
        && (link.is_file()
            || link.is_reference()
            || link.is_session()
            || collie::report_link::ReportLink::parse(value).is_some())
    {
        return Some(link.url);
    }
    if !value.contains('/') {
        return None;
    }
    terminal::links::chat_file(cwd, value).map(|link| link.url)
}

/// When a transcript record was written, in local time.
fn sent_at(stamp: &str) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::parse(stamp, &time::format_description::well_known::Rfc3339).ok().map(local)
}

fn local(utc: time::OffsetDateTime) -> time::OffsetDateTime {
    utc.to_offset(time::UtcOffset::local_offset_at(utc).unwrap_or(time::UtcOffset::UTC))
}

/// A 12-hour clock: "3:34 PM".
fn clock(at: time::OffsetDateTime) -> String {
    let half = if at.hour() < 12 { "AM" } else { "PM" };
    let hour = match at.hour() % 12 {
        0 => 12,
        hour => hour,
    };
    format!("{hour}:{:02} {half}", at.minute())
}

fn day(at: time::OffsetDateTime) -> String {
    format!("{:.3} {}", at.month().to_string(), at.day())
}

/// The full date, for the hover label: "Dec 24, 2026 · 3:34 PM".
fn full_time(at: time::OffsetDateTime) -> String {
    format!("{}, {} · {}", day(at), at.year(), clock(at))
}

/// The stamp under a sent message, as short as it can be relative to today:
/// "3:34 PM", "Yesterday 3:34 PM", "Dec 24 · 3:34 PM", or "Dec 24, 2025 · 3:34 PM".
fn sent_label(at: time::OffsetDateTime, today: time::Date) -> String {
    let date = at.date();
    if date == today {
        clock(at)
    } else if today.previous_day() == Some(date) {
        format!("Yesterday {}", clock(at))
    } else if date.year() == today.year() {
        format!("{} · {}", day(at), clock(at))
    } else {
        full_time(at)
    }
}

fn sent_stamp(sent: &str) -> El {
    row().w_full().min_w(0.).pl(22.).pr(4.).justify_end().child(
        text(sent)
            .font(ui::type_scale::metadata())
            .color(color(theme::SUBTLE))
            .truncate(),
    )
}

fn message(
    c: &Chat,
    e: &Entry,
    agent: &server_api::Agent,
    touch: bool,
    view: &ConversationView,
    sent: Option<&str>,
) -> El {
    let key = (e.offset, e.index);
    let user = e.kind == Kind::User;
    let speaker = if user { "You" } else { agent.provider.name() };
    let mut label = speaker.to_owned();
    if let Some(at) = sent_at(&e.time) {
        label.push_str(" · ");
        label.push_str(&full_time(at));
    }
    if c.ack == Some(key) {
        label.push_str(" · Confirmed");
    }
    // A path sent through Rex can appear as plain text in the transcript.
    // Reuse local thumbnails, then fetch bounded previews for visible uploads.
    let (prompt, previews) = attachments::display(c, e);
    let card = conversation::card(format!("chat-message/{}/{}", key.0, key.1), &label)
        .focusable(true)
        .on_secondary_press_local(move |s: &mut State, press, tx| message_menu(s, key, press, tx))
        .on_selection_change(move |s: &mut State, change, _| {
            if let Some(c) = &mut s.chat {
                if let Some(sel) = change.selection().filter(|sel| !sel.text().is_empty()) {
                    c.selected = Some((key, sel.text().to_string()));
                } else if c.selected.as_ref().is_some_and(|(k, _)| *k == key) {
                    c.selected = None;
                }
            }
        });
    if user {
        let strip = if e.images > 0 {
            Some(images::view(c, e, touch).key(format!("chat-images/{}/{}", key.0, key.1)))
        } else if let Some(target) = c.target.as_ref().filter(|_| !previews.is_empty()) {
            Some(attachments::strip(
                format!("chat-attached-preview/{}/{}", key.0, key.1),
                &format!("sent-image/{}/{}", key.0, key.1),
                &previews,
                target,
                Some((c, e.offset)),
            ))
        } else {
            None
        };
        let confirmed = (c.ack == Some(key)).then(|| delivery_icon(ActionIcon::Check, "Confirmed"));
        col()
            .w_full()
            .min_w(0.)
            .gap(3.)
            .child(conversation::chat_prompt(card, &prompt, &e.title, strip, confirmed))
            .children(sent.map(|sent| sent_stamp(sent).key(format!("chat-sent/{}/{}", key.0, key.1))))
    } else {
        let mut markdown = ui::markdown::document(prompt.as_ref());
        if c.archive {
            markdown = markdown
                .text_links((), terminal::links::reference_text)
                .code_link(color(theme::INFO), |value| {
                    collie_protocol::reference::Reference::parse(value).map(|_| value.to_owned())
                });
        } else {
            let cwd = agent.cwd.clone();
            markdown = markdown
                .code_link(color(theme::INFO), move |value| file_reference(&cwd, value))
                .text_links((), terminal::links::chat_text);
        }
        view.message(card, Message::Reply {
            markdown: markdown.on_link_tx(terminal::links::open_chat),
            code_key: format!("chat-code/{}/{}", key.0, key.1),
        })
    }
}

fn toolbar(s: &State, c: &Chat, touch: bool) -> El {
    let h = if touch { 44. } else { 28. };
    let bar = row()
        .w_full()
        .items_center()
        .min_w(0.)
        .px(6.)
        .gap(4.)
        .h(h + 4.)
        .fill(color(theme::PANEL));
    if c.search {
        let mut input = controls::search_input(
            &c.query,
            QUERY,
            "Find in chat",
            "chat-index",
            "Find in conversation…",
        )
        .align_y(rune::Align::Center)
        .px(8.)
        .radius(5.)
        .fill(color(theme::FIELD))
        .on_edit(|s: &mut State| &mut s.chat.as_mut().unwrap().query)
        .on_input_key(index::input_key)
        .on_input_change(|s: &mut State, tx| {
            if let Some(c) = &mut s.chat {
                c.reset_index(tx)
            }
        });
        if let Some(cursor) = c.index.cursor {
            input = input.active_descendant(index::hit_key(cursor));
        }
        let clear = (!c.query.text.is_empty()).then(|| {
            controls::clear_search("chat-search-clear", QUERY, touch, |s, tx| {
                if let Some(c) = &mut s.chat {
                    c.query.clear();
                    c.reset_index(tx);
                }
            })
        });
        return bar
            .child(controls::search_field(input, clear, h, touch))
            .child(
                controls::finish_search("chat-search-done", "Close search", touch, |s, tx| {
                    back(s, tx);
                })
                .h(h),
            );
    }
    if c.panel != Panel::None {
        let title = match c.panel {
            Panel::Menu => "Chat",
            Panel::Changes => "Changes",
            Panel::Activity => "Activity",
            Panel::Saved => "Saved",
            Panel::Report => "Task report",
            Panel::Request if c.reply_to.is_some() => "Reply",
            Panel::Request => "Request",
            _ => "",
        };
        return bar
            .child(ui::label(title).grow(1.).min_w(0.).truncate())
            .child(
                controls::close_button("chat-panel-done", touch, |s, tx| {
                    index::panel(s, Panel::None, tx)
                })
                .h(h),
            );
    }
    bar.child(menu_button(s, touch))
        .child(rune::el().grow(1.))
        .child(search_button(touch))
}

pub(crate) fn search_button(touch: bool) -> El {
    icon_button("chat-find", "Find in chat", ActionIcon::Search, touch, find)
}

pub(crate) fn menu_button(s: &State, touch: bool) -> El {
    let c = s.chat.as_ref().unwrap();
    let h = controls::target_size(touch, 28.);
    let open = |s: &mut State, tx: &mut Tx| {
        let panel = if s.chat.as_ref().is_some_and(|c| c.panel == Panel::Menu) {
            Panel::None
        } else {
            Panel::Menu
        };
        index::panel(s, panel, tx)
    };
    let selected = c.panel == Panel::Menu;
    let mut menu = if touch {
        controls::more_button("chat-menu", selected, open)
    } else {
        controls::toolbar_button("chat-menu", "", selected, open)
            .px(0.)
            .child(chat_glyph())
    }
    .size(h, h)
    .center()
    .label("Chat menu")
    .help("Chat menu");
    if let Some((used, limit)) = c.context() {
        let ratio = used as f32 / limit as f32;
        let label = format!("Chat menu · {:.0}% context used", ratio * 100.);
        menu = menu.label(&label).help(&label);
    }
    menu
}

pub(crate) fn context_handle(s: &State) -> Option<El> {
    let (used, limit) = s.chat.as_ref()?.context()?;
    let ratio = used as f32 / limit as f32;
    let tone = if ratio >= 0.9 {
        theme::WORKING
    } else {
        theme::LINK
    };
    Some(
        controls::progress_track(ratio, color(tone))
            .key("chat-context")
            .w(64.)
            .fill(color(theme::MUTED).alpha(0.45)),
    )
}

/// Below this column width a decision card shows only its question; its options need room.
const CARD_OPTIONS_WIDTH: f32 = 560.;

/// A pending request as a card the width of the transcript column, on top of the composer.
/// Tapping the question opens it. A decision with one short set of options also shows them as
/// buttons, each opening the decision with that option chosen.
fn request_card(q: &collie::server_api::Question, title: &str, width: f32, touch: bool) -> El {
    let question = q.kind == "question";
    let id = q.id.clone();
    let open = chrome_button("chat-request", "", false, move |s, tx| open_request(s, &id, tx))
        .label(title)
        .h_full()
        .grow(1.)
        // The question keeps room to read before its options shrink.
        .min_w(if width >= CARD_OPTIONS_WIDTH { 240. } else { 0. })
        .px(12.)
        .gap(7.)
        .radius(9.)
        .items_center()
        .justify_start()
        .children(question.then(|| command_ui::question_icon(16.)))
        .child(
            text(if question { &q.body } else { title })
                .truncate()
                .min_w(0.)
                .grow(1.)
                .font(type_scale::section())
                .color(color(if question { theme::TEXT } else { theme::LINK })),
        );
    let options = q
        .details
        .as_ref()
        .filter(|info| q.decision().is_some() && info.groups.len() == 1 && width >= CARD_OPTIONS_WIDTH)
        .map(|info| &info.groups[0].options)
        .filter(|options| (1..=3).contains(&options.len()))
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(j, opt)| {
            let id = q.id.clone();
            let name = format!("{} - {}{}", opt.label, opt.text, if opt.recommended { ", recommended" } else { "" });
            ui::button(&format!("chat-request-option-{j}"), "", move |s, tx| {
                crate::decisions::choose(s, tx, &id, 0, j);
            })
            .label(&name)
            .help(&name)
            .press_on_return()
            .focus_ring(1., 0., color(theme::LINK))
            .h(controls::target_size(touch, 28.))
            .max_w(180.)
            .min_w(0.)
            .shrink()
            .px(10.)
            .gap(6.)
            .radius(7.)
            .fill(color(if opt.recommended { theme::PRIMARY } else { theme::CHROME }))
            .hover(color(if opt.recommended { theme::PRIMARY_HOVER } else { theme::OPTION_HOVER }))
            .child(
                text(&opt.label)
                    .font(type_scale::control())
                    .color(color(if opt.recommended { theme::LINK } else { theme::MUTED })),
            )
            .child(text(&opt.text).truncate().min_w(0.).font(type_scale::control()).color(color(theme::TEXT)))
        })
        .collect::<Vec<_>>();
    attention_bar("chat-request", open, options, touch)
}

fn attention_bar(key: &str, open: El, options: Vec<El>, touch: bool) -> El {
    // Touch options keep their 44-point targets inside the card.
    let height = if touch && !options.is_empty() { 52. } else { controls::target_size(touch, 40.) };
    // Desktop insets the card like the composer's field and buttons below it.
    let inset = if touch { 0. } else { 6. };
    let column = col().w_full().max_w(crate::chat::COLUMN_WIDTH).min_w(0.).px(inset);
    row().key(format!("{key}-row")).w_full().justify_center().pt(4.).pb(3.).child(column.child(
        row()
            .key(format!("{key}-surface"))
            .w_full()
            .min_w(0.)
            .h(height)
            .items_center()
            .gap(6.)
            .pr(4.)
            .radius(10.)
            .fill(color(theme::FIELD))
            .border(1., color(theme::BORDER))
            .child(open)
            .children(options),
    ))
}

pub(super) fn floating_row(height: f32) -> El {
    row()
        .h(height)
        .radius(height / 2.)
        .fill(color(theme::CHROME))
        .border(1., color(theme::BORDER))
}

fn compaction() -> El {
    let rule = || rune::el().h(1.).grow(1.).fill(color(theme::MUTED).alpha(0.4));
    row().w_full().items_center().gap(8.).py(8.)
        .child(rule())
        .child(controls::action_icon(ActionIcon::Compress, color(theme::MUTED)))
        .child(text("Context compacted").font(type_scale::control()).color(color(theme::MUTED)))
        .child(rule())
}

fn outgoing(mut list: El, c: &Chat) -> El {
    for (i, m) in c.outbox.iter().enumerate() {
        let (icon, label) = if m.delivered {
            (ActionIcon::Terminal, "Delivered to terminal · Waiting for confirmation")
        } else {
            (ActionIcon::Refreshing, "Sending")
        };
        let status = Some(delivery_icon(icon, label));
        let caption = attachments::without_uploads(&m.text, &m.images);
        let card = col()
            .key(format!("chat-outgoing/{i}"))
            .w_full()
            .min_w(0.)
            .gap(4.)
            .role("group")
            .label(format!("You · {label}"));
        let strip = c.target.as_ref().filter(|_| !m.images.is_empty()).map(|target| {
            attachments::strip(
                format!("chat-outgoing-images/{i}"),
                &format!("chat-outgoing-image/{i}"),
                &m.images,
                target,
                None,
            )
        });
        list = list.child(conversation::prompt(card, caption, strip, status));
    }
    list
}

thread_local! {
    static ROW_BUILDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Transcript rows built so far, for the proof that typing reuses them.
pub(super) fn row_builds() -> u64 {
    ROW_BUILDS.get()
}

fn building() {
    ROW_BUILDS.set(ROW_BUILDS.get() + 1);
}

/// Transcript records never change once written, so a cached row is named by
/// its records' positions. Lengths and flags still catch a record replaced
/// in place.
fn stamp<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::hash::DefaultHasher::new();
    for e in entries {
        (e.offset, e.index, e.kind as u8, e.title.len(), e.text.len(), e.time.len(), e.call.len())
            .hash(&mut hash);
        (e.failed, e.images, e.recorded, e.preview).hash(&mut hash);
    }
    hash.finish()
}

pub(crate) fn body(s: &State, touch: bool) -> El {
    let c = s.chat.as_ref().unwrap();
    if c.launching {
        let mut list = conversation::rows(col());
        if c.outbox.is_empty() {
            list = list.child(ui::label(if ready(s) {
                "Send a message to start chatting with Codex"
            } else {
                "Waiting for a live connection to send"
            }).wrap());
        }
        return conversation::viewport(LOG).grow(1.).child(outgoing(list, c));
    }
    let a = reader(s).unwrap();
    let inline = (c.panel == Panel::Request
        && s.expanded_terminal_draft.is_none()
        && c.bridge.prompt.as_ref().is_some_and(|p| {
            p.input.chars().count() <= 90 && p.input.lines().count() <= 4 && p.tool.len() < 32
        }))
    .then(|| blocking(s).and_then(|q| permission::card(c, q, controls::target_size(touch, 30.))))
    .flatten();
    let reply = blocking(s).filter(|q| {
        c.panel == Panel::Request
            && c.reply_to.as_ref() == Some(&q.id)
            && q.details.is_none()
            && q.body.chars().count() <= 180
            && q.body.lines().count() <= 3
    });
    if c.search || (c.panel != Panel::None && inline.is_none() && reply.is_none()) {
        return col()
            .grow(1.)
            .w_full()
            .min_h(0.)
            .min_w(0.)
            .fill(color(theme::PANEL))
            .child(toolbar(s, c, touch))
            .child(panels::content(s, c, a, touch));
    }
    let view = ConversationView::new(c.column_width, touch);
    let today = time::OffsetDateTime::from_unix_timestamp(ui::unix_time() as i64)
        .map_or(time::Date::MIN, |now| local(now).date());
    let mut log = conversation::viewport(LOG)
        .grow(1.)
        .focusable(true)
        .on_scroll_offset(c.viewport.observe())
        .scroll_anchor()
        .on_drawn_layout_tx(|s: &mut State, [_, top, _, height], tx| {
            if let Some(c) = &mut s.chat {
                c.viewport_top = top;
                c.viewport_height = height;
            }
            tx.live_only();
        })
        // Rune cannot anchor rows during a drag or fling. Protect the reading
        // window as soon as the reader leaves the tail, even within one screen.
        .on_scroll_tail_gap(1., |s: &mut State, far| {
            if let Some(c) = &mut s.chat {
                c.away = far;
                if !far && !c.history && c.restore.is_none() {
                    c.unread = 0;
                }
            }
        })
        .on_key(|s: &mut State, event, tx| {
            if event.key == rune::Key::Escape {
                back(s, tx)
            } else {
                controls::scroll_key(LOG, event, tx)
            }
        });
    let mut list = conversation::rows(col())
        .max_w(COLUMN_WIDTH)
        .on_layout_tx(|s: &mut State, [_, _, width, _], tx| {
            if let Some(c) = &mut s.chat && c.column_width != width {
                c.column_width = width;
            } else {
                tx.live_only();
            }
        });
    if c.start > 0 {
        let loading = c.request == ReadPage::Earlier && c.pending.is_some();
        list = list.child(
            chrome_button(
                "chat-older",
                if loading {
                    "Loading earlier messages…"
                } else {
                    "Load earlier messages"
                },
                false,
                |s, tx| read_page(s, ReadPage::Earlier, tx),
            )
            .h(if touch { 44. } else { 30. })
            .on_layout_tx(|s: &mut State, rect, tx| {
                if s.chat.as_ref().is_some_and(|c| near_top(c, rect)) {
                    read_page(s, ReadPage::Earlier, tx);
                } else {
                    tx.live_only();
                }
            }),
        );
    }
    // Typing, hovering and the composer rebuild the view without touching the
    // transcript. Reuse each row until its records or what it shows changes.
    let scope = rune::memo::digest(&(
        (&c.owner, &c.generation, c.archive, &c.target),
        (touch, c.column_width.to_bits(), crate::theme::active(), crate::polling::current().saver),
        (a.provider.name(), &a.cwd),
    ));
    let results = tools(c);
    let calls: HashSet<_> = c
        .entries
        .iter()
        .filter(|e| e.kind != Kind::Result && !e.call.is_empty())
        .map(|e| e.call.as_str())
        .collect();
    // Pair by ID before grouping so interleaved results stay with their calls.
    let rows: Vec<_> = c
        .entries
        .iter()
        .filter(|e| e.kind != Kind::Result || !calls.contains(e.call.as_str()))
        .collect();
    let mut count = 0;
    let mut group_end = 0;
    let mut collapsed = false;
    for (i, &e) in rows.iter().enumerate() {
        if i >= group_end && !c.search && !c.quiet {
            let run = rows[i..]
                .iter()
                .take_while(|entry| {
                    c.reveal != Some(entry.offset)
                        && entry.kind == Kind::Tool
                        && !entry.failed
                        && entry.images == 0
                        && (entry.recorded || results
                            .get(entry.call.as_str())
                            .is_some_and(|r| !r.failed && r.images == 0))
                })
                .count();
            group_end = i + run;
            collapsed = false;
            if run >= 2 {
                let batch = &rows[i..group_end];
                // A result arriving while the user inspects its input must
                // never fold the open detail out from under them.
                let open = batch.iter().any(|e| {
                    let key = (e.offset, e.index);
                    c.groups.contains(&key) || c.expanded.contains(&key)
                });
                collapsed = !open;
                list = list.child(rune::memo(
                    format!("chat-group/{}/{}", batch[0].offset, batch[0].index),
                    (scope, open, stamp(batch.iter().copied())),
                    || {
                        building();
                        activity::group(batch, open, touch)
                    },
                ));
                count += 1;
            }
        }
        if collapsed {
            continue;
        }
        let output = results
            .get(e.call.as_str())
            .copied()
            .filter(|_| e.kind != Kind::Result);
        let item = match e.kind {
            Kind::User | Kind::Assistant | Kind::Progress => {
                let key = Some((e.offset, e.index));
                let attached = c.attached.iter().find(|(k, _)| Some(*k) == key).map(|(_, images)| {
                    images.iter().map(|i| (i.path.as_str(), i.pixels.is_some())).collect::<Vec<_>>()
                });
                let marks = (c.ack == key, jumps::marks(c, e));
                // Relative to today, so it sits outside the cached record.
                let sent = (e.kind == Kind::User)
                    .then(|| sent_at(&e.time))
                    .flatten()
                    .map(|at| sent_label(at, today));
                rune::memo(
                    format!("chat-message/{}/{}", e.offset, e.index),
                    (scope, stamp([e]), marks, images::stamp(c, e.offset), attached, &sent),
                    || {
                        building();
                        jumps::track(message(c, e, a, touch, &view, sent.as_deref()), c, e)
                    },
                )
            }
            Kind::Notice if e.title == "Conversation compacted" => {
                compaction().key(format!("chat-notice/{}/{}", e.offset, e.index))
            }
            Kind::Notice => {
                ui::label(&e.title).key(format!("chat-notice/{}/{}", e.offset, e.index))
            }
            _ => {
                if c.quiet
                    && c.reveal != Some(e.offset)
                    && !e.failed
                    && !output.is_some_and(|r| r.failed)
                    && e.kind != Kind::Plan
                {
                    continue;
                }
                if c.expanded.contains(&(e.offset, e.index)) {
                    // An open card follows its paged detail, so build it each time.
                    activity::card(c, e, output, true, touch)
                } else {
                    rune::memo(
                        format!("chat-activity/{}/{}", e.offset, e.index),
                        (scope, stamp(std::iter::once(e).chain(output))),
                        || {
                            building();
                            activity::card(c, e, output, false, touch)
                        },
                    )
                }
            }
        };
        count += 1;
        let offset = e.offset;
        if c.first_unread == Some((offset, e.index)) {
            let rule = || {
                rune::el()
                    .h(1.)
                    .grow(1.)
                    .fill(color(theme::LINK).alpha(0.5))
            };
            list = list.child(
                row()
                    .key("chat-unread")
                    .w_full()
                    .gap(8.)
                    .items_center()
                    .child(rule())
                    .child(
                        text("New messages")
                            .color(color(theme::LINK))
                            .font(type_scale::control()),
                    )
                    .child(rule()),
            );
        }
        let first = i == 0 || rows[i - 1].offset != offset;
        let item = if first {
            col()
                .key(format!("chat-row/{offset}"))
                .w_full()
                .min_w(0.)
                .child(item)
                .on_drawn_layout_tx(move |s: &mut State, [_, y, _, height], tx| {
                    if let Some(c) = &mut s.chat
                        && let Some((at, inset)) = c.restore
                        && at == offset
                    {
                        c.restore = None;
                        let delta = (inset as f32).clamp(-16., (height - 1.).max(0.));
                        tx.scroll_to_instant(
                            LOG,
                            0.,
                            (c.viewport.offset() + y - c.viewport_top + delta).max(0.),
                        );
                        return;
                    }
                    if let Some(c) = &mut s.chat
                        && y <= c.viewport_top + 16.
                        && y + height + ROW_GAP > c.viewport_top + 16.
                    {
                        c.anchor = Some(offset);
                        c.inset = (c.viewport_top - y).round() as i32;
                    }
                    tx.live_only();
                })
        } else {
            item
        };
        list = list.child(item);
        for source in std::iter::once(e)
            .chain(output)
            .filter(|entry| entry.images > 0 && entry.kind != Kind::User)
        {
            list = list.child(rune::memo(
                format!("chat-images/{}/{}", source.offset, source.index),
                (scope, stamp([source]), images::stamp(c, source.offset)),
                || {
                    building();
                    images::view(c, source, touch)
                        .key(format!("chat-images/{}/{}", source.offset, source.index))
                },
            ));
        }
    }
    if count == 0 && c.error.is_none() && c.outbox.is_empty() {
        list = list.child(
            ui::label(if c.generation == PENDING_GENERATION {
                "No messages yet"
            } else if c.pending.is_some() {
                "Reading conversation…"
            } else {
                "No messages in this part of the conversation"
            })
            .wrap(),
        );
    }
    if c.history {
        list = list.child(
            chrome_button("chat-newer", "Load later messages", false, |s, tx| {
                read_page(s, ReadPage::Next, tx)
            })
            .h(if touch { 44. } else { 30. }),
        );
    }
    if !c.history && !c.archive {
        list = outgoing(list, c);
    }
    log = log.child(jumps::list(list, c, touch));
    let mut body = col()
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .w_full()
        .fill(color(theme::PANEL))
        .children((c.archive || inline.is_some()).then(|| toolbar(s, c, touch)))
        .child(
            col()
                .key("chat-log-frame")
                .w_full()
                .grow(1.)
                .min_h(0.)
                .child(log)
                .children(jumps::buttons(c, touch)),
        );
    if let Some(error) = &c.error {
        body = body.child(
            row()
                .items_center()
                .px(8.)
                .py(if touch { 0. } else { 3. })
                .gap(6.)
                .fill(color(theme::ERROR_PANEL))
                .child(
                    text(error)
                        .py(4.)
                        .wrap()
                        .grow(1.)
                        .min_w(0.)
                        .font(type_scale::control())
                        .color(color(theme::ERROR_TEXT)),
                )
                .child(
                    icon_button(
                        "chat-retry",
                        if c.pending.is_some() { "Retrying" } else { "Retry" },
                        if c.pending.is_some() { ActionIcon::Refreshing } else { ActionIcon::Refresh },
                        touch,
                        retry_page,
                    ).disabled(c.pending.is_some()),
                ),
        );
    }
    if touch && let Some(actions) = selection_actions(c) {
        body = body.child(actions);
    }
    if c.archive {
        return body;
    }
    if let Some(action) = command_ui::trail_button("chat-workflow", a) {
        body = body.child(attention_bar("chat-workflow", action.h_full().grow(1.), Vec::new(), touch));
    }
    if !s.demo && c.error.is_none() && !c.generation.is_empty() && !ready(s) {
        body = body.child(ui::label("Waiting for a live connection to send").wrap());
    }
    if let Some(card) = inline {
        return body
            .child(ui::divider())
            .child(card.px(10.).py(6.).fill(color(theme::FIELD)));
    }
    if let Some(q) = reply {
        return body.child(ui::divider()).child(
            row()
                .items_center()
                .w_full()
                .min_w(0.)
                .px(8.)
                .py(4.)
                .gap(8.)
                .fill(color(theme::FIELD))
                .child(command_ui::question_icon(16.))
                .child(
                    text(&q.body)
                        .font(type_scale::body())
                        .color(color(theme::TEXT))
                        .min_w(0.)
                        .grow(1.)
                        .wrap(),
                )
                .child(controls::close_button("chat-panel-done", touch, |s, tx| {
                    index::panel(s, Panel::None, tx)
                })),
        );
    }
    if let Some(q) = blocking(s) {
        let caption = if q.kind == "approval" {
            if c.bridge.prompt.as_ref().is_some_and(|p| p.question == q.id) {
                "Review permission"
            } else {
                "Open approval"
            }
        } else if q.decision().is_some() {
            "Answer"
        } else {
            "Open question"
        };
        let title = format!("{caption} · {}", q.body);
        body = body.child(request_card(q, &title, c.column_width, touch));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::{file_reference, full_time, sent_label};

    #[test]
    fn sent_stamps_shorten_relative_to_today() {
        use time::{Date, Month::*, OffsetDateTime, Time, UtcOffset};
        let day = |y, m, d| Date::from_calendar_date(y, m, d).unwrap();
        let at = |d: Date, h, min, offset| {
            OffsetDateTime::new_in_offset(d, Time::from_hms(h, min, 9).unwrap(), UtcOffset::from_hms(offset, 0, 0).unwrap())
        };
        let sent = at(day(2026, December, 24), 15, 34, -5);
        assert_eq!(sent_label(sent, day(2026, December, 24)), "3:34 PM");
        assert_eq!(sent_label(sent, day(2026, December, 25)), "Yesterday 3:34 PM");
        assert_eq!(sent_label(sent, day(2026, December, 29)), "Dec 24 · 3:34 PM");
        assert_eq!(sent_label(sent, day(2027, January, 2)), "Dec 24, 2026 · 3:34 PM");
        let late = at(day(2026, December, 31), 23, 5, -5);
        assert_eq!(sent_label(late, day(2027, January, 1)), "Yesterday 11:05 PM");
        assert_eq!(full_time(at(day(2026, March, 7), 9, 4, 0)), "Mar 7, 2026 · 9:04 AM");
        let today = day(2026, March, 7);
        assert_eq!(sent_label(at(today, 0, 15, 0), today), "12:15 AM");
        assert_eq!(sent_label(at(today, 12, 0, 0), today), "12:00 PM");
    }

    #[test]
    fn inline_file_references_require_a_concrete_path() {
        assert_eq!(
            file_reference("/project", "src/main.rs").as_deref(),
            Some("file:///project/src/main.rs")
        );
        assert_eq!(
            file_reference("", "/project/src/main.rs").as_deref(),
            Some("file:///project/src/main.rs")
        );
        assert!(file_reference("", "src/main.rs").is_none());
        for value in [
            "../private.txt",
            "cargo test",
            "https://example.test/a.rs",
            "x/y",
            "a.rs",
            "src/*.rs",
            "foo/bar.rs/",
        ] {
            assert!(file_reference("/project", value).is_none(), "{value}");
        }
        let report = format!("collie://report/{}/notes.html", "a".repeat(48));
        for value in ["file:///Users/x/2026%20notes.html", report.as_str()] {
            assert_eq!(file_reference("/project", value).as_deref(), Some(value));
        }
    }
}
