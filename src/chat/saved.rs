//! Saved messages keep only coordinates in preferences. Resolve visible
//! excerpts one page at a time, without replacing the reader's live window.
use super::*;
use crate::{
    theme,
    ui::{self, color, controls, type_scale},
};
use rune::{El, row, text};
use std::collections::HashMap;

type Mark = (u64, u32);

#[derive(Default)]
pub(super) struct Saved {
    visible: HashSet<Mark>,
    pub(super) excerpts: HashMap<Mark, String>,
    pending: Option<(Mark, hq::chat::Pending)>,
    unavailable: HashSet<Mark>,
}

fn excerpt(c: &Chat, entry: &Entry) -> String {
    let (text, images) = if entry.kind == collie_protocol::chat::Kind::User {
        let (text, sent) = attachments::display(c, &entry.text);
        (
            text.split_whitespace().collect::<Vec<_>>().join(" "),
            sent.len().max(entry.images.into()),
        )
    } else {
        (panels::preview(entry), entry.images.into())
    };
    if text.is_empty() {
        return match images {
            0 => index::label(entry.kind).into(),
            1 => "Image".into(),
            n => format!("{n} images"),
        };
    }
    text.chars().take(240).collect()
}

pub(super) fn poll(c: &mut Chat, worker: Option<&hq::Worker>, tx: &mut Tx) -> bool {
    if c.generation.is_empty() {
        return false;
    }
    if let Some((key, rx)) = c.index.saved.pending.take() {
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                c.index.saved.pending = Some((key, rx));
                tx.wake_after(Duration::from_millis(80));
                return false;
            }
            Ok(Ok(page)) if page.generation == c.generation => {
                for e in &page.entries {
                    let mark = (e.offset, e.index);
                    if c.visit.marks.contains(&mark) {
                        let title = excerpt(c, e);
                        c.index.saved.excerpts.insert(mark, title);
                    }
                }
            }
            _ => {}
        }
        if !c.index.saved.excerpts.contains_key(&key) {
            c.index.saved.unavailable.insert(key);
        }
        tx.wake_after(Duration::ZERO);
        return true;
    }
    let saved = &c.index.saved;
    let Some(&key) = c
        .visit
        .marks
        .iter()
        .filter(|m| {
            saved.visible.contains(*m)
                && !saved.excerpts.contains_key(*m)
                && !saved.unavailable.contains(*m)
                && !c.entries.iter().any(|e| (e.offset, e.index) == **m)
        })
        .min()
    else {
        return false;
    };
    let Some(worker) = worker else { return false };
    match worker.chat_page(&c.owner, Some((&c.generation, key.0, false))) {
        Ok(rx) => {
            c.index.saved.pending = Some((key, rx));
            tx.wake_after(Duration::from_millis(80));
        }
        Err(_) => {
            c.index.saved.unavailable.insert(key);
            tx.wake_after(Duration::ZERO);
        }
    }
    true
}

pub(super) fn rows(c: &Chat, mut items: El, touch: bool) -> El {
    if c.visit.marks.is_empty() {
        let hint = if touch {
            "Hold a message and choose Save to find it here."
        } else {
            "Right-click a message and choose Save to find it here."
        };
        return items.child(ui::label(hint).wrap());
    }
    for (n, &key) in c.visit.marks.iter().enumerate().rev() {
        let title = c
            .entries
            .iter()
            .find(|e| (e.offset, e.index) == key)
            .map(|e| excerpt(c, e))
            .or_else(|| c.index.saved.excerpts.get(&key).cloned())
            .unwrap_or_else(|| format!("Saved message {}", n + 1));
        let (offset, index) = key;
        let entry = controls::list_item(row(), false, theme::PANEL)
            .key(format!("chat-saved/{offset}/{index}"))
            .role("button")
            .label(&title)
            .press_on_return()
            .w(0.)
            .grow(1.)
            .min_w(0.)
            .min_h(controls::target_size(touch, 32.))
            .items_center()
            .px(8.)
            .py(6.)
            .on_visible(move |s: &mut State, shown, tx| {
                let Some(c) = s.chat.as_mut().filter(|c| c.panel == Panel::Saved) else {
                    return;
                };
                if shown {
                    c.index.saved.visible.insert(key);
                    tx.wake_after(Duration::ZERO);
                } else {
                    c.index.saved.visible.remove(&key);
                }
            })
            .on_press_tx(move |s, tx| index::jump(s, offset, tx))
            .child(
                text(&title)
                    .font(type_scale::body())
                    .color(color(theme::TEXT))
                    .min_w(0.)
                    .grow(1.)
                    .wrap_anywhere()
                    .max_lines(2)
                    .help_when_truncated(&title),
            );
        let remove = controls::icon_button(
            &format!("chat-unsave/{offset}/{index}"),
            "Remove from saved messages",
            controls::ActionIcon::Bookmark,
            touch,
            move |s, tx| {
                if s.chat
                    .as_ref()
                    .is_some_and(|c| c.visit.marks.contains(&key))
                {
                    index::mark(s, key, tx);
                }
            },
        )
        .label(format!("Unsave {title}"));
        items = items.child(
            row()
                .w_full()
                .min_w(0.)
                .items_center()
                .child(entry)
                .child(remove),
        );
    }
    items
}
