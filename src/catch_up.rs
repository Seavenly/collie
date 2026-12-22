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

#[derive(Default)]
pub(super) struct Visits {
    current: Option<String>,
    pub(super) left: std::collections::HashMap<String, u64>,
}

// Keep visit times local to this window. Switching devices should not
// silently mark a session as read on the user's other screen.
pub(super) fn observe(s: &mut State) {
    let owner = s
        .snapshot
        .selected
        .as_ref()
        .filter(|_| {
            s.window_focused != Some(false) && !s.today.open && !s.epic.open && !s.review.open
        })
        .and_then(|t| s.active_terminal_agent(t))
        .map(|a| a.id.as_str());
    if owner == s.visits.current.as_deref() {
        return;
    }
    let owner = owner.map(str::to_owned);
    if let Some(previous) = std::mem::replace(&mut s.visits.current, owner) {
        s.visits.left.insert(previous, unix_time());
    }
}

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
    let since = s.visits.left.get(&agent.id).copied();
    if let Some(at) = since {
        let mut updates = Vec::new();
        if let Some(status) = agent.standing.as_ref().filter(|v| v.updated > at) {
            updates.push(status.summary.clone())
        }
        if agent.phase_changed_at.is_some_and(|v| v > at) {
            updates.push(
                match agent.phase {
                    collie::hq::AgentPhase::Working => "Agent working",
                    collie::hq::AgentPhase::Done => "Turn finished",
                    collie::hq::AgentPhase::Idle => "Agent idle",
                }
                .into(),
            );
        }
        for q in s
            .attention
            .questions
            .iter()
            .filter(|q| q.agent.as_ref() == Some(&agent.id) && q.kind != "reply")
        {
            if q.created > at {
                updates.push(format!("New request · {}", q.body))
            } else if let Some(msg) = q
                .decision()
                .and_then(|d| d.messages.last())
                .filter(|m| m.at > at)
            {
                updates.push(format!("Discussion · {}", msg.text));
            }
        }
        for item in agent
            .closed_requests
            .iter()
            .filter(|r| r.resolved > at && r.kind != "reply")
        {
            updates.push(format!("Closed · {}", item.body));
        }
        for note in agent.recent_notes.iter().filter(|n| n.created > at) {
            updates.push(format!("Note · {}", note.body))
        }
        if !updates.is_empty() {
            body = body.child(
                section("Since your last visit", &updates.join("\n")).key("catch-up-changes"),
            )
        }
    }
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
        if !since.is_some_and(|at| status.updated > at) {
            body = body.child(section(&heading, &status.summary).key("catch-up-summary"));
        }
    } else {
        body = body.child(controls::Feedback::Empty.row("No handoff or completed reply yet."));
    }
    for q in s.attention.questions.iter().filter(|q| {
        q.target == agent.target && q.agent.as_deref() == Some(&agent.id) && q.kind != "reply"
    }) {
        let title = if q.decision().is_some_and(|d| d.state == "answered") {
            "Answer saved · awaiting acknowledgement"
        } else if q.decision().is_some_and(|d| d.state == "follow_up") {
            "Awaiting the agent’s reply"
        } else if q.kind == "approval" {
            "Approval in terminal"
        } else {
            "Open question"
        };
        let mut request = section(title, &q.body);
        if let Some(msg) = q.decision().and_then(|d| d.messages.last()) {
            request = request.child(section(
                if msg.role == "agent" { "Agent" } else { "You" },
                &msg.text,
            ));
        }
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
        if let Some(thread) = q.decision() {
            let id = q.id.clone();
            request = request.child(chrome_button(
                &format!("catch-discuss-{id}"),
                if thread.state == "open" {
                    "Review decision"
                } else {
                    "View discussion"
                },
                true,
                move |s, tx| {
                    close(s, tx);
                    crate::decisions::select(s, tx, &id);
                },
            ));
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
    for request in agent
        .closed_requests
        .iter()
        .filter(|r| r.kind == "question" && r.answer.is_some())
        .take(3)
    {
        body = body.child(section(
            &request.body,
            request.answer.as_deref().unwrap_or_default(),
        ));
    }
    let mut related = std::collections::BTreeMap::new();
    for edge in &s.attention.dependencies {
        if edge.owner == agent.id {
            related.insert(
                edge.prerequisite.clone(),
                format!("Depends on {} · {}", edge.title, edge.reason),
            );
        } else if edge.prerequisite == agent.id
            && let Some(a) = s.attention.agents.iter().find(|a| a.id == edge.owner)
        {
            related.insert(
                a.id.clone(),
                format!("{} depends on this session · {}", a.title, edge.reason),
            );
        }
    }
    for link in s
        .attention
        .review_links
        .iter()
        .filter(|l| l.agent == agent.id)
    {
        let pr = link.key.clone();
        let target = agent.target.clone();
        body = body.child(
            chrome_button(
                &format!("catch-pr-{pr}"),
                &format!("Review {pr}"),
                true,
                move |s, tx| {
                    close(s, tx);
                    s.open_review_for(pr.clone(), target.clone(), tx);
                },
            )
            .disabled(s.review.worker.is_none()),
        );
        for other in s
            .attention
            .review_links
            .iter()
            .filter(|l| l.agent != agent.id && l.key == link.key)
        {
            if let Some(a) = s.attention.agents.iter().find(|a| a.id == other.agent) {
                related
                    .entry(a.id.clone())
                    .or_insert_with(|| format!("Shared PR · {} · {}", link.key, a.title));
            }
        }
    }
    for (id, why) in related {
        let mut entry = section("Related session", &why);
        if let Some(a) = s.attention.agents.iter().find(|a| {
            a.id == id && a.archived_at.is_none() && crate::ui::terminal_for(s, &a.target).is_some()
        }) {
            let target = a.target.clone();
            entry = entry.child(chrome_button(
                &format!("catch-related-{id}"),
                "Open session",
                false,
                move |s, tx| {
                    if s.active_terminal_agent(&target).is_some_and(|a| a.id == id) {
                        close(s, tx);
                        s.open_terminal(&target, tx);
                    }
                },
            ));
        }
        body = body.child(entry);
    }
    for link in s
        .attention
        .task_links
        .iter()
        .filter(|l| l.agent == agent.id)
    {
        body = body.child(section(&link.title, &link.url));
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
