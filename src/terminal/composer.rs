use std::{collections::HashMap, time::Duration};

use collie::{backend::Target, worker::TerminalInput};
use rune::{Key, TextEdit, Tx};
use tokio::sync::oneshot;

use crate::{
    State,
    command_ui::{CommandView, navigation},
};

pub(crate) mod completion;
pub(crate) mod retry;

pub(crate) struct Submission {
    review: bool,
    target: Target,
    text: String,
    draft_edited: bool,
    receipt: oneshot::Receiver<bool>,
    confirmation: Option<oneshot::Receiver<bool>>,
    trail: Option<crate::chat::trail_actions::Action>,
}

pub(crate) const RETRY_HELP: &str =
    "Send unconfirmed. Draft kept. Check the terminal before retrying.";

pub(crate) fn drafts_mut(s: &mut State, review: bool) -> &mut HashMap<Target, TextEdit> {
    if review {
        &mut s.compact_review_drafts
    } else {
        &mut s.compact_drafts
    }
}

pub(crate) fn attaching(s: &State, target: &Target) -> bool {
    super::file_upload::pending_for(s, target) || super::clipboard_image::pending_for(s, target)
}

pub(crate) fn sending(s: &State, review: bool, target: &Target) -> bool {
    s.compact_submissions
        .iter()
        .any(|send| send.review == review && &send.target == target)
}

pub(crate) fn retry_needed(s: &State, review: bool, target: &Target) -> bool {
    let handoff = if review {
        navigation::review_handoff_pending(s)
    } else {
        navigation::command_handoff_pending(s)
    };
    !handoff && !sending(s, review, target) && s.command.terminal_draft_unconfirmed(review, target)
}

pub(crate) fn draft_changed(s: &mut State, review: bool, target: &Target) {
    if let Some(send) = s
        .compact_submissions
        .iter_mut()
        .find(|send| send.review == review && &send.target == target)
    {
        send.draft_edited = true;
    }
    CommandView::save_terminal_draft(s, review, target);
}

pub(crate) struct Destination {
    pub review: bool,
    pub target: Target,
    pub focus: &'static str,
    pub valid: Box<dyn Fn(&State, &Target) -> bool>,
}

fn payload(s: &State, review: bool, target: &Target, text: &str) -> String {
    let mut message = if !review && crate::chat::input_owner(s, target).is_some() {
        completion::retro_prompt(text).unwrap_or_else(|| text.to_owned())
    } else {
        text.to_owned()
    };
    for image in crate::chat::draft_images(s, review, target) {
        if !message.is_empty() && !message.ends_with(char::is_whitespace) {
            message.push(' ');
        }
        message.push_str(&super::clipboard_image::quote_path(&image.path));
    }
    message
}

pub(crate) fn submit(s: &mut State, dest: Destination, tx: &mut Tx) {
    let review = dest.review;
    let target = &dest.target;
    if s.retry_send.is_some() || !(dest.valid)(s, target) {
        return;
    }
    if attaching(s, target) || sending(s, review, target) {
        return;
    }
    let drafts = if review { &s.compact_review_drafts } else { &s.compact_drafts };
    let draft = drafts.get(target).map_or("", |d| d.text.as_str());
    if !review && crate::chat::visible(s) {
        if crate::chat::picking(s) { return; }
        if draft.trim() == "/model" && !crate::chat::launching(s) {
            if !retry_needed(s, false, target) {
                s.compact_drafts.get_mut(target).unwrap().clear();
                draft_changed(s, false, target);
                crate::chat::open_model(s, tx);
            }
            return;
        }
    }
    if collie::server_api::flock::command(draft).is_some() {
        let line = draft.to_owned();
        completion::intercept(s, tx, review, target, &line);
        return;
    }
    let text = payload(s, review, target, draft);
    if text.is_empty() {
        super::compact_key(s, review, Key::Enter.into(), tx);
        return;
    }
    if retry_needed(s, review, target) {
        retry::Retry::ask(s, dest, text, tx);
        return;
    }
    send_text(s, review, target, text, tx);
}

fn send_text(s: &mut State, review: bool, target: &Target, text: String, tx: &mut Tx) {
    let (reply, receipt) = oneshot::channel();
    if super::compact_input(s, review, tx, TerminalInput::Submit(text.clone(), reply)) {
        let trail = if !review && !retry_needed(s, review, target) {
            crate::chat::trail_actions::prepare(s, target, &text)
        } else { None };
        let confirmation = if review { None } else { crate::chat::sent(s, target, &text, tx) };
        CommandView::mark_terminal_draft_unconfirmed(s, review, target);
        s.compact_submissions.push(Submission {
            review,
            confirmation,
            trail,
            target: target.clone(),
            text,
            draft_edited: false,
            receipt,
        });
        tx.wake_after(Duration::from_millis(100));
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    crate::chat::expire(s);
    for mut submission in std::mem::take(&mut s.compact_submissions) {
        let mut result = submission.receipt.try_recv();
        if !matches!(result, Err(oneshot::error::TryRecvError::Empty)) {
            if result == Ok(true) && let Some(action) = submission.trail.take() {
                s.chat_trail_actions.push(action);
            }
            // Chat needs a matching user record after Rex accepts the input.
            // It can already be waiting if the transcript won the race.
            if let Some(confirmation) = submission.confirmation.take() {
                crate::chat::receipt(s, &submission.target, &submission.text, result == Ok(true));
                changed = true;
                submission.receipt = confirmation;
                result = submission.receipt.try_recv();
            }
        }
        match result {
            Err(oneshot::error::TryRecvError::Empty) => s.compact_submissions.push(submission),
            Ok(true) => {
                let drafts = if submission.review { &s.compact_review_drafts } else { &s.compact_drafts };
                if !submission.draft_edited
                    && let Some(draft) = drafts.get(&submission.target)
                    && !draft.is_composing()
                    && payload(s, submission.review, &submission.target, &draft.text) == submission.text
                {
                    drafts_mut(s, submission.review).get_mut(&submission.target).unwrap().clear();
                    if !submission.review { s.compact_images.remove(&submission.target); }
                    CommandView::save_terminal_draft(s, submission.review, &submission.target);
                }
                changed = true;
            }
            Ok(false) | Err(oneshot::error::TryRecvError::Closed) => {
                let active = match (submission.review, navigation::Layout::shown(s)) {
                    (true, navigation::Layout::Review) => {
                        s.review_agent_route().map(|route| &route.target)
                    }
                    (false, navigation::Layout::Command | navigation::Layout::Today) => {
                        s.snapshot.selected.as_ref()
                    }
                    _ => None,
                };
                if active == Some(&submission.target) {
                    let message = if submission.draft_edited {
                        "Previous send unconfirmed. Check the terminal."
                    } else {
                        RETRY_HELP
                    };
                    tx.announce(message, rune::LiveRegion::Polite);
                }
                changed = true;
            }
        }
    }
    // A discarded command closes its receipt without waking Rune.
    if !s.compact_submissions.is_empty() {
        tx.wake_after(Duration::from_millis(100));
    }
    crate::chat::trail_actions::poll(s, tx) || changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime, el};

    #[test]
    fn only_confirmed_sends_release_a_chat_action() {
        let mut runtime = Runtime::new(crate::init(), |_, _| el(), (390., 680.), Env::new(true, 1.));
        for confirmed in [false, true] {
            runtime.update(|s, tx| {
                let (reply, receipt) = oneshot::channel();
                s.compact_submissions.push(Submission {
                    confirmation: None,
                    review: false,
                    target: Target { session: "session:test".into(), block: "block:test".into() },
                    text: "Resume DEV-1".into(),
                    draft_edited: false,
                    receipt,
                    trail: Some(crate::chat::trail_actions::fixture()),
                });
                poll(s, tx);
                assert!(s.notice.is_empty());
                reply.send(confirmed).unwrap();
                poll(s, tx);
                // The disconnected fixture reports an error only if polled.
                assert_eq!(s.notice.contains("Connection lost"), confirmed);
            });
        }
    }

    #[test]
    fn image_only_payload_is_scoped_and_survives_a_failed_receipt() {
        let target = Target { session: "session:fixture".into(), block: "block:fixture".into() };
        let mut runtime = Runtime::new(crate::init(), |_, _| el(), (390., 680.), Env::new(true, 1.));
        runtime.update(|s, tx| {
            s.compact_drafts.entry(target.clone()).or_default();
            s.compact_images.insert(target.clone(), vec![crate::chat::Attachment {
                path: "/tmp/one file.png".into(), pixels: None,
            }]);
            assert_eq!(payload(s, true, &target, "Review"), "Review");
            assert_eq!(payload(s, false, &target, "See"), "See '/tmp/one file.png'");
            for ok in [false, true] {
                let text = payload(s, false, &target, "");
                assert_eq!(text, "'/tmp/one file.png'");
                let (reply, receipt) = oneshot::channel();
                s.compact_submissions.push(Submission {
                    confirmation: None,
                    trail: None,
                    review: false, target: target.clone(), text, draft_edited: false, receipt,
                });
                reply.send(ok).unwrap();
                assert!(poll(s, tx));
                assert_eq!(s.compact_images.contains_key(&target), !ok);
                assert!(s.compact_drafts[&target].text.is_empty());
            }
        });
    }

    #[test]
    fn switching_connections_before_chat_ack_restores_the_unconfirmed_draft() {
        let target = Target { session: "session:test".into(), block: "block:test".into() };
        let mut runtime = Runtime::new(crate::init(), |_, _| el(), (390., 680.), Env::new(true, 1.));
        runtime.update(|s, tx| {
            CommandView::restore_connection_state(s, "phone".into(), false);
            s.compact_drafts.insert(target.clone(), TextEdit::new("Please check this"));
            CommandView::mark_terminal_draft_unconfirmed(s, false, &target);
            let (rex, receipt) = oneshot::channel();
            let (provider, confirmation) = oneshot::channel();
            s.compact_submissions.push(Submission {
                confirmation: Some(confirmation),
                trail: None,
                review: false,
                target: target.clone(),
                text: "Please check this".into(),
                draft_edited: false,
                receipt,
            });
            rex.send(true).unwrap();
            poll(s, tx);
            assert!(sending(s, false, &target));
            assert_eq!(s.compact_drafts[&target].text, "Please check this");
            CommandView::restore_connection_state(s, "other".into(), false);
            assert!(!s.compact_drafts.contains_key(&target));
            assert!(provider.send(true).is_err());
            CommandView::restore_connection_state(s, "phone".into(), false);
            assert_eq!(s.compact_drafts[&target].text, "Please check this");
            assert!(retry_needed(s, false, &target));
        });
    }

    #[test]
    fn an_unconfirmed_send_keeps_the_draft_and_a_receipt_clears_only_the_original_text() {
        let target = Target {
            session: "session:fixture".into(),
            block: "block:fixture".into(),
        };
        let mut runtime = Runtime::new(
            crate::init(),
            |_, _| el(),
            (390.0, 680.0),
            Env::new(true, 1.0),
        );
        for (confirmation, current_text, expected) in [
            (None, "draft", "draft"),
            (Some(false), "draft", "draft"),
            (Some(true), "edited while sending", "edited while sending"),
            (Some(true), "draft", ""),
        ] {
            let (reply, receipt) = oneshot::channel();
            runtime.update(|s, tx| {
                drafts_mut(s, false).insert(target.clone(), TextEdit::new(current_text));
                s.compact_submissions.push(Submission {
                    confirmation: None,
                    trail: None,
                    review: false,
                    target: target.clone(),
                    text: "draft".into(),
                    draft_edited: false,
                    receipt,
                });
                assert!(!poll(s, tx));
                assert_eq!(s.compact_drafts[&target].text, current_text);
                assert!(sending(s, false, &target));
            });
            if let Some(confirmation) = confirmation {
                reply.send(confirmation).unwrap();
            } else {
                drop(reply);
            }
            runtime.update(|s, tx| {
                assert!(poll(s, tx));
                assert_eq!(s.compact_drafts[&target].text, expected);
                assert!(!sending(s, false, &target));
            });
        }
    }

    #[test]
    fn a_delayed_receipt_keeps_a_draft_retyped_in_the_composer() {
        let target = Target {
            session: "session:fixture".into(),
            block: "block:fixture".into(),
        };
        let mut state = crate::init();
        state
            .compact_drafts
            .insert(target.clone(), TextEdit::new("again"));
        let mut runtime = Runtime::new(
            state,
            |s, _| {
                let (target, draft) = s.compact_drafts.iter().next().unwrap();
                crate::ui::terminal_composer_field(
                    "input",
                    "Terminal input",
                    "",
                    draft,
                    target,
                    false,
                    |_, _| {},
                )
            },
            (390.0, 680.0),
            Env::new(true, 1.0),
        );
        let (reply, receipt) = oneshot::channel();
        runtime.update(|s, tx| {
            s.compact_submissions.push(Submission {
                confirmation: None,
                trail: None,
                review: false,
                target: target.clone(),
                text: "again".into(),
                draft_edited: false,
                receipt,
            });
            tx.focus_when_shown("input", true);
        });
        for replacement in ["edited", "again"] {
            runtime.update(|s, _| {
                let draft = s.compact_drafts.get_mut(&target).unwrap();
                draft.set_selection(0, draft.text.len());
            });
            runtime.frame(0.0);
            runtime.paste(replacement);
            runtime.frame(0.0);
            assert_eq!(runtime.state.compact_drafts[&target].text, replacement);
        }
        reply.send(true).unwrap();
        runtime.update(|s, tx| {
            assert!(poll(s, tx));
            assert_eq!(s.compact_drafts[&target].text, "again");
        });
    }
}
