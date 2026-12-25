use super::*;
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

fn message(c: &Chat, e: &Entry, name: &str, touch: bool, style: &rune_kit::MarkdownStyle) -> El {
    let key = (e.offset, e.index);
    let user = e.kind == Kind::User;
    let label = if c.ack == Some(key) {
        "You ✓"
    } else if user {
        "You"
    } else {
        name
    };
    let time = e.time.get(11..16).unwrap_or("");
    let time = if e.time.ends_with('Z') {
        format!("{time} UTC")
    } else {
        time.to_owned()
    };
    let h = if touch { 44. } else { 26. };
    let head = row()
        .items_center()
        .w_full()
        .gap(4.)
        .child(
            text(label)
                .font(type_scale::section())
                .color(color(if user { theme::LINK } else { theme::TEXT })),
        )
        .child(
            text(time)
                .font(type_scale::metadata())
                .color(color(theme::MUTED))
                .truncate()
                .min_w(0.)
                .grow(1.),
        )
        .child(
            controls::more_button(
                &format!("chat-more/{}/{}", key.0, key.1),
                c.actions == Some(key),
                move |s, _| {
                    if let Some(c) = &mut s.chat {
                        c.actions = (c.actions != Some(key)).then_some(key);
                    }
                },
            )
            .label("Message actions")
            .help("Copy or save message")
            .h(h)
            .min_w(if touch { 44. } else { 28. })
            .px(4.),
        )
        .children((!c.archive).then(|| {
            chrome_button(
                &format!("chat-quote/{}/{}", key.0, key.1),
                "Quote",
                false,
                move |s, tx| quote(s, key, tx),
            )
            .h(h)
            .help("Add the selection or message to your draft")
        }));
    let content = if user {
        text(&e.text)
            .font(font(14., 400.).lh(20.))
            .color(color(theme::TEXT))
            .wrap()
            .selectable(true)
    } else {
        rune_kit::Markdown::new(e.text.as_str())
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
                            .child(
                                chrome_button(
                                    &format!("chat-code/{}/{}/{}", key.0, key.1, frame.index),
                                    "Copy code",
                                    false,
                                    move |_, tx| {
                                        command_ui::navigation::copy_and_announce(
                                            tx,
                                            source.clone(),
                                            "Code copied",
                                        );
                                    },
                                )
                                .h(h),
                            ),
                    )
                    .child(block)
            })
            .on_link_tx(terminal::links::open_chat)
            .render(style)
    };
    let mut card =
        col()
            .key(format!("chat-message/{}/{}", key.0, key.1))
            .w_full()
            .min_w(0.)
            .gap(4.)
            .px(10.)
            .py(8.)
            .radius(6.)
            .child(head)
            .children((c.actions == Some(key)).then(|| {
                row()
                    .key("message-actions")
                    .w_full()
                    .justify_end()
                    .items_center()
                    .child(
                        chrome_button(
                            &format!("chat-save/{}/{}", key.0, key.1),
                            if c.visit.marks.contains(&key) {
                                "Unsave"
                            } else {
                                "Save"
                            },
                            c.visit.marks.contains(&key),
                            move |s, _| index::mark(s, key),
                        )
                        .h(h)
                        .px(5.),
                    )
                    .child(
                        chrome_button(
                            &format!("chat-copy/{}/{}", key.0, key.1),
                            "Copy",
                            false,
                            move |s, tx| {
                                if let Some(c) = &mut s.chat {
                                    c.actions = None;
                                }
                                if let Some(entry) = s.chat.as_ref().and_then(|c| {
                                    c.entries.iter().find(|e| (e.offset, e.index) == key)
                                }) {
                                    command_ui::navigation::copy_and_announce(
                                        tx,
                                        entry.text.clone(),
                                        "Message copied",
                                    );
                                }
                            },
                        )
                        .h(h),
                    )
            }))
            .child(
                col()
                    .w_full()
                    .min_w(0.)
                    .selection_group(true)
                    .on_selection_change(move |s: &mut State, change, _| {
                        if let Some(c) = &mut s.chat
                            && let Some(selection) =
                                change.selection().filter(|sel| !sel.text().is_empty())
                        {
                            c.selected = Some((key, selection.text().to_string()));
                        }
                    })
                    .child(content),
            );
    if user {
        card = card.fill(color(theme::FIELD));
        if e.images > 0 {
            card = card.child(images::view(c, e, touch));
        }
    }
    card
}

fn toolbar(c: &Chat, touch: bool) -> El {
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
        return bar
            .child(
                controls::search_input(
                    &c.query,
                    QUERY,
                    "Find in chat",
                    LOG,
                    "Find in conversation…",
                )
                .align_y(rune::Align::Center)
                .h(h)
                .px(8.)
                .radius(5.)
                .fill(color(theme::FIELD))
                .on_edit(|s: &mut State| &mut s.chat.as_mut().unwrap().query)
                .on_input_change(|s: &mut State, tx| {
                    if let Some(c) = &mut s.chat {
                        c.reset_index(tx)
                    }
                }),
            )
            .child(
                chrome_button("chat-search-done", "Done", false, |s, tx| {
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
            Panel::Request => "Request",
            _ => "",
        };
        return bar
            .child(ui::label(title).grow(1.).min_w(0.).truncate())
            .child(
                chrome_button("chat-panel-done", "Done", false, |s, tx| {
                    index::panel(s, Panel::None, tx)
                })
                .h(h),
            );
    }
    let mut bar = bar
        .child(
            chrome_button("chat-menu", "Chat ▾", false, |s, tx| {
                index::panel(s, Panel::Menu, tx)
            })
            .h(h)
            .px(5.)
            .help("Changes, activity, saved messages and preferences"),
        )
        .child(rune::el().grow(1.).min_w(0.));
    if c.away || c.history {
        let caption = if c.unread > 0 {
            format!("{} new", c.unread)
        } else {
            "Latest".into()
        };
        bar = bar.child(
            chrome_button("chat-latest", &caption, false, latest)
                .h(h)
                .px(4.),
        );
    }
    bar.child(
        chrome_button(
            "chat-activity",
            if c.quiet { "Show tools" } else { "Hide tools" },
            false,
            |s, _| {
                if let Some(c) = &mut s.chat {
                    c.quiet = !c.quiet;
                }
            },
        )
        .h(h),
    )
    .child(
        chrome_button("chat-find", "Find", false, |s, tx| {
            if let Some(c) = &mut s.chat {
                c.search = true;
                c.reset_index(tx);
                tx.focus_when_shown(QUERY, false);
            }
        })
        .h(h),
    )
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
            .child(toolbar(c, touch))
            .child(panels::content(s, c, a, touch));
    }
    let working = !c.archive && a.phase == AgentPhase::Working;
    let style = rune_kit::MarkdownStyle::neutral(theme::active().is_dark())
        .text(color(theme::TEXT))
        .muted(color(theme::MUTED))
        .heading_color(color(theme::TEXT))
        .link(color(theme::LINK))
        .link_hover(color(theme::INFO))
        .inline_code_bg(color(theme::FIELD))
        .code_block(color(theme::FIELD), color(theme::BORDER))
        .quote(color(theme::BORDER), 2., 10., color(theme::MUTED))
        .rule(color(theme::BORDER))
        .body_font(font(14., 400.).lh(21.));
    let mut log = col()
        .key(LOG)
        .grow(1.)
        .w_full()
        .min_h(0.)
        .min_w(0.)
        .items_center()
        .focusable(true)
        .scroll(ScrollSpec::stick_bottom())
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
    let mut list = col()
        .w_full()
        .max_w(780.)
        .min_w(0.)
        .px(10.)
        .py(10.)
        .gap(6.)
        .shrink_by(0.);
    if c.start > 0 {
        let loading = c.earlier && c.pending.is_some();
        list = list.child(
            chrome_button(
                "chat-older",
                if loading {
                    "Loading earlier messages…"
                } else {
                    "Load earlier messages"
                },
                false,
                |s, tx| refresh(s, true, tx),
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
            Kind::User | Kind::Assistant | Kind::Progress => {
                message(c, e, a.provider.name(), touch, &style)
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
                        && y + height > c.viewport_top + 16.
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
                refresh(s, false, tx)
            })
            .h(if touch { 44. } else { 30. }),
        );
    }
    if !c.history && !c.archive {
        if let Some(card) = report::card(s, c, touch) {
            list = list.child(card);
        }
        for (i, m) in c.outbox.iter().enumerate() {
            list = list.child(
                col()
                    .key(format!("chat-outgoing/{i}"))
                    .w_full()
                    .min_w(0.)
                    .padding(10.)
                    .gap(5.)
                    .radius(6.)
                    .fill(color(theme::FIELD))
                    .child(ui::label(if m.delivered {
                        "You · Delivered to terminal"
                    } else {
                        "You · Sending…"
                    }))
                    .child(
                        text(&m.text)
                            .font(type_scale::body())
                            .color(color(theme::TEXT))
                            .wrap(),
                    ),
            );
        }
    }
    log = log.child(list);
    let mut body = col()
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .w_full()
        .fill(color(theme::PANEL))
        .child(toolbar(c, touch))
        .child(log);
    if let Some(error) = &c.error {
        body = body.child(
            row()
                .items_center()
                .px(8.)
                .py(6.)
                .gap(6.)
                .fill(color(theme::ERROR_PANEL))
                .child(
                    text(error)
                        .wrap()
                        .grow(1.)
                        .min_w(0.)
                        .font(type_scale::control())
                        .color(color(theme::ERROR_TEXT)),
                )
                .child(chrome_button("chat-retry", "Retry", false, |s, tx| {
                    refresh(s, false, tx)
                })),
        );
    }
    if c.archive {
        return body;
    }
    if let Some(strip) = attachments::view(s, c) {
        body = body.child(strip);
    }
    if !s.demo && c.error.is_none() && !c.generation.is_empty() && !ready(s) {
        body = body.child(ui::label("Waiting for a live connection to send").wrap());
    }
    if working && blocking(s).is_none() {
        let revision = a.phase_revision;
        let owner = a.id.clone();
        let stopped = c.stopped == Some(revision);
        let mut progress = "Working".to_owned();
        if let Some(elapsed) = a.phase_changed_at.and_then(|t| c.clock.checked_sub(t)) {
            progress.push_str(&format!(" · {}:{:02}", elapsed / 60, elapsed % 60));
        }
        if let Some(d) = &a.delegation {
            progress.push_str(&format!(" · {}/{} agents returned", d.returned, d.started));
        } else if let Some(e) = c.entries.iter().rev().find(|e| {
            matches!(
                e.kind,
                Kind::Tool | Kind::Patch | Kind::Agent | Kind::Assistant | Kind::User
            )
        }) && !e.call.is_empty()
            && !results.contains_key(e.call.as_str())
        {
            progress.push_str(&format!(
                " · {} {}",
                e.title,
                e.text.lines().next().unwrap_or("")
            ));
        }
        body = body.child(
            row()
                .w_full()
                .items_center()
                .px(10.)
                .gap(6.)
                .child(
                    chrome_button("chat-working", "", false, |s, tx| {
                        index::panel(s, Panel::Activity, tx)
                    })
                    .grow(1.)
                    .min_w(0.)
                    .h(controls::target_size(touch, 28.))
                    .child(
                        text(progress)
                            .font(type_scale::control())
                            .color(color(theme::WORKING))
                            .grow(1.)
                            .min_w(0.)
                            .truncate(),
                    ),
                )
                .child(ui::with_availability(
                    chrome_button(
                        "chat-stop",
                        if stopped { "Stopping…" } else { "Stop" },
                        false,
                        move |s, tx| {
                            stop(s, &owner, revision, tx);
                        },
                    )
                    .h(if touch { 44. } else { 28. })
                    .help("Send Escape to this working agent"),
                    !stopped && ready(s),
                )),
        );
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
