//! Describe recorded calls only. Never infer intent or success from a command body.
use super::*;
use crate::{
    theme,
    ui::{
        self, chrome_button, color,
        controls::{self, ActionIcon},
        type_scale,
    },
};
use collie_protocol::chat::Kind;
use rune::{El, col, text};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Read,
    Search,
    Run,
    Other,
}

impl Operation {
    fn of(e: &Entry) -> Self {
        // These are the normalized names from transcript/chat/parse.rs.
        match (e.kind, e.title.as_str()) {
            (Kind::Tool, "Read") => Self::Read,
            (Kind::Tool, "Grep" | "Glob") => Self::Search,
            (Kind::Tool, "Run") => Self::Run,
            _ => Self::Other,
        }
    }

    fn icon(self) -> ActionIcon {
        match self {
            Self::Read => ActionIcon::Document,
            Self::Search => ActionIcon::Search,
            Self::Run => ActionIcon::Terminal,
            Self::Other => ActionIcon::List,
        }
    }

    fn count(self, n: usize) -> String {
        let (one, many) = match self {
            Self::Read => ("read", "reads"),
            Self::Search => ("search", "searches"),
            Self::Run => ("command", "commands"),
            Self::Other => ("tool call", "tool calls"),
        };
        format!("{n} {}", if n == 1 { one } else { many })
    }
}

fn summary(batch: &[&Entry]) -> (ActionIcon, String) {
    let mut counts = Vec::with_capacity(4);
    for e in batch {
        let op = Operation::of(e);
        if let Some((_, n)) = counts.iter_mut().find(|(kind, _)| *kind == op) {
            *n += 1;
        } else {
            counts.push((op, 1));
        }
    }
    match counts.as_slice() {
        [(op, n)] => (op.icon(), op.count(*n)),
        [(a, n), (b, m)] if *a != Operation::Other && *b != Operation::Other => (
            ActionIcon::List,
            format!("{} · {}", a.count(*n), b.count(*m)),
        ),
        _ => (ActionIcon::List, Operation::Other.count(batch.len())),
    }
}

fn disclosure(open: bool) -> El {
    text(if open { "▾" } else { "▸" })
        .font(type_scale::control())
        .color(color(theme::MUTED))
        .a11y_hidden()
}

pub(super) fn group(batch: &[&Entry], open: bool, touch: bool) -> El {
    let (icon, title) = summary(batch);
    let key = (batch[0].offset, batch[0].index);
    let members: Vec<_> = if open {
        batch.iter().map(|e| (e.offset, e.index)).collect()
    } else {
        Vec::new()
    };
    chrome_button(
        &format!("chat-group/{}/{}", key.0, key.1),
        "",
        false,
        move |s, _| {
            if let Some(c) = &mut s.chat {
                if open {
                    for member in &members {
                        c.groups.remove(member);
                        c.expanded.remove(member);
                    }
                } else {
                    c.groups.insert(key);
                }
            }
        },
    )
    .expanded(open)
    .label(format!("{} {title}", if open { "Hide" } else { "Show" }))
    .w_full()
    .min_w(0.)
    .h(if touch { 44. } else { 30. })
    .gap(7.)
    .px(8.)
    .child(disclosure(open))
    .child(controls::action_icon(icon, color(theme::MUTED)))
    .child(
        text(title)
            .font(type_scale::control())
            .color(color(theme::MUTED))
            .truncate()
            .grow(1.)
            .min_w(0.),
    )
}

pub(super) fn card(e: &Entry, result: Option<&Entry>, open: bool, touch: bool) -> El {
    let key = (e.offset, e.index);
    let failed = e.failed || result.is_some_and(|r| r.failed);
    let accent = if failed {
        theme::ERROR_TEXT
    } else {
        theme::MUTED
    };
    let op = Operation::of(e);
    let summary = match op {
        Operation::Other if e.kind == Kind::Tool => "",
        _ => e
            .text
            .lines()
            .find(|line| !line.starts_with("*** Begin Patch"))
            .unwrap_or(""),
    };
    let name = match (e.kind, e.title.as_str()) {
        (Kind::Tool, "exec" | "functions.exec" | "") => "Tool call",
        _ => &e.title,
    };
    let title = if failed {
        format!("{name} failed")
    } else {
        name.to_owned()
    };
    let icon = match e.kind {
        Kind::Patch => ActionIcon::Edit,
        _ => op.icon(),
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
    .label(if summary.is_empty() {
        title.clone()
    } else {
        format!("{title} {summary}")
    })
    .expanded(open)
    .h(if touch { 44. } else { 30. })
    .w_full()
    .min_w(0.)
    .gap(7.)
    .px(8.)
    .child(disclosure(open))
    .child(controls::action_icon(
        icon,
        color(if failed {
            theme::ERROR_TEXT
        } else {
            theme::LINK
        }),
    ))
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
        if name != e.title && !e.title.is_empty() {
            detail = detail.child(ui::label(&e.title).wrap());
        }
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
