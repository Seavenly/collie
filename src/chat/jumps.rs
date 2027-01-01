//! Keep the two most recent reading destinations when a jump replaces the page.
//! Only offsets survive paging. Fetch a missing prompt on demand via the prompt index.
use super::*;
use crate::theme;
use crate::ui::{
    color,
    controls::{self, ActionIcon, icon_button},
};
use collie_protocol::chat::Kind;
use rune::El;

type Key = (u64, u32);

#[derive(Default)]
struct Destination {
    key: Option<Key>,
    hidden: bool,
}

#[derive(Default)]
pub(super) struct Jumps {
    prompt: Destination,
    answer: Destination,
    lookup: Option<(u64, server_api::chat::Pending)>,
    no_prompt: bool,
    below: bool,
}

impl Jumps {
    pub(super) fn cancel(&mut self) {
        self.lookup = None;
    }
    pub(super) fn observe(&mut self, page: &Page) {
        for e in &page.entries {
            let dest = match e.kind {
                Kind::User => &mut self.prompt,
                Kind::Assistant => &mut self.answer,
                _ => continue,
            };
            let key = (e.offset, e.index);
            // Claude can split one reply into multiple text blocks. Land on
            // the first block of the newest record, not its final paragraph.
            if dest.key.is_none_or(|old| old.0 < key.0) {
                *dest = Destination {
                    key: Some(key),
                    ..Default::default()
                };
            }
        }
    }
}

/// Which jump destinations `track` observes on this row.
pub(super) fn marks(c: &Chat, e: &Entry) -> (bool, bool) {
    let key = Some((e.offset, e.index));
    (key == c.jumps.prompt.key, key == c.jumps.answer.key)
}

pub(super) fn track(item: El, c: &Chat, e: &Entry) -> El {
    let key = Some((e.offset, e.index));
    let prompt = e.kind == Kind::User;
    if key != c.jumps.prompt.key && key != c.jumps.answer.key {
        return item;
    }
    item.on_drawn_layout_tx(move |s: &mut State, [_, y, _, height], tx| {
        let Some(c) = &mut s.chat else { return };
        let dest = if prompt {
            &mut c.jumps.prompt
        } else {
            &mut c.jumps.answer
        };
        if dest.key != key {
            return;
        }
        let y = y - c.viewport_top;
        let hidden = y < -2.
            || y >= c.viewport_height - 20.
            || (!prompt && y > 24. && y + height > c.viewport_height);
        if dest.hidden == hidden {
            tx.live_only();
        }
        dest.hidden = hidden;
    })
}

fn go(s: &mut State, prompt: bool, tx: &mut Tx) {
    let Some(c) = &mut s.chat else { return };
    c.jumps.lookup = None;
    let dest = if prompt {
        &c.jumps.prompt
    } else {
        &c.jumps.answer
    };
    // The index follows the tail. Pages loaded while scrolling back are
    // older, so their newest prompt is the last one; search only past them.
    let loaded = || prompt.then(|| {
        c.entries.iter().rev().find(|e| e.kind == Kind::User).map(|e| (e.offset, e.index))
    }).flatten();
    let Some((at, index)) = dest.key.or_else(loaded) else {
        let before = c.start;
        if prompt {
            lookup(s, before, tx);
        }
        return;
    };
    let margin = if prompt { 12 } else { 8 };
    if c.entries.iter().any(|e| (e.offset, e.index) == (at, index)) {
        // A row can move within the transcript without moving on screen
        // while following the tail. Resolve its current position at layout.
        c.restore = None;
        tx.scroll_key_to(format!("chat-message/{at}/{index}"), margin as f32);
    } else {
        c.restore = Some((at, -margin));
        jump(s, at, tx);
    }
}

fn lookup(s: &mut State, before: u64, tx: &mut Tx) {
    let Some(c) = &mut s.chat else { return };
    c.jumps.lookup = s
        .server_worker
        .as_ref()
        .and_then(|w| {
            w.chat_index(&c.owner, &c.generation, Some(before), "prompts", "")
                .ok()
        })
        .map(|rx| (before, rx));
    if c.jumps.lookup.is_none() {
        command_ui::navigation::set_feedback(s, "Reconnect to find your last message.".into(), tx);
    }
    tx.wake_after(Duration::from_millis(70));
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(c) = &mut s.chat else { return false };
    let Some((before, rx)) = &c.jumps.lookup else {
        return false;
    };
    let result = match rx.try_recv() {
        Err(TryRecvError::Empty) => {
            tx.wake_after(Duration::from_millis(70));
            return false;
        }
        Ok(Ok(page)) if page.generation == c.generation && page.start < *before => Some(page),
        _ => None,
    };
    c.jumps.lookup = None;
    if c.jumps.prompt.key.is_some() {
        return true;
    }
    if let Some(page) = result {
        c.jumps.observe(&page);
        if c.jumps.prompt.key.is_some() {
            go(s, true, tx);
        } else if page.start > 0 {
            lookup(s, page.start, tx);
        } else {
            c.jumps.no_prompt = true;
            command_ui::navigation::set_feedback(s, "No earlier message found.".into(), tx);
        }
    } else {
        command_ui::navigation::set_feedback(
            s,
            "Couldn’t load your last message. Try again.".into(),
            tx,
        );
    }
    true
}

// Leave room after the last line only when there are reading shortcuts.
// The spacer scrolls with the content and never shortens the viewport.
pub(super) fn list(list: El, c: &Chat, touch: bool) -> El {
    let (prompt, answer) = shortcuts(c);
    let list = if (prompt || answer) && !c.history {
        list.child(
            rune::el()
                .key("chat-end-inset")
                .h(controls::target_size(touch, 32.)),
        )
    } else {
        list
    };
    list.on_drawn_layout_tx(|s: &mut State, [_, y, _, height], tx| {
        let Some(c) = &mut s.chat else { return };
        let below = y + height > c.viewport_top + c.viewport_height + 60.;
        if c.jumps.below == below {
            tx.live_only();
        }
        c.jumps.below = below;
    })
}

fn shortcuts(c: &Chat) -> (bool, bool) {
    let hidden = |d: &Destination| {
        d.key
            .is_some_and(|(at, _)| d.hidden || at < c.start || at >= c.end)
    };
    let prompt = hidden(&c.jumps.prompt)
        || (c.jumps.prompt.key.is_none()
            && c.start > 0
            && !c.history
            && !c.jumps.no_prompt
            && c.validated);
    let answer = hidden(&c.jumps.answer);
    (prompt, answer)
}

pub(super) fn buttons(c: &Chat, touch: bool) -> Option<El> {
    let (prompt, answer) = shortcuts(c);
    let bottom = c.away || c.history || c.jumps.below;
    if !(prompt || answer || bottom) {
        return None;
    }
    let size = controls::target_size(touch, 32.);
    let round = |b: El| b.size(size, size).radius(size / 2.);
    let mut bar = view::floating_row(size)
        .key("chat-jumps")
        .pin(None, None, Some(10.), Some(8.));
    if prompt {
        let icon = if c.jumps.lookup.is_some() {
            ActionIcon::Refreshing
        } else {
            ActionIcon::Person
        };
        bar = bar.child(round(icon_button(
            "chat-last-prompt",
            "Your last message",
            icon,
            touch,
            |s, tx| go(s, true, tx),
        )));
    }
    if answer {
        bar = bar.child(round(icon_button(
            "chat-last-answer",
            "Start of latest response",
            ActionIcon::ResponseStart,
            touch,
            |s, tx| go(s, false, tx),
        )));
    }
    if bottom {
        let caption = if c.unread > 0 {
            format!("Latest · {} new", c.unread)
        } else {
            "Latest".into()
        };
        let mut b = round(icon_button(
            "chat-latest",
            &caption,
            ActionIcon::Latest,
            touch,
            latest,
        ));
        if c.unread > 0 {
            b = b.child(
                rune::el()
                    .pin(None, Some(4.), Some(3.), None)
                    .size(5., 5.)
                    .radius(2.5)
                    .fill(color(theme::LINK)),
            );
        }
        bar = bar.child(b);
    }
    Some(bar)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::tests::page;

    #[test]
    fn latest_reply_starts_at_first_text_block_and_skips_commentary() {
        let mut chat = Chat::default();
        let mut turn = page(10, 15);
        turn.entries[1].kind = Kind::Assistant;
        turn.entries[2].kind = Kind::Assistant;
        turn.entries[3].kind = Kind::Assistant;
        turn.entries[3].offset = 12;
        turn.entries[3].index = 1;
        turn.entries[4].kind = Kind::Progress;
        chat.merge(turn);
        assert_eq!(chat.jumps.prompt.key, Some((10, 0)));
        assert_eq!(chat.jumps.answer.key, Some((12, 0)));

        chat.request = ReadPage::Earlier;
        chat.merge(page(0, 10));
        assert_eq!(chat.jumps.prompt.key, Some((10, 0)));
        assert_eq!(chat.jumps.answer.key, Some((12, 0)));

        let mut replacement = page(0, 1);
        replacement.generation = "replaced".into();
        chat.request = ReadPage::Latest;
        chat.merge(replacement);
        assert_eq!(chat.jumps.prompt.key, Some((0, 0)));
        assert_eq!(chat.jumps.answer.key, None);
    }
}
