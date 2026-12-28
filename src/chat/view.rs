use super::*;
use crate::ui::controls::{ActionIcon, icon_button};
use crate::{
    theme,
    ui::{self, chrome_button, color, controls, font, type_scale},
};
use collie_protocol::chat::Kind;
use rune::{El, ScrollSpec, col, row, text};
use std::collections::HashMap;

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
    b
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

fn prompt_fill() -> rune::Color {
    color(theme::PANEL).mix(color(theme::ACCENT), 0.12)
}

fn prompt_text(caption: &str) -> El {
    text(caption)
        .font(font(14., 400.).lh(20.))
        .color(ui::readable_ink(color(theme::TEXT), prompt_fill(), 4.5))
        .wrap_anywhere()
        .selectable(true)
}

fn delivery_icon(icon: ActionIcon, label: &str) -> El {
    row().size(18., 20.).shrink_by(0.).center().label(label).help(label)
        .child(controls::action_icon(icon, ui::readable_ink(color(theme::LINK), prompt_fill(), 3.)))
}

fn prompt_body(card: El, caption: &str, strip: Option<El>, status: Option<El>) -> El {
    if caption.is_empty() && let Some(images) = strip {
        return card.child(prompt_row(images, status));
    }
    card.child(prompt_row(prompt_text(caption), status)).children(strip)
}

fn prompt_row(body: El, status: Option<El>) -> El {
    row().w_full().min_w(0.).gap(5.).items_end()
        .child(body.grow(1.).min_w(0.))
        .children(status)
}

fn prompt_surface(content: El) -> El {
    col()
        .w_full()
        .min_w(0.)
        .pl(22.)
        .child(content
            .fill(prompt_fill())
            .border(1., color(theme::ACCENT).alpha(0.45))
            .radius(9.).px(12.).py(9.))
}

// Inline code needs a directory component to distinguish it from ordinary text.
fn file_reference(cwd: &str, value: &str) -> Option<String> {
    if !value.contains('/') {
        return None;
    }
    terminal::links::chat_file(cwd, value).map(|link| link.url)
}

const MESSAGE_PAD: f32 = 4.;

fn message(
    c: &Chat,
    e: &Entry,
    agent: &hq::Agent,
    touch: bool,
    style: &rune_kit::MarkdownStyle,
) -> El {
    let key = (e.offset, e.index);
    let user = e.kind == Kind::User;
    let speaker = if user { "You" } else { agent.provider.name() };
    let time = e.time.get(11..16).unwrap_or("");
    let mut label = speaker.to_owned();
    if !time.is_empty() {
        label.push_str(&format!(" · {time}"));
        if e.time.ends_with('Z') {
            label.push_str(" UTC");
        }
    }
    if c.ack == Some(key) {
        label.push_str(" · Confirmed");
    }
    // A path sent through Rex can appear as plain text in the transcript.
    // Reuse local thumbnails, then fetch bounded previews for visible uploads.
    let (prompt, previews) = attachments::display(c, e);
    let content = || {
        let mut markdown = ui::markdown::document(prompt.as_ref());
        if !c.archive {
            let cwd = agent.cwd.clone();
            markdown =
                markdown.code_link(color(theme::INFO), move |value| file_reference(&cwd, value));
        }
        markdown
            .code_frame_key(key)
            .code_frame(move |block, frame| {
                let source = frame.source.to_owned();
                col()
                    .w_full()
                    .min_w(0.)
                    .child(
                        row()
                            .items_center()
                            .w_full()
                            .child(
                                ui::label(frame.language.unwrap_or("Code").to_owned())
                                    .min_w(0.)
                                    .grow(1.)
                                    .truncate(),
                            )
                            .child(icon_button(
                                &format!("chat-code/{}/{}/{}", key.0, key.1, frame.index),
                                "Copy code",
                                ActionIcon::Copy,
                                touch,
                                move |_, tx| {
                                    command_ui::navigation::copy_and_announce(
                                        tx,
                                        source.clone(),
                                        "Code copied",
                                    );
                                },
                            )),
                    )
                    .child(block)
            })
            .on_link_tx(terminal::links::open_chat)
            .render(style)
    };
    let card = col()
        .key(format!("chat-message/{}/{}", key.0, key.1))
        .w_full()
        .min_w(0.)
        .gap(4.)
        .focusable(true)
        .role("group")
        .label(&label)
        .help(&label)
        .on_secondary_press_local(move |s: &mut State, press, tx| message_menu(s, key, press, tx))
        .selection_group(true)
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
        prompt_surface(prompt_body(card, &prompt, strip, confirmed))
    } else {
        card.px(MESSAGE_PAD).py(5.).child(content())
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
        list = list.child(prompt_surface(prompt_body(card, caption, strip, status)));
    }
    list
}

pub(crate) fn body(s: &State, touch: bool) -> El {
    let c = s.chat.as_ref().unwrap();
    if c.launching {
        let mut list = col().key(LOG).w_full().grow(1.).min_h(0.)
            .scroll(ScrollSpec::stick_bottom()).padding(10.).gap(6.);
        if c.outbox.is_empty() {
            list = list.child(ui::label(if ready(s) {
                "Send a message to start chatting with Codex"
            } else {
                "Waiting for a live connection to send"
            }).wrap());
        }
        return outgoing(list, c);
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
    const LIST_PAD: f32 = 10.;
    let style = ui::markdown::style(font(14., 400.).lh(21.))
        .text_width(c.markdown_width);
    let mut log = col()
        .key(LOG)
        .grow(1.)
        .w_full()
        .min_h(0.)
        .min_w(0.)
        .items_center()
        .focusable(true)
        .scroll(ScrollSpec::stick_bottom())
        .on_scroll_offset(c.viewport.observe())
        .scroll_anchor()
        .on_drawn_layout_tx(|s: &mut State, [_, top, _, height], tx| {
            if let Some(c) = &mut s.chat {
                c.viewport_top = top;
                c.viewport_height = height;
            }
            tx.live_only();
        })
        .on_far_from_bottom(60., |s: &mut State, far| {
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
    const ROW_GAP: f32 = 6.;
    let mut list = col()
        .w_full()
        .max_w(COLUMN_WIDTH)
        .min_w(0.)
        .px(LIST_PAD)
        .py(10.)
        .on_layout_tx(|s: &mut State, [_, _, width, _], tx| {
            // Give Rune the space available for wrapping before it scrolls a table.
            let available = width - 2. * (LIST_PAD + MESSAGE_PAD);
            if let Some(c) = &mut s.chat && c.markdown_width != available {
                c.markdown_width = available;
            } else {
                tx.live_only();
            }
        })
        .gap(ROW_GAP)
        .shrink_by(0.);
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
                list = list.child(activity::group(batch, open, touch));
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
            Kind::User | Kind::Assistant | Kind::Progress => jumps::track(message(c, e, a, touch, &style), c, e),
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
                activity::card(
                    c,
                    e,
                    output,
                    c.expanded.contains(&(e.offset, e.index)),
                    touch,
                )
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
            list = list.child(
                images::view(c, source, touch)
                    .key(format!("chat-images/{}/{}", source.offset, source.index)),
            );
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
    if let Some(progress)=&a.workflow {
        let owner=a.id.clone();
        let id=progress.id.clone();
        body=body.child(crate::ui::chrome_button("chat-workflow",&progress.title,false,move|s,tx|{
            crate::workflows_ui::open_run(s,tx,&owner,&id)
        }).h(controls::target_size(touch,32.)));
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
        let id = q.id.clone();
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
        body = body.child(
            chrome_button("chat-request", "", false, move |s, tx| {
                open_request(s, &id, tx);
            })
            .label(&title)
            .w_full()
            .h(44.)
            .px(10.)
            .center()
            .hover(rune::Color::TRANSPARENT)
            .hover_group_pointer()
            .child(
                floating_row(36.)
                    .key("chat-request-surface")
                    .group_fill(color(theme::BORDER))
                    .w_full()
                    .min_w(0.)
                    .items_center()
                    .px(12.)
                    .gap(7.)
                    .children((q.kind == "question").then(|| command_ui::question_icon(16.)))
                    .child(
                        text(if q.kind == "question" { &q.body } else { &title })
                            .truncate()
                            .min_w(0.)
                            .grow(1.)
                            .font(type_scale::section())
                            .color(color(if q.kind == "question" { theme::TEXT } else { theme::LINK })),
                    ),
            ),
        );
    }
    body
}

#[cfg(test)]
mod tests {
    use super::file_reference;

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
    }
}
