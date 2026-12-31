//! A Rex receipt confirms only that bytes reached the terminal. A matching
//! user record is the provider's acknowledgement. Never resend automatically.
use super::*;
use collie_protocol::chat::Kind;
use tokio::sync::oneshot;

const CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Outgoing {
    pub text: String,
    pub images: Vec<Attachment>,
    pub offset: u64,
    pub delivered: bool,
    pub sent_at: Instant,
    reply_to: Option<String>,
    confirmation: oneshot::Sender<bool>,
}

pub(crate) fn sent(s: &mut State, target: &Target, text: &str, tx: &mut Tx) -> Option<oneshot::Receiver<bool>> {
    if !visible(s) {
        return None;
    }
    let open_question = blocking(s).filter(|q| q.asynchronous).map(|q| q.id.clone());
    if let Some(c) = s
        .chat
        .as_mut()
        .filter(|c| !c.archive && c.target.as_ref() == Some(target))
    {
        let reply_to = if c.panel == Panel::Request {
            c.reply_to.take().filter(|id| Some(id) == open_question.as_ref())
        } else {
            None
        };
        let (confirmation, pending) = oneshot::channel();
        c.outbox.push(Outgoing {
            confirmation,
            reply_to,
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
        return Some(pending);
    }
    None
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
            if c.launching {
                c.first_delivery.get_or_insert_with(Instant::now);
            }
        } else {
            c.outbox.remove(i);
        }
    }
}
// Losing the visit, replacing the transcript or timing out drops the sender.
// The composer then keeps the unconfirmed draft and offers a manual retry.
pub(crate) fn expire(s: &mut State) {
    if let Some(chat) = &mut s.chat {
        chat.outbox.retain(|m| m.sent_at.elapsed() < CONFIRMATION_TIMEOUT);
    }
}

impl Outgoing {
    fn matches_prompt(&self, entry: &Entry) -> bool {
        if entry.offset < self.offset {
            return false;
        }
        if self.text.trim().replace("\r\n", "\n") == entry.text.trim() {
            return true;
        }
        matches!(self.images.as_slice(), [image] if image.path.ends_with(".png"))
            && attachments::without_uploads(&self.text, &self.images).is_empty()
            && attachments::codex_image_only(entry)
    }
}

impl Chat {
    pub(super) fn acknowledge(&mut self, page: &Page) {
        for e in &page.entries {
            if e.kind == Kind::User
                && let Some(i) = self.outbox.iter().position(|m| m.matches_prompt(e))
            {
                let sent = self.outbox.remove(i);
                let _ = sent.confirmation.send(true);
                if let Some(id) = sent.reply_to {
                    self.confirmed_replies.push(id);
                }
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

#[test]
fn first_claude_record_acknowledges_the_pending_send() {
    let mut chat = Chat::default();
    let mut empty = super::tests::page(0, 0);
    empty.generation = PENDING_GENERATION.into();
    chat.merge(empty);
    let (confirmation, mut pending) = oneshot::channel();
    chat.outbox.push(Outgoing {
        confirmation,
        text: "0".into(),
        images: Vec::new(),
        offset: 0,
        delivered: true,
        sent_at: Instant::now(),
        reply_to: None,
    });
    chat.merge(super::tests::page(0, 1));
    assert_eq!(pending.try_recv(), Ok(true));
    assert_eq!(chat.ack, Some((0, 0)));
    assert!(chat.outbox.is_empty());
}

#[test]
fn older_identical_prompt_cannot_confirm_a_send_that_times_out() {
    let mut state = crate::init();
    let chat = state.chat.insert(Chat::default());
    chat.merge(super::tests::page(0, 1));
    let (confirmation, mut pending) = oneshot::channel();
    chat.outbox.push(Outgoing {
        confirmation,
        text: "0".into(),
        images: Vec::new(),
        offset: chat.source_end,
        delivered: true,
        sent_at: Instant::now() - CONFIRMATION_TIMEOUT,
        reply_to: None,
    });
    chat.acknowledge(&super::tests::page(0, 1));
    assert_eq!(pending.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    expire(&mut state);
    assert!(state.chat.unwrap().outbox.is_empty());
    assert_eq!(pending.try_recv(), Err(oneshot::error::TryRecvError::Closed));
}

#[test]
fn codex_embedded_upload_confirms_the_image_only_draft() {
    let mut chat = Chat::default();
    let path = "/tmp/clipboard-images/collie-image-0123456789abcdef0123456789abcdef.png";
    let (confirmation, mut pending) = oneshot::channel();
    chat.outbox.push(Outgoing {
        confirmation,
        text: path.into(),
        images: vec![Attachment { path: path.into(), pixels: None }],
        offset: 0,
        delivered: true,
        sent_at: Instant::now(),
        reply_to: None,
    });
    let mut page = super::tests::page(0, 1);
    page.entries[0].images = 1;
    page.entries[0].text = "<image name=[Image #1] path=\"/tmp/codex-clipboard-test.png\">\n[Image attachment]\n</image>\n[Image #1]".into();
    let mut other = super::tests::page(0, 1);
    other.entries[0].images = 1;
    other.entries[0].text = format!("{} Different prompt", page.entries[0].text);
    chat.acknowledge(&other);
    other.entries[0].text = "[Image attachment]".into();
    chat.acknowledge(&other);
    other.entries[0].text = page.entries[0].text.clone();
    other.entries[0].images = 0;
    chat.acknowledge(&other);
    assert_eq!(pending.try_recv(), Err(oneshot::error::TryRecvError::Empty));

    chat.outbox[0].text = format!("Check this {path}");
    chat.acknowledge(&page);
    assert_eq!(pending.try_recv(), Err(oneshot::error::TryRecvError::Empty));

    chat.outbox[0].text = path.into();
    chat.merge(page);
    assert_eq!(chat.entries.len() + chat.outbox.len(), 1);
    assert_eq!(pending.try_recv(), Ok(true));
    assert!(chat.attached.is_empty());
}
