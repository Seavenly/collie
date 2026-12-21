//! Read the selected conversation's existing attention snapshot without disturbing Rex.
use crate::{
    State, theme,
    ui::{
        chrome_button, color, controls, divider, font, form_overlay, relative_age, type_scale,
        unix_time,
    },
};
use collie::{
    backend::Target,
    hq::{Agent, StandingSource, TaskNoteKind},
};
use rune::{El, ScrollSpec, Tx, col, row, text};

const CLOSE: &str = "catch-up-close";
const CONTENT: &str = "catch-up-content";

pub(super) struct Dialog {
    target: Target,
    owner: Option<String>,
    focus: Option<String>,
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    let Some(target) = s.snapshot.selected.clone() else {
        return;
    };
    let owner = s
        .active_terminal_agent(&target)
        .map(|agent| agent.id.clone());
    s.catch_up = Some(Dialog {
        target,
        owner,
        focus: tx.focused().map(str::to_owned),
    });
    tx.focus_when_shown(CLOSE, tx.by_keys());
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    if let Some(dialog) = s.catch_up.take() {
        tx.focus_when_shown(dialog.focus.as_deref().unwrap_or("terminal"), tx.by_keys());
    }
}

fn section(title: &str, body: &str) -> El {
    col()
        .w_full()
        .gap(5.)
        .shrink_by(0.)
        .child(
            text(title)
                .font(type_scale::section())
                .color(color(theme::LINK))
                .wrap(),
        )
        .child(
            text(body)
                .font(font(15., 400.))
                .color(color(theme::TEXT))
                .wrap(),
        )
}

fn content(s: &State, agent: &Agent) -> El {
    let mut body = col().w_full().gap(16.).padding(16.);
    if s.hq_error.is_some() {
        body = body.child(
            controls::Feedback::Warning.row("Showing saved information. Updates may be delayed."),
        );
    }
    let now = unix_time();
    if let Some(status) = &agent.standing {
        let source = match status.source {
            StandingSource::Reply => "Last reply",
            StandingSource::Brief => "Turn brief",
            StandingSource::Published => "Agent handoff",
        };
        let heading = relative_age(status.updated, now)
            .map_or_else(|| source.to_owned(), |age| format!("{source} · {age}"));
        if let Some(handoff) = &status.handoff {
            let title = relative_age(handoff.updated, now).map_or_else(
                || "Agent handoff".into(),
                |age| format!("Agent handoff · {age}"),
            );
            body = body.child(section(&title, &handoff.summary));
        }
        body = body.child(section(&heading, &status.summary).key("catch-up-summary"));
    } else {
        body = body.child(controls::Feedback::Empty.row("No handoff or completed reply yet."));
    }
    for q in s.attention.questions.iter().filter(|q| {
        q.target == agent.target && q.agent.as_deref() == Some(&agent.id) && q.kind != "reply"
    }) {
        let title = if q.kind == "approval" {
            "Approval in terminal"
        } else {
            "Open question"
        };
        let mut request = section(title, &q.body);
        if let Some(details) = &q.details {
            if !details.context.trim().is_empty() {
                request = request.child(
                    text(&details.context)
                        .font(type_scale::body())
                        .color(color(theme::MUTED))
                        .wrap(),
                );
            }
            if let Some(pick) = &details.recommendation {
                request = request.child(
                    text(format!("Recommended · {pick}"))
                        .font(type_scale::body())
                        .color(color(theme::TEXT))
                        .wrap(),
                );
            }
        }
        body = body.child(request);
    }
    if let Some(status) = &agent.standing {
        let saved = status.handoff.iter().flat_map(|h| &h.decisions);
        for decision in saved {
            body = body.child(section("Decision", decision));
        }
        for decision in &status.decisions {
            if status
                .handoff
                .as_ref()
                .is_some_and(|h| h.decisions.contains(decision))
            {
                continue;
            }
            let title = if status.source == StandingSource::Brief {
                "From the turn brief"
            } else {
                "Decision"
            };
            body = body.child(section(title, decision));
        }
    }
    for note in agent.recent_notes.iter().take(3) {
        body = body.child(section(
            match note.kind {
                TaskNoteKind::Decided => "Decided",
                TaskNoteKind::Fyi => "Note",
            },
            &note.body,
        ));
    }
    body
}

pub(super) fn view(s: &State, bounds: [f32; 4], touch: bool) -> Option<El> {
    let dialog = s.catch_up.as_ref()?;
    let agent = s.active_terminal_agent(&dialog.target).filter(|a| {
        Some(a.id.as_str()) == dialog.owner.as_deref()
            && s.snapshot.selected.as_ref() == Some(&dialog.target)
    });
    let title = agent.map_or_else(
        || "Catch up".into(),
        |a| format!("{} · {}", a.provider.name(), a.title),
    );
    let body = match agent {
        Some(agent) => content(s, agent),
        None => controls::Feedback::Empty
            .row(if !s.attention_loaded && s.hq_error.is_some() {
                "Session information is unavailable. Check the server connection."
            } else if dialog.owner.is_some() {
                "The active session changed. Reopen Catch up for the current session."
            } else {
                "Select a tracked Claude or Codex session to see its handoff."
            })
            .padding(16.),
    };
    let header = row()
        .w_full()
        .items_center()
        .shrink_by(0.)
        .px(14.)
        .py(8.)
        .gap(8.)
        .child(
            text(title)
                .font(type_scale::heading())
                .color(color(theme::TEXT))
                .min_w(0.)
                .grow(1.)
                .truncate(),
        )
        .child(
            chrome_button(CLOSE, "Close", false, close)
                .h(if touch { 44. } else { 28. })
                .press_on_return(),
        );
    let panel = controls::dialog("catch-up-dialog", "Catch up", theme::CHROME)
        .modal_tx(true, close)
        .on_key(|_: &mut State, event, tx| controls::scroll_key(CONTENT, event, tx))
        .w_full()
        .max_w(640.)
        .max_h((bounds[3] - 24.).max(64.))
        .child(header)
        .child(divider())
        .child(
            col()
                .key(CONTENT)
                .w_full()
                .min_h(0.)
                .shrink()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body.shrink_by(0.)),
        );
    Some(
        form_overlay("catch-up-overlay", bounds)
            .padding(12.)
            .child(panel),
    )
}
