//! An opt-in lease exists only while the matching Chat is in the foreground.
//! A decision goes through the exact waiting hook, never a terminal shortcut.
use super::*;
use crate::{
    theme,
    ui::{self, color},
};
use rune::{El, col, row, text};

#[derive(Default)]
pub(super) struct Bridge {
    pending: Option<server_api::chat::Pending<Option<server_api::chat::Permission>>>,
    question: Option<String>,
    pub(super) posting: bool,
    due: Option<Instant>,
    pub prompt: Option<server_api::chat::Permission>,
    pub error: Option<String>,
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !ready(s) || !s.chat.as_ref().is_some_and(|c| c.visit.permissions) {
        return false;
    }
    let q = blocking(s)
        .filter(|q| q.kind == "approval" && q.agent.as_deref() == agent(s).map(|a| a.id.as_str()))
        .map(|q| q.id.clone());
    let c = s.chat.as_mut().unwrap();
    let b = &mut c.bridge;
    if b.question != q {
        *b = Bridge {
            question: q,
            ..Default::default()
        };
    }
    if let Some(rx) = &b.pending {
        let result = match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                tx.wake_after(Duration::from_millis(80));
                return false;
            }
            Err(_) => Err("Connection closed. Check Terminal.".into()),
            Ok(r) => r,
        };
        b.pending = None;
        let posting = std::mem::take(&mut b.posting);
        let prev = b.prompt.take();
        let old_error = b.error.take();
        match result {
            Ok(p) => {
                b.prompt = p;
                if posting {
                    c.panel = Panel::None;
                }
            }
            Err(e) => {
                b.error = Some(e);
            }
        }
        let delay = if b.question.is_some() {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(3)
        };
        tx.wake_after(delay);
        b.due = Some(Instant::now() + delay);
        return posting || b.prompt != prev || b.error != old_error;
    }
    if b.due.is_none_or(|d| Instant::now() >= d) {
        b.pending = s.server_worker.as_ref().and_then(|w| {
            w.chat_permission(&c.owner, b.question.as_deref(), "watch")
                .ok()
        });
        tx.wake_after(Duration::from_millis(90));
    }
    false
}

fn answer(s: &mut State, tx: &mut Tx, expected: &server_api::chat::Permission, action: &'static str) {
    if !ready(s) || blocking(s).is_none_or(|q| q.id != expected.question || q.kind != "approval") {
        return;
    }
    let c = s.chat.as_mut().unwrap();
    let b = &mut c.bridge;
    if b.posting || !c.visit.permissions || b.prompt.as_ref() != Some(expected) {
        return;
    }
    b.pending = s.server_worker.as_ref().and_then(|w| {
        w.chat_permission(&c.owner, Some(&expected.question), action)
            .ok()
    });
    b.posting = b.pending.is_some();
    tx.wake_after(Duration::from_millis(70));
    if action == "terminal" {
        toggle(s, tx);
    }
}

pub(super) fn card(c: &Chat, q: &server_api::Question, h: f32) -> Option<El> {
    let p = c.bridge.prompt.as_ref().filter(|p| p.question == q.id)?;
    let mut actions = row().w_full().flex_wrap().gap(5.);
    for (caption, action) in [
        ("Allow once", "allow"),
        ("Deny", "deny"),
        ("Use Terminal", "terminal"),
    ] {
        let expected = p.clone();
        let key = format!("chat-permission-{action}");
        let respond = move |s: &mut State, tx: &mut Tx| answer(s, tx, &expected, action);
        let button = match action {
            "allow" => ui::primary_button(&key, caption, respond),
            _ => ui::controls::secondary_button(&key, caption, h >= 44., respond),
        };
        actions = actions.child(button.h(h).disabled(c.bridge.posting));
    }
    Some(
        col()
            .w_full()
            .min_w(0.)
            .gap(10.)
            .child(ui::label(format!("Allow {} for this request?", p.tool)).wrap())
            .child(
                text(&p.input)
                    .font(ui::mono())
                    .wrap_anywhere()
                    .selectable(true)
                    .color(color(theme::TEXT)),
            )
            .child(actions),
    )
}
