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
    let mut b = chrome_button(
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
        };
        b = b.child(glyph);
    }
    b
}

pub(super) fn tools(c: &Chat) -> HashMap<&str, &Entry> {
    c.entries
        .iter()
        .filter(|e| e.kind == Kind::Result && !e.call.is_empty())
        .map(|e| (e.call.as_str(), e))
        .collect()
}

pub(super) fn activity(e: &Entry, result: Option<&Entry>, open: bool, touch: bool) -> El {
    let key = (e.offset, e.index);
    let failed = e.failed || result.is_some_and(|r| r.failed);
    let accent = if failed {
        theme::ERROR_TEXT
    } else {
        theme::MUTED
    };
    let summary = e
        .text
        .lines()
        .find(|line| !line.starts_with("*** Begin Patch"))
        .unwrap_or("");
    let title = if failed {
        format!("{} failed", e.title)
    } else {
        e.title.clone()
    };
    let action = chrome_button(
        &format!("chat-tool/{}/{}", key.0, key.1),
        "",
        open,
        move |s, tx| {
            tx.wake_after(Duration::ZERO);
            if let Some(c) = &mut s.chat
                && !c.expanded.remove(&key)
            {
                c.expanded.insert(key);
            }
        },
    )
    .label(format!("{title} {summary}"))
    .h(if touch { 44. } else { 30. })
    .w_full()
    .min_w(0.)
    .gap(7.)
    .px(8.)
    .child(
        text(if open { "−" } else { "+" })
            .font(type_scale::title())
            .color(color(accent)),
    )
    .child(
        text(&title)
            .font(type_scale::control())
            .color(color(accent))
            .truncate()
            .max_w(130.),
    )
    .child(
        text(summary)
            .font(type_scale::control())
            .color(color(theme::TEXT))
            .truncate()
            .grow(1.)
            .min_w(0.),
    );
    let mut card = col()
        .key(format!("chat-activity/{}/{}", key.0, key.1))
        .w_full()
        .min_w(0.)
        .radius(5.)
        .fill(color(theme::FIELD))
        .child(action);
    if open {
        let mut detail = col().px(10.).py(8.).gap(4.).min_w(0.).w_full();
        for entry in std::iter::once(e).chain(result) {
            if entry.kind == Kind::Result {
                detail = detail.child(
                    text("Output")
                        .font(type_scale::section())
                        .color(color(accent)),
                )
            }
            if entry.kind == Kind::Patch {
                for line in entry.text.lines().take(160) {
                    let role = if line.starts_with('+') {
                        theme::ANSI_BRIGHT_GREEN
                    } else if line.starts_with('-') {
                        theme::ERROR_TEXT
                    } else {
                        theme::TEXT
                    };
                    detail = detail.child(
                        text(line)
                            .font(ui::mono())
                            .wrap()
                            .selectable(true)
                            .color(color(role)),
                    );
                }
                if entry.text.lines().count() > 160 {
                    detail = detail.child(ui::label("More lines in the terminal"));
                }
            } else {
                detail = detail.child(
                    text(&entry.text)
                        .font(ui::mono())
                        .wrap()
                        .selectable(true)
                        .color(color(theme::TEXT)),
                );
            }
        }
        card = card.child(detail.selection_group(true));
    }
    card
}

fn message_menu(s: &mut State, key: (u64, u32), press: rune::PointerPress, tx: &mut Tx) {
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
    let mut menu = PopupMenu::new();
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
            Some("chat-save") => index::mark(s, key, tx),
            Some("chat-quote") if !c.archive => quote(s, key, selected.as_deref(), tx),
            Some("chat-copy") => command_ui::navigation::copy_and_announce(
                tx,
                selected.unwrap_or_else(|| e.text.clone()),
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

// Only resolve standalone, file-shaped code spans. Never probe a path on
// the client. Opening a link still goes through the active Rex visit.
fn file_reference(cwd: &str, value: &str) -> Option<String> {
    use std::path::{Component, Path};
    let path = Path::new(value);
    if !value.contains('/')
        || value.contains("//")
        || value.starts_with('~')
        || value
            .chars()
            .any(|c| !(c.is_alphanumeric() || "/._-".contains(c)))
        || path.components().any(|c| c == Component::ParentDir)
        || path.extension()?.is_empty()
        || value.ends_with('/')
    {
        return None;
    }
    let absolute = Path::new(cwd).join(path);
    collie::terminal_screen::WebLink::file(&absolute).map(|link| link.url)
}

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
    // Only substitute thumbnails this visit already owns. Never read paths
    // supplied by transcript text. Copy and Quote keep the original prompt.
    let (prompt, previews) = attachments::display(c, e);
    let content = || {
        let mut markdown = rune_kit::Markdown::new(prompt.as_ref());
        if !c.archive {
            let cwd = agent.cwd.clone();
            markdown =
                markdown.code_link(color(theme::INFO), move |value| file_reference(&cwd, value));
        }
        markdown
            .selectable(true)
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
        .on_secondary_press(move |s: &mut State, press, tx| message_menu(s, key, press, tx))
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
                previews,
                target,
            ))
        } else {
            None
        };
        let confirmed = (c.ack == Some(key)).then(|| delivery_icon(ActionIcon::Check, "Confirmed"));
        prompt_surface(prompt_body(card, &prompt, strip, confirmed))
    } else {
        card.px(4.).py(5.).child(content())
    }
}

fn toolbar(s: &State, c: &Chat, a: &hq::Agent, touch: bool) -> El {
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
    let mut bar = bar.child(
        chrome_button("chat-menu", "Chat ▾", false, |s, tx| {
            index::panel(s, Panel::Menu, tx)
        })
        .h(h)
        .px(5.)
        .help("Changes, activity, saved messages and preferences"),
    );
    let working = shows_activity(s);
    if working {
        bar = bar.child(
            chrome_button("chat-working", "", false, |s, tx| {
                index::panel(s, Panel::Activity, tx)
            })
            .size(h, h)
            .px(0.)
            .center()
            .label("Working · Open activity")
            .help("Working · Open activity")
            .child(controls::activity_ring(14., color(theme::WORKING), None).a11y_hidden()),
        );
        let revision = a.phase_revision;
        let owner = a.id.clone();
        let stopped = c.stopped == Some(revision);
        bar = bar.child(ui::with_availability(
            icon_button(
                "chat-stop",
                if stopped { "Stopping…" } else { "Stop" },
                ActionIcon::Stop,
                touch,
                move |s, tx| stop(s, &owner, revision, tx),
            )
            .help(if stopped {
                "Stopping…"
            } else {
                "Send Escape to this working agent"
            }),
            !stopped && ready(s),
        ));
    }
    bar = bar.child(rune::el().grow(1.).min_w(0.));
    if c.away || c.history {
        let caption = if c.unread > 0 {
            format!("Latest · {} new", c.unread)
        } else {
            "Latest".into()
        };
        let mut latest_button =
            icon_button("chat-latest", &caption, ActionIcon::Latest, touch, latest);
        if c.unread > 0 {
            latest_button = latest_button.child(
                rune::el()
                    .pin(None, Some(4.), Some(3.), None)
                    .size(5., 5.)
                    .radius(2.5)
                    .fill(color(theme::LINK)),
            );
        }
        bar = bar.child(latest_button);
    }
    bar = bar.child(icon_button(
        "chat-find",
        "Find in chat",
        ActionIcon::Search,
        touch,
        find,
    ));
    bar
}

pub(crate) fn body(s: &State, touch: bool) -> El {
    let c = s.chat.as_ref().unwrap();
    let a = reader(s).unwrap();
    let inline = (c.panel == Panel::Request
        && s.expanded_terminal_draft.is_none()
        && c.bridge.prompt.as_ref().is_some_and(|p| {
            p.input.chars().count() <= 90 && p.input.lines().count() <= 4 && p.tool.len() < 32
        }))
    .then(|| blocking(s).and_then(|q| permission::card(c, q, controls::target_size(touch, 30.))))
    .flatten();
    if c.search || (c.panel != Panel::None && inline.is_none()) {
        return col()
            .grow(1.)
            .w_full()
            .min_h(0.)
            .min_w(0.)
            .fill(color(theme::PANEL))
            .child(toolbar(s, c, a, touch))
            .child(panels::content(s, c, a, touch));
    }
    let style = crate::ui::markdown::style(font(14., 400.).lh(21.));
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
        .on_drawn_layout_tx(|s: &mut State, [_, top, _, _], tx| {
            if let Some(c) = &mut s.chat {
                c.viewport_top = top;
            }
            tx.live_only();
        })
        .on_far_from_bottom(60., |s: &mut State, far| {
            if let Some(c) = &mut s.chat {
                c.away = far;
                if !far {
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
        .max_w(780.)
        .min_w(0.)
        .px(10.)
        .py(10.)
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
            .h(if touch { 44. } else { 30. }),
        );
    }
    let results = tools(c);
    let calls: HashSet<_> = c
        .entries
        .iter()
        .filter(|e| e.kind != Kind::Result && !e.call.is_empty())
        .map(|e| e.call.as_str())
        .collect();
    // Fold only successful runs. Keep edits, plans, failures and the
    // currently running command individually inspectable.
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
                        && results
                            .get(entry.call.as_str())
                            .is_some_and(|r| !r.failed && r.images == 0)
                })
                .count();
            group_end = i + run;
            let key = (e.offset, e.index);
            let open = c.groups.contains(&key);
            collapsed = run >= 4 && !open;
            if run >= 4 {
                let action = if open { "Hide" } else { "Show" };
                list = list.child(
                    chrome_button(
                        &format!("chat-group/{}/{}", key.0, key.1),
                        &format!("{action} {run} completed tools"),
                        open,
                        move |s, _| {
                            if let Some(c) = &mut s.chat
                                && !c.groups.remove(&key)
                            {
                                c.groups.insert(key);
                            }
                        },
                    )
                    .w_full()
                    .h(if touch { 44. } else { 30. }),
                );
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
            Kind::User | Kind::Assistant | Kind::Progress => message(c, e, a, touch, &style),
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
                activity(e, output, c.expanded.contains(&(e.offset, e.index)), touch)
            }
        };
        count += 1;
        let offset = e.offset;
        let first = i == 0 || rows[i - 1].offset != offset;
        let item = if first {
            col()
                .key(format!("chat-row/{offset}"))
                .w_full()
                .min_w(0.)
                .child(item)
                .on_drawn_layout_tx(move |s: &mut State, [_, y, _, height], tx| {
                    if let Some(c) = &mut s.chat
                        && y <= c.viewport_top + 16.
                        && y + height + ROW_GAP > c.viewport_top + 16.
                    {
                        c.anchor = Some(offset);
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
    if count == 0 && c.error.is_none() {
        list = list.child(
            ui::label(if c.pending.is_some() {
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
                )
            });
            list = list.child(prompt_surface(prompt_body(card, caption, strip, status)));
        }
    }
    log = log.child(list);
    let mut body = col()
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .w_full()
        .fill(color(theme::PANEL))
        .child(toolbar(s, c, a, touch))
        .child(log);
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
    if c.archive {
        return body;
    }
    if !s.demo && c.error.is_none() && !c.generation.is_empty() && !ready(s) {
        body = body.child(ui::label("Waiting for a live connection to send").wrap());
    }
    if let Some(card) = inline {
        return body
            .child(ui::divider())
            .child(card.px(10.).py(6.).fill(color(theme::FIELD)));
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
            .child(
                text(&title)
                    .truncate()
                    .min_w(0.)
                    .font(type_scale::section())
                    .color(color(theme::LINK)),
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
