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
    List,
    Run,
    Other,
}

impl Operation {
    fn of(e: &Entry) -> Self {
        // These are the normalized names from transcript/chat/parse.rs.
        match (e.kind, e.title.as_str()) {
            (Kind::Tool, "Read") => Self::Read,
            (Kind::Tool, "List") => Self::List,
            (Kind::Tool, "Grep" | "Glob" | "Search") => Self::Search,
            (Kind::Tool, "Run") => Self::Run,
            _ => Self::Other,
        }
    }

    fn icon(self) -> ActionIcon {
        match self {
            Self::Read => ActionIcon::Document,
            Self::Search => ActionIcon::Search,
            Self::Run => ActionIcon::Terminal,
            Self::List => ActionIcon::List,
            Self::Other => ActionIcon::Wrench,
        }
    }

    fn count(self, n: usize) -> String {
        let (one, many) = match self {
            Self::Read => ("read", "reads"),
            Self::Search => ("search", "searches"),
            Self::List => ("listing", "listings"),
            Self::Run => ("command", "commands"),
            Self::Other => ("tool call", "tool calls"),
        };
        format!("{n} {}", if n == 1 { one } else { many })
    }
}

fn summary(batch: &[&Entry]) -> String {
    let recorded = batch.iter().any(|e| e.recorded);
    let mut counts = Vec::with_capacity(5);
    for e in batch {
        let op = Operation::of(e);
        if let Some((_, n)) = counts.iter_mut().find(|(kind, _)| *kind == op) {
            *n += 1;
        } else {
            counts.push((op, 1));
        }
    }
    // Show observed operations first. Their execution IDs do not identify
    // parent calls, so report generic calls separately instead of pairing them.
    if recorded {
        counts.sort_by_key(|(op, _)| *op == Operation::Other);
    }
    match counts.as_slice() {
        [(op, n)] => op.count(*n),
        [(a, n), (b, m)] if *a != Operation::Other && *b != Operation::Other => {
            format!("{} · {}", a.count(*n), b.count(*m))
        }
        _ if recorded => counts
            .iter()
            .map(|(op, n)| op.count(*n))
            .collect::<Vec<_>>()
            .join(" · "),
        _ => Operation::Other.count(batch.len()),
    }
}

fn disclosure(open: bool) -> El {
    text(if open { "▾" } else { "▸" })
        .font(type_scale::control())
        .color(color(theme::MUTED))
        .a11y_hidden()
}

pub(super) fn group(batch: &[&Entry], open: bool, touch: bool) -> El {
    let title = summary(batch);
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
    .child(controls::action_icon(ActionIcon::Layers, color(theme::MUTED)))
    .child(
        text(title)
            .font(type_scale::control())
            .color(color(theme::MUTED))
            .truncate()
            .grow(1.)
            .min_w(0.),
    )
}

#[derive(Default)]
pub(super) struct Detail {
    key: Option<(u64, u32)>,
    pending: Option<server_api::chat::Pending<String>>,
    full: Option<String>,
    page: usize,
    failed: bool,
}

impl Detail {
    pub(super) fn poll(&mut self, tx: &mut Tx) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                tx.wake_after(Duration::from_millis(75));
                return false;
            }
            Ok(Ok(body)) => self.full = Some(body),
            _ => self.failed = true,
        }
        self.pending = None;
        true
    }
}

// Bound both layout work and the size of an individual unbroken line.
fn pages(mut body: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    while !body.is_empty() {
        let max = body.floor_char_boundary(body.len().min(12 * 1024));
        let cut = body[..max]
            .match_indices('\n')
            .nth(119)
            .map_or(max, |(i, _)| i + 1);
        let (part, rest) = body.split_at(cut);
        parts.push(part);
        body = rest;
    }
    parts
}

fn load_detail(s: &mut State, key: (u64, u32), tx: &mut Tx) {
    let Some(c) = s.chat.as_mut() else { return };
    if c.detail.key == Some(key) && (c.detail.pending.is_some() || c.detail.full.is_some()) {
        return;
    }
    let pending = s.server_worker.as_ref().and_then(|w|
        w.chat_detail(&c.owner, &c.generation, key.0, key.1).ok());
    c.detail = Detail {
        key: Some(key),
        failed: pending.is_none(),
        pending,
        ..Default::default()
    };
    tx.wake_after(Duration::from_millis(60));
}

fn page(c: &Chat, e: &Entry, touch: bool) -> (String, Option<El>, Option<El>) {
    let key = (e.offset, e.index);
    let state = (c.detail.key == Some(key)).then_some(&c.detail);
    let full = state.and_then(|d| d.full.as_deref());
    let body = full.unwrap_or(&e.text);
    let parts = pages(body);
    let current = state
        .map_or(0, |d| d.page)
        .min(parts.len().saturating_sub(1));
    let mut nav = rune::row()
        .key(format!("chat-detail/{}/{}/nav", key.0, key.1))
        .items_center()
        .gap(5.)
        .w_full()
        .flex_wrap();
    let more = full.is_none() && e.text.ends_with("\n… [truncated]");
    if !more && parts.len() <= 1 {
        return (body.to_owned(), None, None);
    }
    let mut footer = None;
    if parts.len() > 1 {
        for (dir, icon, enabled) in [
            ("Previous", ActionIcon::PreviousPage, current > 0),
            ("Next", ActionIcon::NextPage, current + 1 < parts.len()),
        ] {
            if dir == "Next" {
                nav = nav.child(ui::label(format!("{} / {}", current + 1, parts.len())));
            }
            let navigation = |suffix: &str| {
                controls::icon_button(
                    &format!("chat-detail/{}/{}/{dir}{suffix}", key.0, key.1),
                    &format!("{dir} section"),
                    icon,
                    touch,
                    move |s, tx| {
                        if let Some(c) = s.chat.as_mut() {
                            if c.detail.key != Some(key) {
                                c.detail = Detail {
                                    key: Some(key),
                                    ..Default::default()
                                };
                            }
                            c.detail.page = if dir == "Next" {
                                current + 1
                            } else {
                                current.saturating_sub(1)
                            };
                            tx.scroll_center_unless_visible_in_instant(
                                LOG,
                                format!("chat-detail/{}/{}/nav", key.0, key.1),
                            );
                        }
                    },
                )
                .disabled(!enabled)
            };
            nav = nav.child(navigation(""));
            if dir == "Next" && enabled {
                footer = Some(
                    rune::row()
                        .items_center()
                        .w_full()
                        .child(rune::el().grow(1.))
                        .child(ui::label(format!("{} / {}", current + 1, parts.len())))
                        .child(navigation("-bottom")),
                );
            }
        }
    }
    if more {
        let busy = state.is_some_and(|d| d.pending.is_some());
        let label = if busy {
            "Loading…"
        } else if state.is_some_and(|d| d.failed) {
            "Retry full detail"
        } else {
            "Load full detail"
        };
        nav = nav.child(
            chrome_button(
                &format!("chat-full/{}/{}", key.0, key.1),
                label,
                false,
                move |s, tx| {
                    load_detail(s, key, tx);
                },
            )
            .h(controls::target_size(touch, 30.))
            .disabled(busy),
        );
    }
    (
        parts.get(current).copied().unwrap_or("").to_owned(),
        Some(nav),
        footer,
    )
}

pub(super) fn card(c: &Chat, e: &Entry, result: Option<&Entry>, open: bool, touch: bool) -> El {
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
    let excerpt = result.filter(|entry| entry.preview).or_else(|| e.preview.then_some(e))
        .map(|entry| (entry.offset, entry.index));
    let action = chrome_button(
        &format!("chat-tool/{}/{}", key.0, key.1),
        "",
        false,
        move |s, tx| {
            tx.wake_after(Duration::ZERO);
            if let Some(c) = &mut s.chat
                && !c.expanded.remove(&key)
            {
                c.expanded.insert(key);
                if let Some(output) = excerpt {
                    load_detail(s, output, tx);
                }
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
    .child(controls::action_icon(icon, color(accent)))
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
            .color(color(theme::MUTED))
            .truncate()
            .grow(1.)
            .min_w(0.),
    );
    let mut card = col()
        .key(format!("chat-activity/{}/{}", key.0, key.1))
        .w_full()
        .min_w(0.)
        .child(action);
    if open {
        let mut detail = col().radius(5.).fill(color(theme::FIELD)).px(10.).py(8.).gap(4.).min_w(0.).w_full();
        if name != e.title && !e.title.is_empty() {
            detail = detail.child(ui::label(&e.title).key(format!("chat-title/{}/{}", key.0, key.1)).wrap());
        }
        for entry in std::iter::once(e).chain(result) {
            if entry.kind == Kind::Result {
                detail = detail.child(
                    text("Output")
                        .key(format!("chat-output/{}/{}", key.0, key.1))
                        .font(type_scale::section())
                        .color(color(accent)),
                )
            }
            let (body, nav, footer) = page(c, entry, touch);
            if let Some(nav) = nav {
                detail = detail.child(nav);
            }
            let mut section = col()
                .w_full()
                .min_w(0.)
                .key(format!("chat-detail/{}/{}/body", entry.offset, entry.index));
            if entry.kind == Kind::Patch {
                for line in body.lines() {
                    let role = if line.starts_with('+') {
                        theme::ANSI_BRIGHT_GREEN
                    } else if line.starts_with('-') {
                        theme::ERROR_TEXT
                    } else {
                        theme::TEXT
                    };
                    section = section.child(
                        text(line)
                            .font(ui::mono())
                            .wrap()
                            .selectable(true)
                            .color(color(role)),
                    );
                }
            } else {
                section = section.child(
                    text(&body)
                        .font(ui::mono())
                        .wrap()
                        .selectable(true)
                        .color(color(theme::TEXT)),
                );
            }
            detail = detail.child(section).children(footer);
        }
        card = card.child(detail.selection_group(true));
    }
    card
}

#[cfg(test)]
mod tests {
    use super::pages;

    #[test]
    fn large_tool_pages_preserve_every_character() {
        let input = format!("{}{}", "+change\n".repeat(245), "日".repeat(20000));
        let parts = pages(&input);
        assert!(parts.len() > 3);
        assert!(
            parts
                .iter()
                .all(|p| p.len() <= 12 * 1024 && p.lines().count() <= 120)
        );
        assert_eq!(parts.concat(), input);
    }
}
