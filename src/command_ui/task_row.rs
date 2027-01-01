use std::rc::Rc;

use super::sidebar::pt;
use collie::{
    backend::Target,
    server_api::{Question, Wait},
};
use rune::{Color, El, Key, PopupItem, PopupMenu, col, el, row, text};

use super::{Background, BackgroundKind, Group, LinkedPulls, Tab, navigation, order, sidebar};
use crate::{
    State,
    review_ui::PullStatus,
    theme,
    ui::{color, controls, font},
};

pub(in crate::command_ui) const AGE_WIDTH: f32 = pt(28.0);
// The shortcut number and status mark columns at the start of an agent row.
// The number sits at the column's right, NUMBER_GAP clear of the status mark after it.
pub(in crate::command_ui) const NUMBER_WIDTH: f32 = pt(14.0);
const NUMBER_GAP: f32 = pt(4.0);
pub(in crate::command_ui) const MARK_WIDTH: f32 = pt(14.0);

fn signal(tab: &Tab<'_>) -> Option<String> {
    if tab.questions.oldest.is_some() {
        let tally = |count, singular, plural| {
            (count > 0).then(|| format!("{count} {}", if count == 1 { singular } else { plural }))
        };
        return Some(
            [
                tally(tab.questions.questions, "question", "questions"),
                tally(tab.questions.approvals, "approval", "approvals"),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · "),
        );
    }
    if !tab.reason.is_empty() {
        return Some(tab.reason.to_string());
    }
    if tab.group == Some(Group::Working)
        && let Some(delegation) = &tab.agent?.delegation
        && delegation.started > 0
    {
        let started = delegation.started;
        let noun = if started == 1 {
            "subagent"
        } else {
            "subagents"
        };
        return Some(if delegation.returned > 0 {
            format!("{}/{started} agents back", delegation.returned)
        } else {
            format!("{started} {noun} delegated")
        });
    }
    None
}

/// The linked pull requests in words, for the row's accessible description and tooltip.
fn pull_ref(pulls: &LinkedPulls<'_>) -> Option<String> {
    let key = pulls.first?;
    let total = pulls.total;
    let pull_status = pulls.state.map(PullStatus::new);
    let status = pull_status
        .as_ref()
        .map_or("Linked pull request", |status| status.compact_verdict().0);
    let mut label = format!("{key}, {status}");
    if let Some((cue, _)) = pull_status.as_ref().and_then(PullStatus::command_attention)
        && cue != status
    {
        label.push_str(&format!(", {cue}"));
    }
    if total > 1 {
        label.push_str(&format!(", {total} linked pull requests"));
    }
    Some(label)
}

/// A mark for each open pull request, as Herdr shows them: one split dot each, its
/// latest news on the left and its review on the right, then how many more are open.
/// Nothing when none is open: a merged or closed one says nothing about the task now.
fn pull_cue(target: &Target, tab: &Tab<'_>) -> Option<El> {
    let mut marks = row().gap(4.0).items_center().min_w(0.0);
    let mut description = Vec::new();
    for mark in tab.pulls.marks.iter().flatten() {
        let id = format!("task-pull-mark/{}/{}", target.block, mark.key);
        let status = mark.state.map(PullStatus::new);
        marks = marks.child(status.as_ref().map_or_else(
            || PullStatus::quiet_mark(&id),
            |status| status.mark(&id, false),
        ));
        let mut label = mark.key.to_owned();
        if let Some(status) = status {
            if let Some(news) = &status.parts()[0] {
                label.push_str(&format!(", {}", news.text));
            }
            label.push_str(&format!(", {}", status.compact_verdict().0));
        }
        if let Some(wait) = tab.wait.filter(|wait| wait.pr.as_deref() == Some(mark.key)) {
            let condition = wait.condition.unwrap_or_default().label();
            label.push_str(&format!(", waiting on {}", condition.to_lowercase()));
        }
        description.push(label);
    }
    if description.is_empty() {
        return None;
    }
    if tab.pulls.open_count > description.len() {
        let remaining = tab.pulls.open_count - description.len();
        marks = marks.child(
            text(format!("+{remaining}"))
                .font(font(pt(9.0), 500.0).mono())
                .color(color(theme::MUTED)),
        );
        description.push(format!("{remaining} more open pull requests"));
    }
    let target = target.clone();
    let help = description.join(" · ");
    Some(
        row()
            .key(format!("task-pulls/{}", target.block))
            .role("button")
            .label(format!("Preview pull requests for {}. {help}", tab.title()))
            .help(help)
            .focusable(true)
            .focus_ring(1.0, 0.0, color(theme::LINK))
            .on_press_tx(crate::journal::press(
                "task-pulls",
                move |s: &mut State, tx| {
                    super::pulls::preview_task(s, target.clone(), tx);
                },
            ))
            .h(pt(14.0))
            .px(2.0)
            .items_center()
            .radius(3.0)
            .hover(color(theme::CHROME))
            .child(marks),
    )
}

/// Whether an agent row needs its second line, under the title: a pending approval, why
/// it's waiting or needs you, what it waits on, or that it's a background view. Most rows
/// are one line.
fn second_line(tab: &Tab<'_>) -> bool {
    tab.group.is_some()
        && (tab.questions.latest_approval.is_some()
            || subagent_line(tab)
            || (tab.questions.oldest.is_none() && signal(tab).is_some())
            || waiting_note(tab).is_some()
            || tab.agent.is_some_and(|agent| agent.background_viewer))
}

/// Subagents the agent started still work after its own turn ended.
fn subagents(tab: &Tab<'_>) -> bool {
    matches!(tab.background, Some(Background::Agents { .. }))
}

/// The second line says the subagents run: on a task at work, and on one that needs you
/// unless it also waits on something of yours, whose note keeps the line.
fn subagent_line(tab: &Tab<'_>) -> bool {
    subagents(tab)
        && (tab.group == Some(Group::Working)
            || (tab.group == Some(Group::NeedsYou) && waiting_note(tab).is_none()))
}

static REPLY_ICON: rune::Icon = rune::Icon {
    name: "collie-reply",
    view: 16.0,
    body: r#"<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M4 1.8h8q2.5 0 2.5 2.5v5q0 2.5-2.5 2.5H7L3.5 14v-2.3q-2-.4-2-2.4v-5q0-2.5 2.5-2.5ZM7.7 4 4.3 7l3.4 3V8.1q2.8-.3 4.1 1.5-.1-4.1-4.1-3.8Z"/>"#,
};

static TRAIL_ICON: rune::Icon = rune::Icon {
    name: "collie-trail",
    view: 16.0,
    body: r#"<path d="M6 3.5h5.5a2.25 2.25 0 0 1 0 4.5h-7a2.25 2.25 0 0 0 0 4.5H10" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round"/><circle cx="3.5" cy="3.5" r="2.25" fill="currentColor"/><circle cx="12.5" cy="12.5" r="2.25" fill="currentColor"/>"#,
};

fn trail_icon(size: f32, tone: theme::Role) -> El {
    rune::icon(&TRAIL_ICON, size)
        .color(color(tone))
        .shrink_by(0.)
}

static WATCH_ICON: rune::Icon = rune::Icon {
    name: "collie-watch-eye",
    view: 24.0,
    body: r#"<path d="M2 12Q6 4.5 12 4.5T22 12Q18 19.5 12 19.5T2 12Z" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linejoin="round"/><circle cx="12" cy="12" r="3.4" fill="currentColor"/>"#,
};

static WAIT_ICON: rune::Icon = rune::Icon {
    name: "collie-wait-hourglass",
    view: 24.0,
    body: r#"<path d="M5 3H19M5 21H19M6.5 3V6Q6.5 8 12 12Q17.5 16 17.5 18V21M17.5 3V6Q17.5 8 12 12Q6.5 16 6.5 18V21" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" fill="none"/><path d="M8 20L12 16L16 20Z" fill="currentColor"/>"#,
};

// A static turn arrow distinguishes a scheduled restart from the activity spinner.
static RESTART_ICON: rune::Icon = rune::Icon {
    name: "collie-restart-queued",
    view: 24.0,
    body: r#"<path d="M20 9A8.5 8.5 0 1 0 20 15M20 3.5V9h-5.5" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// A chain link, drawn as Lucide's `link` (ISC license), for a wait on a link.
static LINK_ICON: rune::Icon = rune::Icon {
    name: "collie-wait-link",
    view: 24.0,
    body: r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// A pushpin, drawn as Lucide's `pin` (ISC license), on a pinned task's row.
static PIN_ICON: rune::Icon = rune::Icon {
    name: "collie-task-pin",
    view: 24.0,
    body: r#"<path d="M12 17v5" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// The pin on a pinned task's row where no Pinned heading names it: in a space, or on
/// the compact rail. It sits beside the title, so the state mark keeps saying what the
/// task is doing.
fn pin_cue(s: &State, tab: &Tab<'_>, headed: bool, size: f32) -> Option<El> {
    let unheaded = !headed || s.command.preferences.by_space;
    (unheaded && tab.pinned(s)).then(|| {
        rune::icon(&PIN_ICON, size)
            .key(format!("task-pin/{}", tab.block.block_id))
            .color(color(theme::MUTED))
            .help("Pinned")
    })
}

/// Agent actions for a right click, long press, or the keyboard context-menu key.
fn bind_task_menu(card: El, s: &State, tab: &Tab<'_>) -> El {
    if tab.group.is_none() {
        return card;
    }
    let target = tab.id();
    let epoch = s.snapshot.connection_epoch;
    card.on_secondary_press(move |s: &mut State, press, tx| {
        task_menu(s, &target, epoch, press, tx);
    })
}

pub(super) fn task_menu(s: &mut State, target: &Target, epoch: u64, press: rune::PointerPress, tx: &mut rune::Tx) {
    let catalog = super::Catalog::new(s);
    let Some(tab) = catalog.all().find(|tab| tab.space.session_id == target.session
        && tab.block.block_id == target.block) else {
        return;
    };
    let ready = matches!(s.snapshot.connection, collie::worker::Connection::Online(_));
    let transfer = super::tabs::actions::for_target(s, target);
    let can_split = tab.block.window_id.is_some()
        && super::tabs::actions::space_online(s, &target.session) && s.pending_shell.is_none();
    let can_wait = ready && s.server_worker.is_some() && s.wait_pending.is_none();
    let mut menu = PopupMenu::new()
        .item(PopupItem::new("rename-task", "Rename task…").enabled(ready))
        .item(PopupItem::new("edit-task-wait", if tab.wait.is_some() { "Edit wait…" } else { "Set wait…" })
            .enabled(can_wait));
    if transfer.is_some() {
        let split = tab.space.blocks.iter().filter(|b| b.window_id == tab.block.window_id).count() > 1;
        menu = menu.submenu(if split { "Move tab and splits to space" } else { "Move to space" },
            super::tabs::actions::destinations(s, &target.session));
    }
    menu = menu.item(PopupItem::new("task-shell", "Open shell here").enabled(can_split));
    if tab.wait.is_some() {
        menu = menu.item(PopupItem::new("return-task-wait", "Return from wait").enabled(can_wait));
    }
    // Rex can identify an agent before Collie has a conversation it can resume.
    // Never fall back to closing the process when that conversation is missing.
    let owner = s.active_terminal_agent(target);
    let archive_owner = owner.filter(|agent| !agent.background_viewer).map(|agent| agent.id.clone());
    if !owner.is_some_and(|agent| agent.background_viewer) {
        let online = super::tabs::actions::space_online(s, &target.session);
        let title = match (online, archive_owner.is_some()) {
            (false, _) => "Archive session (offline)",
            (_, false) => "Archive session (untracked)",
            _ => "Archive session…",
        };
        menu = menu.item(PopupItem::new("archive-task", title)
            .enabled(online && archive_owner.is_some()));
    }
    menu = menu.separator().item(if tab.pinned(s) {
        PopupItem::new("unpin-task", "Unpin")
    } else {
        PopupItem::new("pin-task", "Pin to top")
    });
    if let Some(peers) = order::visible_peers(s, &catalog, &target.block) {
        for (id, label, direction) in [("move-task-up", "Move up", -1), ("move-task-down", "Move down", 1)] {
            if order::destination(&target.block, &peers, direction).is_some() {
                menu = menu.item(PopupItem::new(id, label));
            }
        }
    }
    let target = target.clone();
    let anchor = if s.compact_layout {
        rune::PopupAnchor::from(format!("block/{}", target.block))
    } else {
        press.into()
    };
    tx.popup_menu(menu, anchor, move |s: &mut State, item, tx| {
        if s.snapshot.connection_epoch != epoch || crate::ui::terminal_for(s, &target).is_none() {
            return;
        }
        match item {
            Some("task-shell") if can_split && super::tabs::actions::space_online(s, &target.session) => {
                super::split::shell_here(s, target, collie::backend::Axis::Horizontal);
            }
            Some("archive-task") if super::tabs::actions::space_online(s, &target.session)
                && s.active_terminal_agent(&target).is_some_and(|agent| {
                    !agent.background_viewer && archive_owner.as_ref() == Some(&agent.id)
                }) =>
            {
                s.ask_terminal_close(target, tx);
            }
            Some("rename-task") => super::rename::task(s, &target, tx),
            Some("edit-task-wait") if s.server_worker.is_some() => s.edit_wait(target, tx),
            Some("return-task-wait") if s.server_worker.is_some() => {
                if let Some(id) = s.attention.waits.iter()
                    .find(|wait| wait.target == target && !wait.id.is_empty())
                    .map(|wait| wait.id.clone())
                {
                    s.return_from_wait(&id, &target, tx);
                }
            }
            Some("move-task-up") => order::menu_move(s, &target.block, -1, tx),
            Some("move-task-down") => order::menu_move(s, &target.block, 1, tx),
            Some("pin-task") => order::set_pinned(s, &target.block, true, tx),
            Some("unpin-task") => order::set_pinned(s, &target.block, false, tx),
            Some(item) => {
                if let Some(actions) = transfer { actions.pick(s, item, tx); }
            }
            None => (),
        }
    });
}

/// The link a wait is on and its name: the one it keeps, else a kept link its note names.
fn wait_link<'a>(s: &'a State, tab: &Tab<'_>, wait: &'a Wait) -> Option<(&'a str, &'a str)> {
    wait.link
        .as_deref()
        .map(|url| (url, wait.link_title.as_deref().unwrap_or(url)))
        .or_else(|| {
            super::inspector::links::in_note(
                s,
                tab.agent.map(|agent| agent.id.as_str()),
                &wait.note,
            )
            .map(|link| (link.url.as_str(), link.title.as_str()))
        })
}

/// A wait's note with a link the task keeps shown by its name ("Slack thread · Dec 1").
fn shown_note<'a>(s: &State, tab: &Tab<'_>, note: &'a str) -> std::borrow::Cow<'a, str> {
    super::inspector::links::note_text(s, tab.agent.map(|agent| agent.id.as_str()), note)
}

/// A wait's note and, for a timed wait, when it ends.
fn until_text(note: &str, wait: &Wait) -> String {
    match wait.until_label.as_deref() {
        Some(until) => format!("{note} · until {until}"),
        None => note.to_owned(),
    }
}

/// A wait with a note to show, whichever group the task is in. A PR wait whose note Collie Server
/// wrote says nothing its PR's mark doesn't.
fn waiting_note<'a>(tab: &Tab<'a>) -> Option<&'a Wait> {
    tab.wait
        .filter(|wait| !wait.note.trim().is_empty() && !super::restates_marks(wait, &tab.pulls))
}

fn preview_line(question: &Question) -> Option<&str> {
    question
        .body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
}

fn approval_line(question: &Question) -> Option<&str> {
    let line = preview_line(question)?;
    if let Some((action, _)) = line
        .strip_suffix(" terminal.")
        .and_then(|text| text.rsplit_once(" in the "))
    {
        return Some(action);
    }
    Some(line)
}

fn request_control(
    target: &Target,
    question: &Question,
    control: El,
    label: &str,
    help: &str,
) -> El {
    let kind = if question.kind == "approval" {
        "task-attention"
    } else {
        "task-questions"
    };
    let key = format!("{kind}/{}", target.block);
    let target = target.clone();
    let id = question.id.clone();
    let open = move |s: &mut State, tx: &mut rune::Tx| {
        super::inspector::show_question(s, tx, &target, &id);
    };
    attention_control(key, control, label, help, open)
}

fn attention_control(
    key: String,
    control: El,
    label: &str,
    help: &str,
    open: impl Fn(&mut State, &mut rune::Tx) + Clone + 'static,
) -> El {
    control
        .key(key)
        .role("button")
        .label(label)
        .help(help)
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .radius(3.0)
        .hover(color(theme::CHROME))
        .on_press_tx(crate::journal::press("task-request", open.clone()))
        .on_key(move |s: &mut State, event, tx| {
            if event.key != Key::Enter || event.mods != Default::default() {
                return false;
            }
            if !tx.key_repeat() {
                open(s, tx);
            }
            true
        })
}

fn approval_preview(target: &Target, question: &Question, size: f32) -> El {
    let summary = approval_line(question).unwrap_or("Approval requested");
    request_control(
        target,
        question,
        text(summary)
            .font(font(size, 500.0))
            .color(color(theme::WORKING))
            .truncate(),
        &format!("Open pending request: {summary}"),
        &question.body,
    )
    .min_w(0.0)
    .grow(1.0)
}

pub(crate) fn question_icon(size: f32) -> El {
    rune::icon(&REPLY_ICON, size)
        .color(color(Group::NeedsYou.tone()))
        .shrink_by(0.0)
}

struct TrailAction<'a> {
    id: &'a str,
    label: &'a str,
    tone: theme::Role,
    issue: bool,
    attention: bool,
}

fn trail_action(agent: &collie::server_api::Agent) -> Option<TrailAction<'_>> {
    if let Some(issue) = &agent.trail_issue {
        return Some(TrailAction {
            id: &issue.id,
            label: &issue.title,
            tone: if issue.interrupted { theme::WORKING } else { theme::ERROR_TEXT },
            issue: true,
            attention: true,
        });
    }
    if let Some(result) = agent.visible_result() {
        return Some(TrailAction {
            id: &result.id,
            label: &result.title,
            tone: if result.needs_attention { Group::NeedsYou } else { Group::Done }.tone(),
            issue: false,
            attention: true,
        });
    }
    let progress = agent.workflow.as_ref()?;
    let attention = progress.awaiting_approval();
    Some(TrailAction {
        id: &progress.id,
        label: progress.action_label(),
        tone: if attention { Group::NeedsYou } else { Group::Working }.tone(),
        issue: false,
        attention,
    })
}

fn open_trail(agent: &collie::server_api::Agent, action: &TrailAction<'_>) -> impl Fn(&mut State, &mut rune::Tx) + Clone + use<> {
    let owner = agent.id.clone();
    let id = action.id.to_owned();
    let issue = action.issue;
    move |s, tx| {
        if issue {
            crate::workflows_ui::run_actions(s, tx, collie::server_id::server_of(&owner), &id)
        } else {
            crate::workflows_ui::open_run(s, tx, &owner, &id)
        }
    }
}

pub(crate) fn trail_button(key: &str, agent: &collie::server_api::Agent) -> Option<El> {
    let action = trail_action(agent)?;
    let label = action.label;
    Some(crate::ui::chrome_button(key, "", false, open_trail(agent, &action))
    .label(label)
    .min_w(0.)
    .px(12.)
    .gap(7.)
    .radius(9.)
    .items_center()
    .justify_start()
    .child(trail_icon(16., action.tone))
    .child(
        text(label)
            .help_when_truncated(label)
            .font(crate::ui::type_scale::section())
            .color(color(if action.issue { action.tone } else { theme::TEXT }))
            .truncate()
            .min_w(0.)
            .grow(1.),
    )
    .child(crate::ui::label("›")))
}

fn trail_cue(tab: &Tab<'_>, size: f32) -> Option<El> {
    let agent = tab.agent?;
    let action = trail_action(agent).filter(|a| a.attention)?;
    let label = action.label;
    Some(attention_control(
        format!("task-trail-plan/{}", tab.block.block_id),
        el().size(size + 4., size + 4.)
            .center()
            .child(trail_icon(size, action.tone)),
        label,
        label,
        open_trail(agent, &action),
    ))
}

fn question_cue(target: &Target, tab: &Tab<'_>, size: f32) -> Option<El> {
    let first = tab.questions.oldest_question?;
    let count = tab.questions.questions;
    let label = if count == 1 {
        "Open 1 question".to_owned()
    } else {
        format!("Open {count} questions")
    };
    Some(request_control(
        target,
        first,
        question_icon(size),
        &label,
        &format!("{label}\n{}", first.body),
    ))
}

fn description(tab: &Tab<'_>, signal: Option<&str>, pull: Option<&String>) -> String {
    let status = tab.status_label();
    let mut detail = format!("{}, {status}", tab.title());
    if let Some(action) = tab.agent.and_then(trail_action).filter(|a| a.attention)
    {
        detail.push_str(", ");
        detail.push_str(action.label);
    }
    if tab.agent.is_some_and(|a| a.deferred_restart.is_some()) {
        detail.push_str(", will restart when idle");
    }
    if let Some(provider) = tab.provider {
        detail.push_str(", ");
        detail.push_str(provider.name());
    }
    if tab.agent.is_some_and(|agent| agent.background_viewer) {
        detail.push_str(", background viewer");
    }
    if let Some(deadline) = tab
        .wait
        .filter(|_| tab.scheduled_hold())
        .and_then(|wait| wait.deadline_label.as_deref())
    {
        detail.push_str(", returns ");
        detail.push_str(deadline);
    }
    if let Some(signal) = signal.filter(|signal| *signal != status) {
        detail.push_str(", ");
        detail.push_str(signal);
    }
    if let Some(preview) = tab
        .questions
        .latest_approval
        .or(tab.questions.oldest_question)
        .and_then(preview_line)
    {
        detail.push_str(", ");
        detail.push_str(preview);
    }
    if let Some(pull) = pull {
        detail.push_str(", ");
        detail.push_str(pull);
    }
    if let Some(key) = tab.review_pr {
        detail.push_str(&format!(", Review {key}"));
    }
    detail
}

pub(super) fn marker(group: Option<Group>) -> &'static str {
    match group {
        Some(Group::Working) => "◉",
        Some(Group::NeedsYou) => "◆",
        Some(Group::Done) => "●",
        Some(Group::Waiting | Group::Settled) => "○",
        None => "›_",
    }
}

/// A working agent's mark turns, as Herdr's does: a faint ring with a quarter arc
/// going round it, which reads as busy more clearly than a still glyph. Reduce
/// Motion holds it still. Other groups keep their glyph, `glyph`.
pub(super) fn status_mark(tab: &Tab<'_>, tone: Color, diameter: f32, glyph: El) -> El {
    // Drawn shapes, not glyphs: a font sets each glyph at its own height in the line, so
    // ◆, ● and ○ never centred on the row's number beside them.
    let box_ = || {
        row()
            .key(format!("task-mark/{}", tab.block.block_id))
            .h(diameter + 4.0)
            .center()
    };
    let dot = |size: f32| el().size(size, size).radius(size / 2.0);
    match tab.group {
        Some(Group::Working) => {
            // A dot names subagents at work inside the same turning mark.
            let watching = matches!(tab.background, Some(Background::Agents { .. }))
                .then(|| dot(diameter * 0.26).fill(tone));
            box_()
                .key(format!("task-working/{}", tab.block.block_id))
                .child(crate::ui::controls::activity_ring(diameter, tone, watching))
        }
        // A diamond painted as a polygon: turning a square 45° needs a GPU layer, which
        // the headless renderer the proofs draw with can't paint.
        Some(Group::NeedsYou) => {
            let side = diameter * 0.86;
            let half = side / 2.0;
            let diamond = rune::shape::Path::new().polygon(vec![
                [half, 0.0],
                [side, half],
                [half, side],
                [0.0, half],
            ]);
            if !subagents(tab) {
                return box_().child(
                    el().size(side, side)
                        .shape(rune::shape::Shape::new().fill_path(&diamond, tone)),
                );
            }
            // Subagents still at work while it needs you: the diamond's outline round a
            // small one, as the dot sits in the turning ring of a task whose subagents
            // work. One even-odd fill (outline, hole, centre) paints in the headless renderer.
            let side = diameter;
            let half = side / 2.0;
            let diamond = |reach: f32| {
                vec![
                    [half, half - reach],
                    [half + reach, half],
                    [half, half + reach],
                    [half - reach, half],
                ]
            };
            let outline = 1.5 * std::f32::consts::SQRT_2;
            let marks = rune::shape::Path::new()
                .polygon(diamond(half))
                .polygon(diamond(half - outline))
                .polygon(diamond((half - outline) * 0.5));
            box_()
                .key(format!("task-needs-you-subagents/{}", tab.block.block_id))
                .child(
                    el().size(side, side)
                        .shape(rune::shape::Shape::new().fill_path_with(
                            &marks,
                            rune::shape::FillRule::EvenOdd,
                            tone,
                        )),
                )
        }
        Some(Group::Done) => box_().child(dot(diameter * 0.62).fill(tone)),
        // A task watching something in the background (a shell following a PR) keeps the
        // waiting ring with a dot in it: still, unlike the turning ring of one at work.
        Some(Group::Waiting) if matches!(tab.background, Some(Background::Shells { .. })) => box_()
            .key(format!("task-watching/{}", tab.block.block_id))
            .child(
                dot(diameter * 0.72)
                    .border(1.5, tone)
                    .center()
                    .child(dot(diameter * 0.26).fill(tone)),
            ),
        Some(Group::Waiting | Group::Settled) => {
            box_().child(dot(diameter * 0.72).border(1.5, tone))
        }
        None => glyph.color(tone),
    }
}

fn wait_mark(tab: &Tab<'_>, current: bool, size: f32) -> Option<(El, &'static str, &'static str)> {
    if tab.questions.latest_approval.is_some() || subagent_line(tab) {
        return None;
    }
    let reason = tab.questions.oldest.is_none() && !tab.reason.is_empty();
    let (icon, key, label, tint) = if let Some(wait) = waiting_note(tab)
        && (!reason || tab.group == Some(Group::Waiting))
    {
        let tint = if wait.until > 0 {
            theme::secondary_text(current)
        } else {
            Group::Waiting.tone()
        };
        (&WAIT_ICON, "task-waiting-on", "Waiting on", tint)
    } else if reason && matches!(tab.background, Some(Background::Shells { .. }))
        && tab.group == Some(Group::Waiting)
    {
        (&WATCH_ICON, "task-watching-label", "Watching", Group::Waiting.tone())
    } else {
        return None;
    };
    Some((rune::icon(icon, size).color(color(tint)).shrink_by(0.).label(label), key, label))
}

/// The header shares the sidebar's task state even when Chat is reading history.
/// These are indicators inside the title, so they never steal its tap target.
pub(super) fn header_status(tab: &Tab<'_>) -> Option<El> {
    let group = tab.group?;
    let mut marks = row()
        .items_center()
        .gap(3.)
        .shrink_by(0.)
        .child(
            status_mark(tab, color(group.tone()), 11., el())
                .key("terminal-task-status")
                .w(12.)
                .role("status")
                .label(group.name())
                .help(tab.status_label()),
        );
    if let Some((mark, _, label)) = wait_mark(tab, true, 13.) {
        marks = marks.child(mark.key("terminal-task-wait").help(label));
    }
    if tab.questions.oldest_question.is_some() {
        marks = marks.child(
            question_icon(13.)
                .key("terminal-task-question")
                .label("Open question"),
        );
    }
    if tab.agent.is_some_and(|agent| agent.deferred_restart.is_some()) {
        marks = marks.child(restart_icon(13.).key("terminal-task-restart"));
    }
    Some(marks)
}

fn restart_icon(size: f32) -> El {
    rune::icon(&RESTART_ICON, size)
        .color(color(theme::LINK))
        .shrink_by(0.0)
        .label("Restart queued")
        .help("Will restart when idle. Cancel from the session’s Actions menu.")
}

fn title_color(tab: &Tab<'_>, current: bool) -> Color {
    color(if tab.scheduled_hold() && !current {
        theme::MUTED
    } else {
        theme::TEXT
    })
}

fn state_color(tab: &Tab<'_>, current: bool, fallback: theme::Role) -> Color {
    let tone = color(tab.group.map_or(fallback, Group::tone));
    if tab.scheduled_hold() && !current {
        tone.alpha(0.62)
    } else {
        tone
    }
}

pub(super) fn server_badge(s: &State, name: &str, compact: bool) -> El {
    server_text(name, compact, crate::servers::named_style(s, name))
}

pub(super) fn server_text(name: &str, compact: bool, style: crate::servers::Style) -> El {
    text(name)
        .font(font(pt(if compact { 9.5 } else { 10. }), 550.))
        .color(color(style.ink()))
        .min_w(0.)
        .max_w(if compact { 54. } else { 64. })
        // Hostnames and addresses often differ only in their final characters.
        .truncate_middle()
        .help(name)
}

pub(super) fn with_server(title: &str, server: Option<&str>) -> String {
    match server {
        Some(name) => format!("{title} · {name}"),
        None => title.to_owned(),
    }
}

fn provider_mark(tab: &Tab<'_>) -> Option<El> {
    tab.provider.map(|provider| {
        controls::provider_icon(provider)
            .key(format!("task-provider/{}", tab.block.block_id))
    })
}

pub(super) fn compact(
    s: &State,
    tab: &Tab<'_>,
    shortcut: Option<usize>,
    peers: Option<Rc<[String]>>,
    touch: bool,
) -> El {
    let target = tab.id();
    let current = tab.is_current(s);
    let title = description(tab, signal(tab).as_deref(), pull_ref(&tab.pulls).as_ref());
    let server = crate::servers::label(s, &target);
    let title = with_server(&title, server);
    let cue = question_cue(&target, tab, pt(13.0));
    let request = tab
        .questions
        .latest_approval
        .map(|question| approval_preview(&target, question, pt(9.5)));
    let show_review_label = request.is_none();
    let mut card = col()
        .key(format!("block/{}", target.block))
        .role("button")
        .label(&title)
        .help(title)
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .on_press_tx(crate::journal::press(
            "sidebar-task",
            move |s: &mut State, tx| sidebar::open_terminal(s, &target, tx),
        ))
        .w_full()
        .h(sidebar::touch_target(touch, sidebar::COMPACT_ROW))
        .px(6.0)
        .py(3.0)
        .gap(1.0)
        .radius(4.0)
        .fill(color(if current {
            theme::SELECTED
        } else {
            theme::PANEL
        }))
        .hover(color(if current {
            theme::SELECTED
        } else {
            theme::CHROME
        }))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(4.0)
                .children(provider_mark(tab))
                .children((!s.command.preferences.by_space && !super::CommandView::default_space(s, &tab.space.session_id))
                    .then(|| sidebar::spaces::owner_mark(s, tab)))
                .child(
                    text(tab.title())
                        .key(format!("compact-task-title/{}", tab.block.block_id))
                        .font(font(pt(10.0), 500.0))
                        .color(title_color(tab, current))
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .children(pin_cue(s, tab, false, pt(9.0)))
                .children(cue)
                .children(trail_cue(tab, pt(13.)))
                .children(shortcut.map(|number| {
                    text(number.to_string())
                        .key(format!("compact-task-number/{}", tab.block.block_id))
                        .font(font(pt(9.0), 500.0).mono())
                        .color(color(theme::secondary_text(current)))
                })),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .gap(4.0)
                .child(status_mark(
                    tab,
                    state_color(tab, current, theme::MUTED),
                    pt(8.0),
                    text(marker(tab.group)).font(font(pt(10.0), 500.0).mono()),
                ))
                .children(server.map(|name| {
                    server_badge(s, name, true).key(format!("task-server/{}", tab.block.block_id))
                }))
                .children(request)
                .children(tab.review_pr.filter(|_| show_review_label).map(|key| {
                    text("Review")
                        .font(font(pt(9.0), 500.0))
                        .color(color(theme::LINK))
                        .help(key)
                })),
        );
    if let Some(number) = shortcut {
        card = card.shortcut_hint(navigation::agent_chord(number));
    }
    if let Some(peers) = peers {
        card = order::bind_drag(card, s, tab, peers.clone());
        let source = tab.block.block_id.clone();
        card = card.on_key(move |s, key, tx| order::key(s, &source, &peers, key, tx));
    }
    bind_task_menu(card, s, tab)
}

// A drawer can be open while the docked sidebar has zero width.
#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub width: f32,
    pub touch: bool,
    mixed_hosts: bool,
    flat_terminals: bool,
}

impl Layout {
    pub(super) fn new(s: &State, catalog: &super::Catalog<'_>, width: f32, touch: bool) -> Self {
        let mut servers = catalog.all()
            .filter(|tab| tab.group.is_some() && s.command.includes_space(&tab.space.session_id))
            .map(|tab| collie::server_id::server_of(&tab.space.session_id));
        let mixed_hosts = servers.next().is_some_and(|first| servers.any(|id| id != first));
        Self { width, touch, mixed_hosts, flat_terminals: sidebar::agent_mode(s, catalog) }
    }

    pub(super) fn host(self, s: &State, name: &str) -> El {
        server_badge(s, name, self.width < 220.)
    }
}

pub(super) fn view(
    s: &State,
    tab: &Tab<'_>,
    peers: Option<Rc<[String]>>,
    shortcut: Option<usize>,
    row_title: &str,
    inline_pulls: bool,
    layout: Layout,
) -> El {
    let target = tab.id();
    let target_id = target.block.clone();
    let current = tab.is_current(s);
    let epic = tab.agent.and_then(|agent| s.epic.held_by(&agent.id));
    let mut link = task_link(
        &target,
        epic.map(|entry| (entry.key.as_str(), s.epic.task_progress(entry))),
        tab.review_pr,
    );
    let signal = signal(tab);
    let approval = tab.questions.latest_approval;
    let show_meta = second_line(tab);
    let show_owner = !super::CommandView::default_space(s, &tab.space.session_id)
        && if tab.group.is_none() {
            layout.flat_terminals
        } else {
            !s.command.preferences.by_space
        };
    let pill = || sidebar::spaces::owner(s, tab, layout.width, layout.touch);
    let narrow_approval = approval.is_some() && layout.width < 210.0;
    let indicator = status_mark(
        tab,
        state_color(tab, current, theme::SUBTLE),
        pt(11.0),
        text(marker(tab.group)).font(font(pt(12.0), 500.0).mono()),
    )
    .w(MARK_WIDTH);
    let pull = pull_ref(&tab.pulls);
    let detail = description(tab, signal.as_deref(), pull.as_ref());
    let server = crate::servers::label(s, &target);
    let badge = || server.filter(|_| tab.group.is_none() || layout.mixed_hosts).map(|name| {
        layout.host(s, name).key(format!("task-server/{target_id}"))
    });
    let title = text(row_title)
        .key(format!("task-title/{target_id}"))
        .w_full()
        .min_w(0.0)
        .font(font(pt(12.0), if current { 500.0 } else { 400.0 }))
        .color(title_color(tab, current))
        .truncate()
        .help_when_truncated(row_title);
    let number = |number| {
        navigation::agent_number(number, row_title).key(format!("task-number/{target_id}"))
    };
    // A shell row is one line: its title, then its shortcut number.
    let mut contents = row()
        .w_full()
        .min_w(0.0)
        .gap(5.0)
        .items_center()
        .children(provider_mark(tab))
        .children((show_owner && tab.group.is_some()).then(pill))
        .child(title.w(0.0).grow(1.0))
        .children((tab.group.is_none() || !show_meta).then(badge).flatten())
        .children(shortcut.filter(|_| tab.group.is_none()).map(number));
    let mut indicator = Some(indicator);
    if tab.group.is_some() {
        // Align the second line with the start of the Space pill or title.
        let provider_width = tab.provider.map_or(0., |_| controls::PROVIDER_ICON_SIZE + 5.);
        let mut status = row().w(0.0).grow(1.0).min_w(0.0).gap(6.0).items_center();
        let reason = signal.as_deref().filter(|_| tab.questions.oldest.is_none());
        let waiting = waiting_note(tab);
        if let Some(question) = approval {
            status = status.child(approval_preview(&target, question, pt(10.5)));
        } else if let Some(Background::Agents {
            count,
            kind,
            title,
        }) = tab.background.filter(|_| subagent_line(tab))
        {
            // The agent's turn is over but agents it started still work: say so, as a
            // waiting task says what it waits on.
            let line = if title.is_empty() {
                format!("{count} running")
            } else {
                format!("{count} running · {title}")
            };
            let marker = if kind == BackgroundKind::Trail {
                let noun = if count == 1 { "Trail" } else { "Trails" };
                let description = format!("{noun} · {line}");
                trail_icon(pt(13.), Group::Working.tone())
                    .key(format!("task-trail-running/{}", tab.block.block_id))
                    .label(&description)
                    .help(description)
            } else {
                let label = match (kind == BackgroundKind::ClaudeWorkflow, count == 1) {
                    (true, true) => "workflow",
                    (true, false) => "workflows",
                    (false, true) => "subagent",
                    (false, false) => "subagents",
                };
                text(label)
                    .key(format!("task-subagents/{}", tab.block.block_id))
                    .font(font(pt(10.5), 600.0))
                    .color(color(Group::Working.tone()))
            };
            status = status
                .child(marker)
                .child(
                    text(&line)
                        .key(format!("task-attention/{}", tab.block.block_id))
                        .font(font(pt(10.5), 400.0))
                        .color(color(theme::secondary_text(current)))
                        .min_w(0.0)
                        .grow(1.0)
                        .truncate()
                        .help_when_truncated(&line),
                );
        } else if let Some((line, labelled)) = match (reason, waiting) {
            // A wait's line ends with when it ends, as Herdr's says it: "· until 9:00".
            (Some(reason), Some(wait)) if tab.group == Some(Group::Waiting) => {
                Some((until_text(&shown_note(s, tab, reason), wait), true))
            }
            (Some(reason), _) => Some((reason.to_owned(), false)),
            // A task that needs you for a question can wait on something too: the question
            // shows on the title line, so the wait keeps this one, as in Herdr.
            (None, Some(wait)) => Some((until_text(&shown_note(s, tab, &wait.note), wait), true)),
            (None, None) => None,
        } {
            let tone = if tab.group == Some(Group::NeedsYou) && !labelled {
                theme::ERROR_TEXT
            } else {
                theme::secondary_text(current)
            };
            if let Some((mark, key, label)) = wait_mark(tab, current, pt(13.)) {
                status = status.child(
                    mark.key(format!("{key}/{target_id}"))
                        .help(format!("{label} {line}")),
                );
            }
            let note = text(&line)
                .key(format!("task-attention/{}", tab.block.block_id))
                .font(font(pt(10.5), 400.0))
                .min_w(0.0)
                .truncate()
                .help_when_truncated(&line);
            // A wait on a link (a Slack thread, a doc) reads as one: the link icon, the
            // note in the link colour, and a click that opens it.
            let linked = waiting
                .filter(|_| labelled)
                .and_then(|wait| wait_link(s, tab, wait));
            status = status.child(match linked {
                Some((url, title)) => {
                    let url = url.to_owned();
                    row()
                        .key(format!("task-wait-link/{}", tab.block.block_id))
                        .role("link")
                        .label(format!("Open {title}"))
                        .help(&url)
                        .min_w(0.0)
                        .grow(1.0)
                        .gap(pt(3.0))
                        .items_center()
                        .cursor(rune::Cursor::Pointer)
                        .on_press_tx(crate::journal::press("task-wait-link", move |s, tx| {
                            if let Err(error) = tx.open_url(&url) {
                                navigation::set_feedback(s, error.to_string(), tx);
                            }
                        }))
                        .child(rune::icon(&LINK_ICON, pt(10.0)).color(color(theme::LINK)))
                        .child(note.color(color(theme::LINK)).shrink())
                }
                None => note.color(color(tone)).grow(1.0),
            });
        } else if let Some(caption) = tab
            .agent
            .is_some_and(|agent| agent.background_viewer)
            .then_some("Background view")
        {
            status = status.child(
                text(caption)
                    .font(font(pt(10.0), 500.0))
                    .color(color(theme::secondary_text(current)))
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            );
        }
        let prioritize_request =
            narrow_approval || (approval.is_some() && tab.questions.oldest_question.is_some());
        // The selected agent lists its pull requests under it, so its row doesn't mark them.
        // A task reviewing a PR marks it too: its Review chip opens the review, and only the
        // mark says how the PR stands.
        let pulls = (!inline_pulls && !prioritize_request)
            .then(|| pull_cue(&target, tab))
            .flatten();
        let column =
            |width, child: Option<El>| row().w(width).justify_end().items_center().children(child);
        let first = row()
            .w_full()
            .min_w(0.0)
            .gap(5.0)
            .items_center()
            .child(column(NUMBER_WIDTH, shortcut.map(number)).pr(NUMBER_GAP))
            .children(indicator.take())
            .child(contents.w(0.0).grow(1.0))
            .children(pin_cue(s, tab, true, pt(10.5)))
            .children(question_cue(&target, tab, pt(14.0)))
            .children(trail_cue(tab, pt(14.)))
            .children(pulls)
            .children(link.take())
            // Keep the restart mark on the right edge regardless of badge width.
            .children(tab.agent.filter(|a| a.deferred_restart.is_some()).map(|_| {
                restart_icon(pt(14.0)).key(format!("task-restart/{}", tab.block.block_id))
            }));
        contents = col()
            .w_full()
            .min_w(0.0)
            .gap(2.0)
            .child(first)
            .children(show_meta.then(|| {
                row()
                    .key(format!("task-meta/{}", tab.block.block_id))
                    .w_full()
                    .min_w(0.0)
                    .pl(NUMBER_WIDTH + MARK_WIDTH + 10.0 + provider_width)
                    .items_center()
                    .gap(4.)
                    .child(status)
                    .children(badge())
            }));
    }
    let mut card = row()
        .key(format!("block/{}", target.block))
        .role("button")
        .label(with_server(row_title, server))
        .help(with_server(if tab.group.is_none() { row_title } else { &detail }, server))
        .focusable(true)
        .focus_ring(1.0, 0.0, color(theme::LINK))
        .on_press_tx(crate::journal::press("sidebar-task", {
            let target = target.clone();
            move |s: &mut State, tx| sidebar::open_terminal(s, &target, tx)
        }))
        .w_full()
        .h(sidebar::touch_target(
            layout.touch,
            if tab.group.is_some() {
                if show_meta { order::ROW_HEIGHT } else if s.compact_layout { 32. } else { order::LINE_HEIGHT }
            } else {
                sidebar::SHELL_ROW
            },
        ))
        .pl(if tab.group.is_none() { 28.0 } else { 4.0 })
        .pr(9.0)
        .gap(6.0)
        .radius(5.0)
        .items_center()
        .fill(color(if current {
            crate::theme::SELECTED
        } else {
            crate::theme::PANEL
        }))
        .hover(color(if current {
            theme::SELECTED
        } else {
            theme::CHROME
        }))
        .child(
            el().pin(Some(0.0), Some(6.0), None, Some(6.0))
                .w(2.0)
                .radius(1.0)
                .fill(if current {
                    color(theme::ACCENT)
                } else {
                    rune::Color::TRANSPARENT
                }),
        )
        .children(indicator)
        .children((show_owner && tab.group.is_none()).then(|| {
            if layout.width < 170. {
                sidebar::spaces::owner_mark(s, tab)
            } else {
                pill()
            }
        }))
        .child(contents.grow(1.0))
        .children(link);

    if let Some(number) = shortcut {
        card = card.shortcut_hint(navigation::agent_chord(number));
    }

    if let Some(peers) = peers {
        card = order::bind_drag(card, s, tab, peers.clone());
        card = card.on_key(move |s, key, tx| order::key(s, &target_id, &peers, key, tx));
    }
    bind_task_menu(card, s, tab)
}

fn task_link(target: &Target, epic: Option<(&str, String)>, review: Option<&str>) -> Option<El> {
    let chip = row()
        .role("button")
        .focusable(true)
        .press_on_return()
        .px(5.0)
        .h(18.0)
        .radius(4.0)
        .center()
        .fill(color(theme::CHROME))
        .hover(color(theme::SELECTED));
    if let Some((key, progress)) = epic {
        let epic = key.to_owned();
        return Some(
            chip.key(format!("task-epic/{}", target.block))
                .label(format!("Open epic {key}"))
                .help(progress)
                .child(
                    text("Epic")
                        .font(font(pt(9.0), 500.0))
                        .color(color(theme::LINK)),
                )
                .on_press_tx(crate::journal::press(
                    "task-epic",
                    move |s: &mut State, tx| s.show_epic_at(&epic, tx),
                )),
        );
    }
    let pr = review?.to_owned();
    let address = target.clone();
    Some(
        chip.key(format!("task-review/{}", target.block))
            .label(format!("Open review for {pr}"))
            .help(&pr)
            .child(
                text("Review")
                    .font(font(pt(9.0), 500.0))
                    .color(color(theme::LINK)),
            )
            .on_press_tx(crate::journal::press(
                "task-review",
                move |s: &mut State, tx| s.open_review_for(pr.clone(), address.clone(), tx),
            )),
    )
}
