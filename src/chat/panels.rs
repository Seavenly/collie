//! Secondary surfaces replace the reading column on narrow screens.
use super::*;
use crate::{
    theme,
    ui::{self, chrome_button, color, controls, type_scale},
};
use collie::worktree::DiffScope;
use collie_protocol::chat::Kind;
use rune::{El, ScrollSpec, col, row, text};

pub(crate) fn archive_view(s: &State, bounds: [f32; 4], touch: bool) -> Option<El> {
    s.chat.as_ref().filter(|c| c.archive)?;
    let agent = reader(s)?;
    let header = controls::dialog_header(
        format!("Archive · {}", agent.title),
        bounds[2] < 375.,
        touch,
    )
    .child(controls::close_button(
        "chat-archive-close",
        touch,
        visits::close_archive,
    ));
    Some(
        ui::form_overlay("chat-archive-overlay", bounds)
            .padding(8.)
            .child(
                controls::dialog(
                    "archive-chat-dialog",
                    "Archived conversation",
                    theme::CHROME,
                )
                .modal_tx(true, visits::close_archive)
                .w_full()
                .max_w(880.)
                .h((bounds[3] - 16.).max(80.))
                .child(header)
                .child(ui::divider())
                .child(view::body(s, touch)),
            ),
    )
}

fn line(key: &str, caption: &str, h: f32, action: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    chrome_button(key, "", false, action)
        .h(h)
        .w_full()
        .min_w(0.)
        .label(caption)
        .child(
            text(caption)
                .font(type_scale::body())
                .color(color(theme::TEXT))
                .min_w(0.)
                .grow(1.)
                .truncate()
                .help_when_truncated(caption),
        )
}

fn preview(e: &Entry) -> String {
    let text = e.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if matches!(e.kind, Kind::Assistant | Kind::Progress) {
        text.replace("**", "").replace('`', "")
    } else {
        text
    }
}

pub(super) fn content(s: &State, c: &Chat, a: &hq::Agent, touch: bool) -> El {
    let h = controls::target_size(touch, 32.);
    let mut items = col()
        .w_full()
        .max_w(780.)
        .min_w(0.)
        .shrink_by(0.)
        .gap(5.)
        .padding(10.);
    match c.panel {
        Panel::Menu => {
            let mut stats = Vec::new();
            if let Some(model) = &c.usage.model {
                stats.push(model.clone());
            }
            if let Some(n) = c.usage.tokens {
                stats.push(if let Some(limit) = c.usage.window.filter(|n| *n > 0) {
                    format!(
                        "{}% context · {n} of {limit} tokens",
                        n.saturating_mul(100) / limit
                    )
                } else {
                    format!("{n} input tokens")
                });
            }
            if !stats.is_empty() {
                items = items.child(ui::label(stats.join(" · ")).wrap());
            }
            if !c.archive && crate::reports::published(s, &a.target).is_some() {
                items = items.child(line("chat-task-report", "Task report", h, |s, tx| {
                    index::panel(s, Panel::Report, tx)
                }));
            }
            for (key, title, p) in [
                ("changes", "Changes", Panel::Changes),
                ("agents", "Activity", Panel::Activity),
                ("saved", "Saved messages", Panel::Saved),
            ] {
                items = items.child(line(&format!("chat-{key}"), title, h, move |s, tx| {
                    index::panel(s, p, tx)
                }));
            }
            items = items.child(line(
                "chat-activity",
                if c.quiet { "Show tools" } else { "Hide tools" },
                h,
                |s, tx| {
                    if let Some(c) = &mut s.chat {
                        c.quiet = !c.quiet;
                    }
                    index::panel(s, Panel::None, tx);
                },
            ));
            if !c.archive {
                let enabled = c.visit.permissions;
                items = items
                    .child(ui::divider())
                    .child(
                        controls::setting_switch(
                            "chat-permission-opt",
                            "Answer approvals in Chat",
                            enabled,
                            |s, tx| {
                                if let Some(c) = &mut s.chat {
                                    c.visit.permissions = !c.visit.permissions;
                                    c.bridge = Default::default();
                                    visits::save(s, None);
                                    tx.wake_after(Duration::ZERO);
                                }
                            },
                        )
                        .h(h),
                    )
                    .child(
                        ui::label(if enabled {
                            "This task only. Requests return to Terminal after 24 seconds."
                        } else {
                            "This task only. Requires updated hooks."
                        })
                        .wrap(),
                    );
                if enabled && c.bridge.error.is_some() {
                    items = items
                        .child(ui::label("Approval connection unavailable. Use Terminal.").wrap());
                }
                items = items.child(ui::divider()).child(
                    controls::setting_switch(
                        "chat-preference",
                        "Start new tasks in Chat",
                        s.command.chat_default(),
                        |s, _| {
                            command_ui::CommandView::set_chat_default(s, !s.command.chat_default());
                        },
                    )
                    .h(h),
                );
            }
        }
        Panel::Report => {
            items = items.child(
                report::card(s, c, touch).unwrap_or_else(|| ui::label("Report unavailable")),
            );
        }
        Panel::Saved => {
            if c.visit.marks.is_empty() {
                items =
                    items.child(ui::label("Choose Save on a message to keep its place.").wrap());
            }
            for (n, &(offset, i)) in c.visit.marks.iter().enumerate().rev() {
                let title = c
                    .entries
                    .iter()
                    .find(|e| e.offset == offset && e.index == i)
                    .map_or_else(|| format!("Saved message {}", n + 1), |e| preview(e));
                items = items.child(
                    row()
                        .w_full()
                        .items_center()
                        .child(
                            line(&format!("chat-saved/{n}"), &title, h, move |s, tx| {
                                index::jump(s, offset, tx)
                            })
                            .w(0.)
                            .grow(1.),
                        )
                        .child(
                            chrome_button(
                                &format!("chat-unsave/{n}"),
                                "Remove",
                                false,
                                move |s, _| index::mark(s, (offset, i)),
                            )
                            .h(h),
                        ),
                );
            }
        }
        Panel::Changes => {
            if !c.archive
                && let Some(root) = a.checkout_root.as_ref().filter(|p| p.starts_with('/'))
            {
                let mut links = row().w_full().flex_wrap().gap(5.);
                for (title, scope) in [
                    ("Unstaged", DiffScope::Unstaged),
                    ("Staged", DiffScope::Staged),
                ] {
                    let (owner, root) = (a.id.clone(), root.clone());
                    links = links.child(
                        chrome_button(
                            &format!("chat-review-{title}"),
                            title,
                            false,
                            move |s, tx| {
                                if visible(s)
                                    && let Some(a) = agent(s).filter(|a| {
                                        a.id == owner && a.checkout_root.as_ref() == Some(&root)
                                    })
                                {
                                    s.open_local_diff(
                                        a.target.clone(),
                                        root.clone(),
                                        scope.clone(),
                                        None,
                                        tx,
                                    );
                                }
                            },
                        )
                        .h(h),
                    );
                }
                items = items
                    .child(ui::label("Current checkout"))
                    .child(links)
                    .child(ui::divider());
            }
            items = items.child(ui::label("Edits requested in this conversation").wrap());
        }
        Panel::Activity => {
            if !c.archive
                && a.phase == AgentPhase::Working
                && let Some(elapsed) = a.phase_changed_at.and_then(|t| c.clock.checked_sub(t))
            {
                items = items.child(ui::label(format!(
                    "Elapsed {}:{:02}",
                    elapsed / 60,
                    elapsed % 60
                )));
            }
            if let Some(d) = &a.delegation {
                items = items.child(ui::label(format!(
                    "{} of {} agents returned",
                    d.returned, d.started
                )));
                for (n, child) in d.children.iter().enumerate() {
                    let title = s
                        .attention
                        .agents
                        .iter()
                        .find(|other| other.id == child.id)
                        .map_or_else(|| format!("Agent {}", n + 1), |a| a.title.clone());
                    let mark = if child.returned != 0 {
                        text("✓").color(color(theme::MUTED)).label("Returned")
                    } else {
                        controls::activity_ring(12., color(theme::WORKING), None).label("Working")
                    };
                    items = items.child(
                        row()
                            .items_center()
                            .gap(6.)
                            .child(mark)
                            .child(ui::label(title).grow(1.).min_w(0.).wrap()),
                    );
                }
            }
            let outputs = view::tools(c);
            for e in c
                .entries
                .iter()
                .rev()
                .filter(|e| e.kind == Kind::Tool && !outputs.contains_key(e.call.as_str()))
                .take(4)
            {
                items = items.child(view::activity(
                    e,
                    None,
                    c.expanded.contains(&(e.offset, e.index)),
                    touch,
                ));
            }
            items = items.child(ui::label("Delegated work").wrap());
        }
        Panel::Request => {
            if let Some(q) = blocking(s)
                && let Some(card) = permission::card(c, q, h)
            {
                items = items.child(card);
            } else if let Some(q) = blocking(s) {
                items = items.child(
                    text(&q.body)
                        .font(type_scale::body())
                        .wrap()
                        .color(color(theme::TEXT)),
                );
                if let Some(details) = &q.details {
                    items = items.child(ui::question_details::view(details, &q.id, true));
                }
                if q.decision().is_some()
                    && let Some(d) = &q.details
                {
                    for (n, choice) in d.groups.iter().flat_map(|g| g.options.iter()).enumerate() {
                        let expected = q.clone();
                        let value = format!("{} - {}", choice.label, choice.text);
                        items = items.child(line(
                            &format!("chat-choice/{n}"),
                            &format!("Choose {}", choice.label),
                            h,
                            move |s, tx| {
                                if blocking(s) == Some(&expected) {
                                    crate::decisions::prepare_choice(s, tx, &expected, &value);
                                }
                            },
                        ));
                    }
                }
                let id = q.id.clone();
                items = items.child(line(
                    "chat-answer",
                    if q.decision().is_some() {
                        "Respond to decision"
                    } else {
                        "Open in Terminal"
                    },
                    h,
                    move |s, tx| {
                        if blocking(s).is_some_and(|q| q.id == id && q.decision().is_some()) {
                            crate::decisions::select(s, tx, &id);
                        } else if visible(s) {
                            toggle(s, tx);
                        }
                    },
                ));
            } else {
                items = items.child(ui::label("Request closed"));
            }
        }
        Panel::None => {}
    }
    if let Some(mode) = c.mode() {
        let needle = c.query.text.trim().to_lowercase();
        let idx = &c.index;
        let hits = index::hits(c, s.demo, mode);
        if mode == "changes" {
            items = items.child(changes::summary(&hits, a, c.archive, h));
        }
        let reading = if c.away || c.history {
            c.anchor.unwrap_or(c.end)
        } else {
            c.end
        };
        let current = hits.iter().position(|e| e.offset <= reading);
        if c.search && mode == "prompts" {
            let mut controls = row()
                .w_full()
                .items_center()
                .gap(4.)
                .child(ui::label("Prompts").min_w(0.).grow(1.).truncate());
            for (caption, at) in [
                ("Previous", current.and_then(|i| hits.get(i + 1))),
                (
                    "Next",
                    current
                        .and_then(|i| i.checked_sub(1))
                        .and_then(|i| hits.get(i)),
                ),
            ] {
                if let Some(e) = at {
                    let pos = e.offset;
                    controls = controls.child(
                        chrome_button(
                            &format!("chat-nav-{caption}"),
                            caption,
                            false,
                            move |s, tx| index::jump(s, pos, tx),
                        )
                        .h(h),
                    );
                }
            }
            items = items.child(controls);
        } else if c.search && !hits.is_empty() {
            items = items.child(ui::label(if hits.len() == 1 {
                "1 match".to_owned()
            } else {
                format!("{} matches", hits.len())
            }));
        }
        let outputs = view::tools(c);
        for (n, e) in hits.iter().enumerate() {
            if c.search {
                let offset = e.offset;
                let key = (offset, e.index);
                let selected = idx
                    .cursor
                    .map_or(mode == "prompts" && current == Some(n), |k| k == key);
                let highlight_bg = if selected {
                    theme::PANEL
                } else {
                    theme::SELECTED
                };
                let (excerpt, highlight) = search_excerpt(e, &needle);
                let spans = highlight
                    .map(|range| {
                        rune::Span::new(range.start, range.end).bg(color(highlight_bg), 2.)
                    })
                    .into_iter()
                    .collect::<Vec<_>>();
                let tag = if mode == "prompts" {
                    format!("{}", n + 1)
                } else {
                    index::label(e.kind).to_owned()
                };
                items = items.child(
                    controls::list_item(row(), selected, theme::PANEL)
                        .key(index::hit_key(key))
                        .role("option")
                        .focus_selected(selected)
                        .press_on_return()
                        .items_center()
                        .px(8.)
                        .children(selected.then(ui::selection_edge))
                        .on_press_tx(move |s, tx| index::jump(s, offset, tx))
                        .label(format!("{tag} · {excerpt}"))
                        .min_h(h)
                        .w_full()
                        .min_w(0.)
                        .gap(8.)
                        .py(6.)
                        .child(
                            text(tag)
                                .w(if mode == "prompts" { 24. } else { 46. })
                                .font(type_scale::metadata())
                                .color(color(if selected { theme::LINK } else { theme::MUTED })),
                        )
                        .child(
                            text(&excerpt)
                                .spans(spans)
                                .font(type_scale::body())
                                .color(color(theme::TEXT))
                                .grow(1.)
                                .min_w(0.)
                                .wrap_anywhere()
                                .max_lines(3),
                        ),
                );
            } else {
                let result = outputs
                    .get(e.call.as_str())
                    .copied()
                    .or_else(|| idx.outputs.get(&e.call).and_then(Option::as_ref));
                let expanded = c.expanded.contains(&(e.offset, e.index));
                items = items.child(view::activity(e, result, expanded, touch));
                if expanded && !e.call.is_empty() && result.is_none() && !s.demo {
                    items = items.child(ui::label(if idx.outputs.contains_key(&e.call) {
                        "No recorded result available"
                    } else {
                        "Looking up result…"
                    }));
                }
            }
        }
        if let Some(error) = &idx.error {
            items = items.child(ui::label(error).wrap()).child(line(
                "chat-index-retry",
                "Retry",
                h,
                |s, tx| {
                    if let Some(c) = &mut s.chat {
                        c.reset_index(tx)
                    }
                },
            ));
        } else if idx.paused {
            items = items.child(line(
                "chat-index-more",
                "Search earlier messages",
                h,
                |s, tx| {
                    if let Some(c) = &mut s.chat {
                        c.index.hits.clear();
                        c.index.cursor = None;
                        c.index.outputs.clear();
                        c.index.paused = false;
                        c.index.due = Some(Instant::now());
                        tx.scroll_to_y("chat-index", 0.);
                        tx.wake_after(Duration::ZERO);
                    }
                },
            ));
        } else if !s.demo && (idx.pending.is_some() || idx.due.is_some()) {
            items =
                items.child(
                    row().h(24.).center().label("Searching").child(
                        controls::activity_ring(14., color(theme::MUTED), None).a11y_hidden(),
                    ),
                );
        } else if hits.is_empty() {
            items = items.child(ui::label(match mode {
                "changes" => "No recorded edits",
                "agents" => "No recorded subagent calls",
                "prompts" => "No prompts recorded",
                _ => "No matches",
            }));
        }
    }
    let list = if c.search {
        col().role("listbox").label("Conversation results")
    } else {
        col()
    };
    list.key("chat-index")
        .min_w(0.)
        .min_h(0.)
        .grow(1.)
        .w_full()
        .items_center()
        .focusable(true)
        .scroll(ScrollSpec::default())
        .on_key(|s: &mut State, event, tx| {
            if event.key == rune::Key::Escape {
                back(s, tx)
            } else {
                controls::scroll_key("chat-index", event, tx)
            }
        })
        .child(items)
}

// Keep enough context to recognize a result, while leaving room for the
// match on a narrow cover screen. The server may have matched the tool title.
fn search_excerpt(e: &Entry, needle: &str) -> (String, Option<std::ops::Range<usize>>) {
    let mut excerpt = preview(e);
    if needle.is_empty() {
        return (excerpt, None);
    }
    if e.title.to_lowercase().contains(needle) {
        excerpt = format!("{} · {excerpt}", e.title);
    }
    let Some(range) = match_range(&excerpt, needle) else {
        return (excerpt, None);
    };
    let Some((start, _)) = excerpt[..range.start].char_indices().rev().nth(19) else {
        return (excerpt, Some(range));
    };
    let start = excerpt[..start].trim_end().len();
    if start == 0 {
        return (excerpt, Some(range));
    }
    let prefix = "…";
    let shift = |i| i - start + prefix.len();
    (
        format!("{prefix}{}", &excerpt[start..]),
        Some(shift(range.start)..shift(range.end)),
    )
}

// Rune spans refer to source bytes. Lowercase can change a character's
// byte length or expand a single character into several code points.
fn match_range(text: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    let start = text.to_lowercase().find(needle)?;
    let end = start + needle.len();
    if text.is_ascii() {
        return Some(start..end);
    }
    let mut folded = 0;
    let mut first = None;
    for (i, ch) in text.char_indices() {
        folded += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        if folded > start {
            first.get_or_insert(i);
        }
        if folded >= end {
            return Some(first?..i + ch.len_utf8());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folded_matches_refer_to_original_utf8_bytes() {
        for (text, query, expected) in [
            ("İstanbul test", "test", "test"),
            ("Kelvin", "kelvin", "Kelvin"),
            ("hello İ", "i", "İ"),
            ("👋 Café", "café", "Café"),
        ] {
            assert_eq!(&text[match_range(text, query).unwrap()], expected);
        }
    }
}
