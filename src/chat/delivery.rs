//! A Rex receipt confirms only that bytes reached the terminal. A matching
//! user record is the provider's acknowledgement. Never resend automatically.
use super::*;
use collie_protocol::chat::Kind;

pub(super) struct Outgoing {
    pub text: String,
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
        if let Some(images) = s.compact_images.get(target) {
            for image in images {
                c.attached.retain(|a| a.path != image.path);
                c.attached.push(image.clone());
            }
            c.attached.drain(..c.attached.len().saturating_sub(24));
        }
        c.outbox.push(Outgoing {
            text: text.to_owned(),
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
                self.outbox.remove(i);
                self.ack = Some((e.offset, e.index));
            }
        }
    }
}
