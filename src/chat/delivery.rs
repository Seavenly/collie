//! A Rex receipt confirms only that bytes reached the terminal. A matching
//! user record is the provider's acknowledgement. Never resend automatically.
use super::*;
use collie_protocol::chat::Kind;

pub(super) struct Outgoing {
    pub text: String,
    pub images: Vec<Attachment>,
    pub offset: u64,
    pub delivered: bool,
    pub sent_at: Instant,
}

pub(crate) fn sent(s: &mut State, target: &Target, text: &str, tx: &mut Tx) {
    if !visible(s) {
        return;
    }
    if let Some(c) = s
        .chat
        .as_mut()
        .filter(|c| !c.archive && c.target.as_ref() == Some(target))
    {
        c.outbox.push(Outgoing {
            text: text.to_owned(),
            images: s.compact_images.get(target).cloned().unwrap_or_default(),
            offset: c.source_end,
            delivered: false,
            sent_at: Instant::now(),
        });
        if c.outbox.len() > 8 {
            c.outbox.remove(0);
        }
        c.due = Some(Instant::now());
        c.panel = Panel::None;
        c.search = false;
        c.index = Default::default();
        latest(s, tx);
    }
}

pub(crate) fn receipt(s: &mut State, target: &Target, text: &str, ok: bool) {
    if let Some(c) = s
        .chat
        .as_mut()
        .filter(|c| !c.archive && c.target.as_ref() == Some(target))
        && let Some(i) = c.outbox.iter().position(|m| m.text == text && !m.delivered)
    {
        if ok {
            c.outbox[i].delivered = true;
        } else {
            c.outbox.remove(i);
        }
    }
}
impl Chat {
    pub(super) fn acknowledge(&mut self, page: &Page) {
        for e in &page.entries {
            if e.kind == Kind::User
                && let Some(i) = self.outbox.iter().position(|m| {
                    e.offset >= m.offset && m.text.trim().replace("\r\n", "\n") == e.text.trim()
                })
            {
                let sent = self.outbox.remove(i);
                let key = (e.offset, e.index);
                self.ack = Some(key);
                if !sent.images.is_empty() && e.images == 0 {
                    self.attached.push((key, sent.images));
                    // Evict whole messages so we never remove a partial suffix.
                    while self.attached.len() > 1
                        && self
                            .attached
                            .iter()
                            .map(|(_, images)| images.len())
                            .sum::<usize>()
                            > 24
                    {
                        self.attached.remove(0);
                    }
                }
            }
        }
    }
}
