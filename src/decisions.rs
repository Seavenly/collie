//! One inbox across hosts. Keep drafts bound to the exact question revision.
mod reading;
use crate::{
    State, theme,
    ui::{
        conversation::{self, composer, ConversationView, Message},
        chrome_button, color, controls, divider, font, form_overlay, primary_button, terminal_for,
        type_scale,
    },
};
use collie::server_api::Question;
use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use std::time::Duration;
use tokio::sync::oneshot;

const CLOSE: &str = "decision-close";
const FIELD: &str = "decision-field";
const DIALOG_WIDTH: f32 = 816.;
const OVERLAY_PAD: f32 = 12.;
pub(super) type Drafts = std::collections::HashMap<(String, String, u64), Draft>;

#[derive(Default)]
pub(super) struct Draft {
    source: Option<String>,
    choice: Option<String>,
    input: TextEdit,
}

impl Draft {
    fn restore(q: &Question) -> Option<Self> {
        let saved = q.decision()?.draft.as_ref()?;
        let text = saved.choice.as_deref().and_then(|c| saved.answer.strip_prefix(c))
            .unwrap_or(&saved.answer).trim();
        Some(Self {
            source: Some(saved.token.clone()),
            choice: saved.choice.clone(),
            input: TextEdit::new(text),
        })
    }

    fn is_empty(&self) -> bool {
        self.choice.is_none() && self.input.text.is_empty()
    }

    fn body(&self, action: &str) -> String {
        let text = self.input.text.trim();
        match (action, self.choice.as_deref()) {
            ("send", Some(choice)) if text.is_empty() => choice.to_owned(),
            ("send", Some(choice)) => format!("{choice}\n\n{text}"),
            ("send" | "ask", _) => text.to_owned(),
            _ => String::new(),
        }
    }

    #[cfg(feature = "desktop")]
    pub(crate) fn parts(&self) -> (Option<&str>, &str) {
        (self.choice.as_deref(), &self.input.text)
    }
}

fn identity(q: &Question) -> Option<(String, String, u64)> {
    Some((q.id.clone(), q.agent.clone()?, q.decision()?.revision))
}
fn remember(s: &mut State, d: Dialog) -> Option<String> {
    if !d.saved
        && d.posting.is_none()
        && !d.draft.is_empty()
        && let Some(q) = d.item.as_ref()
        && s.attention.questions.contains(q)
        && let Some(id) = identity(q)
    {
        s.decision_drafts.insert(id, d.draft);
    }
    d.focus
}
type Receipt = oneshot::Receiver<Result<(), String>>;
pub(super) struct Dialog {
    list: bool,
    choices: bool,
    item: Option<Question>,
    focus: Option<String>,
    draft: Draft,
    posting: Option<Receipt>,
    sending_others: bool,
    saved: bool,
    error: Option<String>,
    dismiss: bool,
}

impl Dialog {
    fn toggle(&mut self, answer: String) {
        self.draft.choice = (self.draft.choice.as_ref() != Some(&answer)).then_some(answer);
        self.dismiss = false;
        self.error = None;
    }
}

fn staged(q: &Question) -> bool {
    q.decision().is_some_and(|d| d.draft.is_some())
}

#[derive(Default)]
struct Batch {
    total: usize,
    saved: usize,
    waiting: usize,
}

impl Batch {
    fn for_question(s: &State, q: &Question) -> Self {
        let mut batch = Self::default();
        if !q.decision().is_some_and(|t| t.batching) || q.agent.is_none() {
            return batch;
        }
        for other in s.attention.questions.iter().filter(|other| other.agent == q.agent) {
            if other.decision().is_some_and(|t| matches!(t.state.as_str(), "open" | "follow_up")) {
                batch.total += 1;
                batch.saved += usize::from(staged(other));
                batch.waiting += usize::from(waiting(other));
            }
        }
        batch
    }

    fn primary(&self, q: &Question, small: bool) -> (&'static str, String) {
        if self.total <= 1 {
            return (if self.total == 1 { "finish" } else { "send" },
                if small { "Answer" } else { "Send answer" }.into());
        }
        if self.saved + usize::from(!staged(q)) == self.total {
            ("finish", if small { format!("Send {}", self.total) } else { format!("Send {} answers", self.total) })
        } else {
            let last = self.saved + self.waiting + usize::from(!staged(q)) == self.total;
            ("stage", if small || last { "Save" } else { "Save & next" }.into())
        }
    }
}

fn waiting(q: &Question) -> bool {
    q.decision().is_some_and(|d| d.state != "open")
}
fn current_session(s: &State, q: &Question) -> bool {
    s.snapshot.selected.as_ref() == Some(&q.target)
        && q.agent.as_ref().is_none_or(|id| {
            s.active_terminal_agent(&q.target).is_some_and(|agent| &agent.id == id)
        })
}

fn queue(s: &State) -> Vec<&Question> {
    let mut items: Vec<_> = s
        .attention
        .questions
        .iter()
        .filter(|q| q.kind != "reply")
        .collect();
    items.sort_by_key(|q| {
        // Only promote actionable requests. Saved replies stay behind all ready work.
        let pending = waiting(q);
        (
            pending,
            !pending && !current_session(s, q),
            staged(q),
            !q.decision().is_some_and(|d| d.blocking),
            q.created,
            &q.id,
        )
    });
    items
}
pub(crate) fn ready(s: &State) -> usize {
    s.attention
        .questions
        .iter()
        .filter(|q| q.kind != "reply" && !waiting(q))
        .count()
}
fn show(s: &mut State, tx: &mut Tx, item: Option<Question>) {
    let focus = match s.decisions.take() {
        Some(d) => remember(s, d),
        None => tx.focused().map(str::to_owned),
    };
    let draft = item
        .as_ref()
        .and_then(identity)
        .and_then(|id| s.decision_drafts.remove(&id))
        .or_else(|| item.as_ref().and_then(Draft::restore))
        .unwrap_or_default();
    s.decisions = Some(Dialog {
        list: false,
        choices: false,
        item,
        focus,
        draft,
        posting: None,
        sending_others: false,
        saved: false,
        error: None,
        dismiss: false,
    });
    tx.focus_when_shown(CLOSE, tx.by_keys());
}
pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    show(s, tx, queue(s).first().copied().cloned());
}
pub(crate) fn select(s: &mut State, tx: &mut Tx, id: &str) -> bool {
    let Some(q) = s
        .attention
        .questions
        .iter()
        .find(|q| q.id == id && q.decision().is_some())
        .cloned()
    else {
        return false;
    };
    show(s, tx, Some(q));
    true
}
/// Opens a decision with one option already chosen, ready to send, so a shortcut such as
/// Chat's decision card still answers through the dialog that shows delivery and errors.
pub(crate) fn choose(s: &mut State, tx: &mut Tx, id: &str, group: usize, option: usize) -> bool {
    if !select(s, tx, id) {
        return false;
    }
    let Some(d) = &mut s.decisions else { return false };
    let Some(opt) = d
        .item
        .as_ref()
        .and_then(|q| q.details.as_ref())
        .and_then(|info| info.groups.get(group))
        .and_then(|g| g.options.get(option))
    else {
        return true;
    };
    d.draft.choice = Some(format!("{} - {}", opt.label, opt.text));
    d.dismiss = false;
    d.error = None;
    tx.focus_when_shown("decision-send", tx.by_keys());
    true
}
pub(super) fn close(s: &mut State, tx: &mut Tx) {
    if let Some(d) = s.decisions.take() {
        tx.focus_when_shown(
            remember(s, d).as_deref().unwrap_or("terminal"),
            tx.by_keys(),
        );
    }
}
fn cycle(s: &mut State, tx: &mut Tx, forward: bool) {
    let items = queue(s);
    let Some(i) = items
        .iter()
        .position(|q| Some(*q) == s.decisions.as_ref().and_then(|d| d.item.as_ref()))
    else {
        return open(s, tx);
    };
    let n = items.len();
    show(
        s,
        tx,
        Some(items[(i + if forward { 1 } else { n - 1 }) % n].clone()),
    );
}
fn send(s: &mut State, tx: &mut Tx, action: &'static str) {
    let Some(d) = &mut s.decisions else { return };
    let Some(q) = d.item.as_ref() else { return };
    if d.posting.is_some() || d.saved || !s.attention.questions.contains(q) {
        return;
    }
    if action == "dismiss" && !d.dismiss {
        d.dismiss = true;
        return;
    }
    let body = d.draft.body(match action {
        "stage" | "now" | "finish" => "send",
        _ => action,
    });
    if matches!(action, "send" | "ask" | "stage" | "finish") && body.is_empty() {
        d.error = Some(if action == "ask" {
            "Write a follow-up question first."
        } else {
            "Choose an option or write an answer first."
        }.into());
        return;
    }
    let Some(worker) = &s.server_worker else {
        d.error = Some("Server unavailable.".into());
        return;
    };
    if matches!(action, "finish" | "now") && s.attention.questions.iter().any(|other| {
        other.agent == q.agent && other.id != q.id && staged(other)
            && identity(other).and_then(|key| s.decision_drafts.get(&key))
                .is_some_and(|draft| draft.body("send") != other.decision().unwrap().draft.as_ref().unwrap().answer)
    }) {
        d.error = Some("Save your edits to the other answers before sending.".into());
        return;
    }
    d.sending_others = action == "now" && body.is_empty();
    match worker.respond(q, action, body, d.draft.choice.as_deref(), &s.attention.questions) {
        Ok(rx) => {
            d.posting = Some(rx);
            d.error = None;
            tx.wake_after(Duration::from_millis(100));
        }
        Err(e) => d.error = Some(e.to_string()),
    }
}
pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !s.decision_drafts.is_empty() {
        s.decision_drafts.retain(|(id, agent, rev), draft| {
            s.attention.questions.iter().any(|q| {
                &q.id == id
                    && q.agent.as_ref() == Some(agent)
                    && q.decision().is_some_and(|v| v.revision == *rev && v.draft.as_ref().map(|a| &a.token) == draft.source.as_ref())
            })
        });
    }
    let Some(d) = &mut s.decisions else {
        return false;
    };
    if d.list && s.attention.questions.iter().any(|q| q.kind != "reply") {
        return false;
    }
    if d.list {
        open(s, tx);
        return true;
    }
    let mut changed = false;
    if let Some(rx) = &mut d.posting {
        match rx.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => {
                tx.wake_after(Duration::from_millis(100));
                return false;
            }
            Ok(Ok(())) => d.saved = !d.sending_others,
            Ok(Err(e)) => d.error = Some(e),
            Err(_) => {
                d.error = Some("Delivery uncertain. Check the session before retrying.".into())
            }
        }
        d.posting = None;
        changed = true;
    }
    let current = d
        .item
        .as_ref()
        .and_then(|old| s.attention.questions.iter().find(|q| q.id == old.id));
    if current != d.item.as_ref()
        || (current.is_none() && s.attention.questions.iter().any(|q| q.kind != "reply"))
    {
        if !d.saved && !d.draft.is_empty() && !d.item.as_ref().is_some_and(|old|
            old.decision().and_then(|v| v.draft.as_ref()).is_some_and(|saved| saved.answer == d.draft.body("send"))
        ) {
            return changed;
        }
        if let (Some(old), Some(new)) = (&d.item, current)
            && identity(old).is_some()
            && identity(old) == identity(new)
            && waiting(new)
        {
            d.item = Some(new.clone());
            d.saved = false;
            return true;
        }
        if d.saved && let Some(saved) = current.filter(|q| staged(q)) {
            let owner = saved.agent.clone();
            let next = queue(s).into_iter().find(|q| q.agent == owner && q.decision().is_some()
                && !waiting(q) && !staged(q)).cloned().or_else(|| current.cloned());
            show(s, tx, next);
            return true;
        }
        let updated = current.cloned();
        if let Some(q) = updated
            .filter(|q| !q.decision().is_some_and(|v| v.state == "answered") || ready(s) == 0)
        {
            show(s, tx, Some(q))
        } else {
            open(s, tx)
        }
        return true;
    }
    changed
}
fn jump(s: &mut State, tx: &mut Tx) {
    let Some(q) = s.decisions.as_ref().and_then(|d| d.item.clone()) else {
        return;
    };
    if !s.attention.questions.contains(&q) || terminal_for(s, &q.target).is_none() {
        return;
    }
    close(s, tx);
    crate::command_ui::navigation::command(s, tx);
    s.open_terminal(&q.target, tx);
    if s.snapshot.selected.as_ref() == Some(&q.target) {
        s.hide_report();
        tx.focus_when_shown("terminal", true);
    }
}
fn question_title(value: &str) -> El {
    text(value)
        .font(font(18., 650.).lh(23.))
        .color(color(theme::TEXT))
        .wrap_anywhere()
}

fn paragraph(value: &str) -> El {
    text(value)
        .font(font(15., 400.))
        .color(color(theme::TEXT))
        .wrap()
}
fn caption(value: &str) -> El {
    text(value)
        .font(type_scale::control())
        .color(color(theme::MUTED))
        .wrap()
}
fn origin(s: &State, q: &Question, width: f32) -> El {
    let owner = s
        .attention
        .agents
        .iter()
        .find(|a| Some(&a.id) == q.agent.as_ref() && a.target == q.target);
    let title = owner
        .map(|a| a.title.as_str())
        .filter(|name| !name.is_empty())
        .or_else(|| terminal_for(s, &q.target).map(|block| block.display_name()))
        .filter(|name| !name.is_empty())
        .unwrap_or(&q.target.session);
    let status = match q.decision() {
        None if q.kind == "approval" => "Approval in terminal",
        None => "In terminal",
        Some(v) if v.draft.is_some() => "Saved · not sent",
        Some(v) if v.delivery.as_deref() == Some("queued") => "Queued for delivery",
        Some(v) if v.state == "answered" => "Awaiting acknowledgement",
        Some(v) if v.state == "follow_up" => "Awaiting reply",
        Some(v) if v.blocking => "Blocking",
        _ => "Open",
    };
    let (scope, tone) = if current_session(s, q) {
        ("This session", theme::LINK)
    } else {
        ("Other session", theme::WORKING)
    };
    let detail = match owner {
        Some(a) => format!("{} · {status}", a.provider.name()),
        None => status.to_owned(),
    };
    let mut line = row()
        .items_center()
        .gap(8.)
        .help(format!("{scope} · {title} · {detail}"))
        .child(
            text(scope)
                .key(format!("decision-scope-{}", q.id))
                .font(type_scale::emphasis())
                .color(color(tone))
                .fill(color(theme::PANEL))
                .px(7.)
                .py(3.)
                .radius(5.)
                .shrink_by(0.),
        )
        .child(
            text(title)
                .font(type_scale::section())
                .color(color(theme::TEXT))
                .min_w(0.)
                .grow(1.)
                .truncate(),
        );
    if width >= 440. {
        let summary = if width >= 640. {
            detail.as_str()
        } else if waiting(q) {
            "Waiting"
        } else if q.kind == "approval" {
            "Approval"
        } else {
            status
        };
        line = line.child(
            text(summary)
                .font(type_scale::control())
                .color(color(theme::MUTED))
                .shrink_by(0.),
        );
    }
    line
}

fn open_discussion_link(s: &mut State, url: &str, tx: &mut Tx) {
    if collie_protocol::reference::Reference::parse(url).is_some() {
        close(s, tx);
        if s.decisions.is_none() {
            crate::command_ui::references::open(s, url, tx);
        }
        return;
    }
    let result = collie::terminal_screen::WebLink::parse(url)
        .filter(|link| !link.is_file())
        .ok_or_else(|| "Open this link in the original session.".to_owned())
        .and_then(|link| crate::terminal::links::open_outside(&link, tx));
    if let Err(error) = result && let Some(dialog) = &mut s.decisions {
        dialog.error = Some(error);
    }
}

pub(super) fn view(s: &State, bounds: [f32; 4], touch: bool) -> Option<El> {
    let d = s.decisions.as_ref()?;
    let items = queue(s);
    let pos = items.iter().position(|q| Some(*q) == d.item.as_ref());
    let busy = d.posting.is_some() || d.saved;
    let short = bounds[3] < 500.;
    let title = if bounds[2] < 540. {
        "Decisions".to_owned()
    } else {
        let pending = ready(s);
        let waiting = items.len() - pending;
        if waiting > 0 {
            format!("Decisions · {pending} ready · {waiting} waiting")
        } else {
            format!("Decisions · {pending} ready")
        }
    };
    let mut head = controls::dialog_header(title, short || bounds[2] < 375., touch);
    if !d.list && items.len() > 1 {
        head = head.child(
            controls::icon_button(
                "decision-list",
                "All decisions",
                controls::ActionIcon::List,
                touch,
                |s, tx| {
                    if let Some(d) = &mut s.decisions {
                        d.list = true;
                        tx.focus_when_shown(CLOSE, true);
                    }
                },
            )
            .disabled(busy),
        );
        if let Some(i) = pos.filter(|_| bounds[2] > 375.) {
            let pager = row()
                .key("decision-pager")
                .items_center()
                .shrink_by(0.)
                .radius(6.)
                .fill(color(theme::PANEL))
                .child(
                    controls::icon_button(
                        "decision-prev",
                        "Previous decision",
                        controls::ActionIcon::PreviousPage,
                        touch,
                        |s, tx| cycle(s, tx, false),
                    )
                    .disabled(busy),
                )
                .child(
                    text(format!("{} / {}", i + 1, items.len()))
                        .font(type_scale::control())
                        .color(color(theme::TEXT))
                        .shrink_by(0.),
                )
                .child(
                    controls::icon_button(
                        "decision-next",
                        "Next decision",
                        controls::ActionIcon::NextPage,
                        touch,
                        |s, tx| cycle(s, tx, true),
                    )
                    .disabled(busy),
                );
            head = head.child(pager);
        }
        if !touch {
            head = head.child(rune::el().key("decision-close-gap").w(6.));
        }
    }
    head = head.child(controls::close_button(CLOSE, touch, close));
    let mut discussion = false;
    let mut tabs = col().w_full().shrink_by(0.);
    let mut body = col()
        .w_full()
        .gap(if short { 6. } else { 12. })
        .padding(if short { 10. } else { 18. })
        .shrink_by(0.);
    let mut foot = col()
        .w_full()
        .gap(if short { 4. } else { 8. })
        .px(12.)
        .py(if short { 6. } else { 12. })
        .shrink_by(0.);
    let mut buttons = row()
        .w_full()
        .items_center()
        .gap(if bounds[2] < 375. { 1. } else { 6. });
    let small = bounds[2] < 540.;
    let mut key = "decision-empty".to_owned();
    if s.server_error.is_some() {
        body = body
            .child(controls::Feedback::Warning.row("Updates delayed. Check the server connection."))
    }
    if d.list && !items.is_empty() {
        key = "decision-index".to_owned();
        for q in items {
            let id = q.id.clone();
            body = body.child(
                col()
                    .w_full()
                    .gap(6.)
                    .key(format!("item-{id}"))
                    .child(
                        row()
                            .w_full()
                            .items_center()
                            .gap(8.)
                            .child(origin(s, q, bounds[2] - 80.).grow(1.).min_w(0.))
                            .child(chrome_button(
                                &format!("choose-{id}"),
                                "View",
                                true,
                                move |s, tx| {
                                    let item =
                                        s.attention.questions.iter().find(|q| q.id == id).cloned();
                                    if item.is_some() {
                                        show(s, tx, item);
                                    }
                                },
                            )),
                    )
                    .child(paragraph(&q.body))
                    .child(divider()),
            );
        }
    } else if let Some(q) = &d.item {
        key = format!(
            "decision-content-{}-{}",
            q.id,
            q.decision().map_or(0, |v| v.revision)
        );
        discussion = !d.choices && q.decision().is_some_and(|v| !v.messages.is_empty());
        // Keep the destination visible while reading long choices or a discussion.
        tabs = tabs.child(
            origin(s, q, bounds[2])
                .w_full()
                .px(if short { 10. } else { 18. })
                .pt(if short { 4. } else { 10. }),
        );
        if discussion {
            tabs = tabs.child(
                text(&q.body)
                    .key("decision-current-question")
                    .font(font(if small { 14. } else { 17. }, 600.))
                    .color(color(theme::TEXT))
                    .truncate()
                    .px(18.)
                    .pt(8.),
            );
        }
        // Claude joins the group headings into the body. Preserve any distinct preamble.
        let repeated = q.details.as_ref().is_some_and(|info| {
            !info.groups.is_empty()
                && info
                    .groups
                    .iter()
                    .map(|g| g.heading.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
                    .trim()
                    == q.body.trim()
        });
        if !discussion && !repeated {
            let mut title = question_title(&q.body);
            if short {
                title = title.font(font(16., 650.).lh(20.));
            }
            body = body.child(title);
        }
        let editable = q.decision().is_some() && !waiting(q) && pos.is_some() && !busy;
        if let Some(thread) = q.decision().filter(|v| !v.messages.is_empty()) {
            let options = q
                .details
                .iter()
                .flat_map(|info| &info.groups)
                .flat_map(|g| &g.options);
            let count = options.clone().count();
            let title = if count == 0 {
                "Details".to_owned()
            } else {
                format!("Choices · {count}")
            };
            let mut bar = row()
                .key("decision-tabs")
                .w_full()
                .items_center()
                .gap(6.)
                .px(12.)
                .py(6.)
                .child(chrome_button(
                    "decision-thread",
                    "Discussion",
                    discussion,
                    |s, _| {
                        if let Some(d) = &mut s.decisions {
                            d.choices = false;
                        }
                    },
                ))
                .child(chrome_button(
                    "decision-choices",
                    &title,
                    !discussion,
                    |s, _| {
                        if let Some(d) = &mut s.decisions {
                            d.choices = true;
                        }
                    },
                ));
            if let Some(opt) = options.into_iter().find(|o| o.recommended) {
                bar = bar.child(rune::el().grow(1.)).child(
                    row()
                        .items_center()
                        .gap(5.)
                        .min_w(0.)
                        .child(reading::recommendation_star())
                        .child(
                            text(&opt.label)
                                .font(type_scale::emphasis())
                                .color(color(theme::TEXT))
                                .truncate(),
                        ),
                );
            }
            tabs = tabs.child(bar).child(divider());
            if discussion {
                key.push_str("-discussion");
                let width = (bounds[2] - 2. * OVERLAY_PAD).min(DIALOG_WIDTH);
                let view = ConversationView::new(width, touch);
                body = conversation::rows(body);
                for (i, msg) in thread.messages.iter().enumerate() {
                    let user = msg.role == "user";
                    let card = conversation::card(
                        format!("decision-message-{i}"),
                        if user { "You" } else { "Agent" },
                    );
                    let message = if user {
                        Message::Prompt { text: &msg.text, attachments: None, status: None }
                    } else {
                        // The global inbox can belong to a different host than the active Chat.
                        Message::Reply {
                            markdown: crate::ui::markdown::document(&msg.text)
                                .on_link_tx(open_discussion_link),
                            code_key: format!("decision-code/{}/{i}", q.id),
                        }
                    };
                    let mut entry = view.message(card, message);
                    if !msg.changes.is_empty() {
                        entry = entry.child(caption(&format!("Updated · {}", msg.changes.join(" · "))));
                    }
                    body = body.child(entry);
                }
            }
        }
        if !discussion && let Some(info) = &q.details {
            if q.decision().is_none() && !info.context.is_empty() {
                body = body.child(paragraph(&info.context));
            }
            for (i, group) in info.groups.iter().enumerate() {
                let mut section = col().w_full().gap(10.).shrink_by(0.);
                if !group.heading.is_empty() {
                    let mut heading = row().w_full().gap(10.);
                    if info.groups.len() > 1 {
                        heading = heading.child(
                            text(format!("{:02}", i + 1))
                                .min_w(22.)
                                .font(type_scale::heading())
                                .color(color(theme::LINK)),
                        );
                        if i > 0 {
                            section = section.pt(10.);
                        }
                    }
                    section = section
                        .child(heading.child(question_title(&group.heading).grow(1.).min_w(0.)));
                }
                if q.decision().is_some() {
                    if !group.options.is_empty() {
                        let mut options = col().w_full().gap(5.);
                        for (j, opt) in group.options.iter().enumerate() {
                            options = options.child(reading::choice(
                                &format!("decision-option-{i}-{j}"),
                                opt,
                                d,
                                editable,
                                small,
                            ));
                        }
                        body = body.child(section.child(options));
                    }
                    continue;
                }
                let mut choices = col().w_full().px(14.).radius(7.).fill(color(theme::PANEL));
                for (j, opt) in group.options.iter().enumerate() {
                    if j > 0 {
                        choices = choices.child(divider());
                    }
                    let label = row()
                        .items_center()
                        .gap(6.)
                        .child(
                            text(&opt.label)
                                .font(type_scale::title())
                                .color(color(theme::TEXT))
                                .min_w(0.)
                                .wrap_anywhere(),
                        )
                        .children(opt.recommended.then(reading::recommendation_star));
                    let description = text(&opt.text)
                        .font(font(14., 400.))
                        .color(color(theme::PROSE))
                        .wrap();
                    let choice = if small {
                        col().gap(4.).child(label).child(description)
                    } else {
                        row()
                            .gap(14.)
                            .items_center()
                            .child(label.w(178.).shrink_by(0.))
                            .child(description.grow(1.).min_w(0.))
                    };
                    choices = choices.child(choice.w_full().py(10.));
                }
                if !group.options.is_empty() {
                    section = section.child(choices);
                }
                body = body.child(section);
            }
            if q.decision().is_some() && !info.context.is_empty() {
                body = body.child(
                    col()
                        .w_full()
                        .gap(7.)
                        .pt(3.)
                        .child(
                            text("Context")
                                .font(type_scale::section())
                                .color(color(theme::TEXT)),
                        )
                        .child(reading::prose(&info.context)),
                );
            }
            if let Some(rec) = &info.recommendation {
                body = body.child(paragraph(rec))
            }
        }
        if pos.is_none() {
            body = body
                .child(
                    caption("This request changed or closed. Your draft was not sent.")
                        .key("stale"),
                )
                .child(paragraph(&d.draft.body("send")).key("unsent"));
            buttons = buttons.child(primary_button("decision-refresh", "Return to inbox", open));
        } else {
            if q.decision().is_none() && terminal_for(s, &q.target).is_some() {
                buttons = buttons
                    .child(
                        caption(if small {
                            "Answer in terminal"
                        } else {
                            "Answer in the original terminal"
                        })
                        .min_w(0.)
                        .grow(1.),
                    )
                    .child(primary_button("decision-jump", "Open session", jump));
            } else if terminal_for(s, &q.target).is_some() {
                buttons = buttons.child(controls::secondary_button(
                    "decision-jump",
                    if small { "Session" } else { "Open session" },
                    touch,
                    jump,
                ));
            }
            if editable {
                let batch = Batch::for_question(s, q);
                let (action, label) = batch.primary(q, small);
                if batch.total > 1 {
                    let mut progress = format!("{} of {} saved", batch.saved, batch.total);
                    if batch.waiting > 0 {
                        progress.push_str(&format!(" · {} awaiting reply", batch.waiting));
                    } else if !small {
                        progress.push_str(" · Only visible to you until sent");
                    }
                    let mut bar = row().key("decision-batch").w_full().items_center().gap(6.)
                        .min_h(controls::target_size(touch, 30.))
                        .child(caption(&progress).grow(1.).min_w(0.));
                    if action == "stage" || d.draft.is_empty() {
                        bar = bar.child(controls::secondary_button("decision-now", "Send now", touch,
                            |s, tx| send(s, tx, "now"))
                            .help("Send this answer and all saved answers for this session")
                            .disabled(d.draft.is_empty() && (batch.saved == 0 || staged(q))));
                    }
                    foot = foot.child(bar);
                }
                let placeholder = if d.draft.choice.is_some() {
                    "Add context (optional)…"
                } else {
                    "Write an answer or ask a follow-up…"
                };
                // Enter must never implicitly choose between answering and asking.
                let field = composer::field(FIELD, "Answer or follow-up", placeholder, &d.draft.input)
                    .on_edit(|s: &mut State| {
                        let d = s.decisions.as_mut().unwrap();
                        d.dismiss = false;
                        d.error = None;
                        &mut d.draft.input
                    });
                let height = if short {
                    composer::Height::Fixed
                } else {
                    composer::Height::lines(5)
                };
                foot = foot.child(composer::viewport(field, "decision-editor", height).w_full());
                buttons = buttons
                    .child(controls::secondary_button(
                        "decision-dismiss",
                        if d.dismiss {
                            if small {
                                "Confirm"
                            } else {
                                "Confirm dismissal"
                            }
                        } else {
                            "Dismiss"
                        },
                        touch,
                        |s, tx| send(s, tx, "dismiss"),
                    ))
                    .child(rune::el().grow(1.))
                    .child(controls::secondary_button(
                        "decision-ask",
                        if small { "Ask" } else { "Ask follow-up" },
                        touch,
                        |s, tx| send(s, tx, "ask"),
                    ).disabled(staged(q) && Draft::restore(q).is_some_and(|saved| saved.input.text == d.draft.input.text)))
                    .child(
                        primary_button(
                            "decision-send",
                            &label,
                            move |s, tx| send(s, tx, action),
                        )
                        .h(controls::target_size(touch, 30.)),
                    );
            } else if busy {
                foot = foot.child(caption(if d.saved {
                    "Saved. Refreshing…"
                } else {
                    "Saving…"
                }))
            } else if waiting(q) && q.decision().is_some_and(|t| t.delivery.is_none()) {
                foot = foot.child(caption("Saved before automatic delivery. Notify this agent about all pending responses."));
                buttons = buttons.child(rune::el().grow(1.)).child(primary_button(
                    "decision-notify",
                    "Notify agent",
                    |s, tx| send(s, tx, "notify"),
                ));
            } else if let Some(thread) = q.decision().filter(|_| waiting(q)) {
                let status = match thread.delivery.as_deref() {
                    Some("queued") => match thread.delivery_wait.as_deref() {
                        Some("input") => "Waiting for the agent’s prompt or approval to clear. Collie will retry.",
                        Some("prompt") => "Waiting for an empty terminal input. Collie will retry without changing your draft.",
                        Some("session") => "Collie is checking the connection to this session and will retry.",
                        _ => "Sending to the agent’s terminal…",
                    },
                    Some("notified") => "Delivered to the agent’s terminal. You can close this while you wait.",
                    _ => "Delivery unconfirmed. Open the session and ask the agent to check Collie.",
                };
                foot = foot.child(caption(status).key("decision-delivery"))
            } else if terminal_for(s, &q.target).is_none() {
                body = body.child(caption("Respond in the original terminal."))
            }
        }
    } else {
        body = body.child(paragraph(if !s.attention_loaded {
            "Loading requests…"
        } else {
            "No open questions or approvals."
        }));
    }
    if let Some(err) = &d.error {
        foot = foot.child(controls::Feedback::Warning.row(err))
    }
    let content = if discussion {
        conversation::viewport(&key)
    } else {
        col().key(&key).w_full().min_h(0.).scroll(ScrollSpec { stick_bottom: false })
    };
    let panel = controls::dialog("decision-dialog", "Decision inbox", theme::CHROME)
        .modal_tx(true, close)
        .on_key(move |s: &mut State, event, tx| {
            if tx.focused() == Some(FIELD) {
                return false;
            }
            if !s.decisions.as_ref().is_some_and(|d| d.list)
                && let rune::Key::Text(k) = &event.key
                && !event.mods.cmd
                && !event.mods.ctrl
                && !event.mods.alt
                && !busy
            {
                if matches!(k.as_str(), "j" | "k") {
                    cycle(s, tx, k == "j");
                    return true;
                }
                if let Some(d) = &mut s.decisions
                    && let Some(q) = d
                        .item
                        .as_ref()
                        .filter(|q| q.decision().is_some() && !waiting(q))
                    && let Some(option) = q
                        .details
                        .iter()
                        .flat_map(|i| &i.groups)
                        .flat_map(|g| &g.options)
                        .find(|o| o.label.eq_ignore_ascii_case(k))
                {
                    if !tx.key_repeat() {
                        d.toggle(format!("{} - {}", option.label, option.text));
                    }
                    return true;
                }
                if k == "y"
                    && let Some(id) = s
                        .decisions
                        .as_ref()
                        .and_then(|d| d.item.as_ref())
                        .map(|q| q.id.clone())
                {
                    crate::command_ui::references::copy(
                        s,
                        tx,
                        collie::server_id::server_of(&id),
                        collie_protocol::reference::Entity::Decision(collie::server_id::local(&id)),
                    );
                    return true;
                }
            }
            controls::scroll_key(&key, event, tx)
        })
        .w_full()
        .max_w(DIALOG_WIDTH)
        .max_h((bounds[3] - 24.).max(64.))
        .child(head)
        .child(divider())
        .child(tabs)
        .child(content.shrink().child(body))
        .child(divider())
        .child(foot.child(buttons));
    Some(
        form_overlay("decision-overlay", bounds)
            .padding(OVERLAY_PAD)
            .child(panel),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_context_is_optional_and_follow_ups_never_commit_a_choice() {
        let mut draft = Draft::default();
        assert_eq!(draft.body("send"), "");
        draft.choice = Some("A - Early".into());
        assert!(!draft.is_empty());
        assert_eq!(draft.body("send"), "A - Early");
        assert_eq!(draft.body("ask"), "");
        draft.input = TextEdit::new("  Only for production alerts.\n");
        assert_eq!(draft.body("send"), "A - Early\n\nOnly for production alerts.");
        assert_eq!(draft.body("ask"), "Only for production alerts.");
        assert_eq!(draft.body("dismiss"), "");
        draft.choice = None;
        assert_eq!(draft.body("send"), "Only for production alerts.");
    }
}
