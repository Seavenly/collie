//! The provider owns model availability, reasoning levels and persistence.
//! Keep the live terminal attached only while navigating its /model dialog.
mod screen;
use super::*;
use crate::ui::{
    self,
    controls::{self, ActionIcon},
};
use collie::{hq::Provider, worker::TerminalInput};
use rune::{El, Key};
mod dialog;
pub(crate) use dialog::dialog;
use screen::Menu;

// Claude Code's /model exposes the current level and an ordered arrow
// control. Recheck the live level after each step, including skipped levels.
const CLAUDE_LEVELS: [&str; 5] = ["Low", "Medium", "High", "xHigh", "Max"];

fn level_index(level: &str) -> Option<usize> {
    CLAUDE_LEVELS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(level))
}

enum ModelMove {
    Select(String),
    Page(Key),
}

#[derive(Default)]
pub(super) struct Picker {
    visit: Option<(u64, u64)>,
    waiting: Option<Instant>,
    navigating: bool,
    opened: bool,
    closing: bool,
    // Codex exposes only one list at a time. Keep its models mounted while
    // the live provider is showing the selected model's reasoning levels.
    models: Option<Menu>,
    levels: Option<Menu>,
    requested: Option<ModelMove>,
    dropdown: bool,
    effort_target: Option<(usize, usize)>,
    unavailable: bool,
    menu: Option<Menu>,
    error: Option<&'static str>,
}

pub(crate) fn picking(s: &State) -> bool {
    visible(s) && s.chat.as_ref().is_some_and(|c| c.picker.visit.is_some())
}

fn available(s: &State) -> bool {
    ready(s)
        && blocking(s).is_none()
        && agent(s).is_some_and(|a| {
            a.phase != AgentPhase::Working && !terminal::composer::sending(s, false, &a.target)
        })
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) {
    if !visible(s) || launching(s) || picking(s) {
        return;
    }
    crate::ui::close_expanded_terminal_draft(s, tx);
    index::panel(s, Panel::None, tx);
    tx.focus_when_shown("model-dialog", false);
    s.chat.as_mut().unwrap().picker = Picker {
        visit: Some((s.snapshot.connection_epoch, s.selection_request)),
        waiting: Some(Instant::now()),
        ..Default::default()
    };
    tx.wake_after(Duration::ZERO);
}

fn current(s: &State) -> bool {
    picking(s)
        && available(s)
        && s.chat.as_ref().is_some_and(|c| {
            c.picker.visit == Some((s.snapshot.connection_epoch, s.selection_request))
        })
}

fn screen(s: &State) -> Option<(Option<Menu>, bool)> {
    let a = agent(s)?;
    let f = s
        .snapshot
        .frame
        .as_ref()
        .filter(|f| f.live_for(&a.target) && !f.reading_history)?;
    let text = f.contents();
    Some((
        screen::parse(a.provider, &f.logical_contents()),
        screen::prompt(a.provider, f, &text),
    ))
}

fn fail(s: &mut State, message: &'static str) -> bool {
    let p = &mut s.chat.as_mut().unwrap().picker;
    p.waiting = None;
    p.menu = None;
    p.error = Some(message);
    true
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !picking(s) {
        return false;
    }
    let p = &s.chat.as_ref().unwrap().picker;
    if p.error.is_some() {
        return false;
    }
    if !current(s) {
        return fail(
            s,
            "Model controls need an idle, connected task. Check the task before trying again.",
        );
    }
    if let Some(start) = p.waiting {
        if start.elapsed() > Duration::from_secs(5) {
            return fail(
                s,
                "Couldn’t read the model picker. Check the prompt in Terminal.",
            );
        }
        tx.wake_after(Duration::from_millis(100));
    }
    let Some((menu, prompt)) = screen(s) else {
        return false;
    };
    if let Some(menu) = menu {
        let unchanged = Some(&menu) == p.menu.as_ref();
        if unchanged {
            // An arrow at the limit can leave the provider screen unchanged.
            if !p.navigating
                || !p
                    .waiting
                    .is_some_and(|at| at.elapsed() >= Duration::from_millis(750))
            {
                return false;
            }
        }
        let p = &mut s.chat.as_mut().unwrap().picker;
        p.opened = true;
        let advanced_back = p
            .menu
            .as_ref()
            .is_some_and(|old| old.title == "Advanced Reasoning")
            && !menu.is_model_list()
            && p.requested.is_some();
        let same_model = p
            .models
            .as_ref()
            .is_some_and(|old| old.selected == menu.selected && old.options == menu.options);
        if menu.is_model_list() {
            if !same_model {
                p.unavailable = false;
            }
            if p.dropdown {
                tx.scroll_into_view_in("model-menu", format!("model-option-{}", menu.selected));
            }
            p.models = Some(menu.clone());
        } else {
            p.levels = Some(menu.clone());
        }
        let models = menu.models;
        p.menu = Some(menu);
        p.waiting = None;
        p.navigating = false;
        if p.closing || advanced_back {
            act(s, tx, Key::Escape);
        } else if let Some((from, target)) = p.effort_target.take() {
            if same_model
                && let Some(index) = p
                    .menu
                    .as_ref()
                    .and_then(|m| m.effort.as_deref())
                    .and_then(level_index)
            {
                if index != target {
                    if (from < index && index < target) || (target < index && index < from) {
                        step_effort(s, tx, index, target);
                    } else {
                        p.unavailable = true;
                    }
                }
            }
        } else if models {
            // Only the verified "enter select" model menu is safe to advance
            // automatically. Effort menus require an explicit session Apply.
            let m = p.models.as_ref().unwrap();
            match p.requested.take() {
                Some(ModelMove::Page(key)) => act(s, tx, key),
                Some(ModelMove::Select(name)) if m.options[m.selected] != name => {
                    let Some(i) = m
                        .options
                        .iter()
                        .position(|n| n == &name)
                        .filter(|_| !unchanged)
                    else {
                        return fail(s, "The available models changed. Reopen the picker.");
                    };
                    let key = if i < m.selected { Key::Up } else { Key::Down };
                    p.requested = Some(ModelMove::Select(name));
                    act(s, tx, key);
                }
                _ => act(s, tx, Key::Enter),
            }
        }
        return true;
    }
    if !p.opened && prompt {
        // This is a provider command, never a transcript message or a draft.
        let (reply, _) = tokio::sync::oneshot::channel();
        if !terminal::compact_input(s, false, tx, TerminalInput::Submit("/model".into(), reply)) {
            return fail(s, "Couldn’t send /model. Check your connection.");
        }
        s.chat.as_mut().unwrap().picker.opened = true;
        return true;
    }
    if p.menu.is_some() && prompt {
        dismiss(s, tx);
        return true;
    }
    if p.waiting.is_none() {
        s.chat.as_mut().unwrap().picker.waiting = Some(Instant::now());
        tx.wake_after(Duration::from_millis(100));
        return true;
    }
    false
}

fn change_model(s: &mut State, tx: &mut Tx, change: ModelMove) {
    if !current(s) {
        return;
    }
    let p = &s.chat.as_ref().unwrap().picker;
    if p.waiting.is_some()
        || p.closing
        || !p.models.as_ref().is_some_and(|m| m.models)
        || p.menu.as_ref().is_none_or(Menu::is_model_list)
        || screen(s).and_then(|v| v.0).as_ref() != p.menu.as_ref()
    {
        return;
    }
    s.chat.as_mut().unwrap().picker.requested = Some(change);
    act(s, tx, Key::Escape);
}

fn step_effort(s: &mut State, tx: &mut Tx, from: usize, target: usize) {
    let p = &mut s.chat.as_mut().unwrap().picker;
    p.effort_target = Some((from, target));
    p.unavailable = false;
    act(s, tx, if from < target { Key::Right } else { Key::Left });
}

fn act(s: &mut State, tx: &mut Tx, key: Key) {
    if !current(s) {
        return;
    }
    let p = &s.chat.as_ref().unwrap().picker;
    let Some(menu) = p.menu.as_ref() else { return };
    if p.waiting.is_some() || screen(s).and_then(|v| v.0).as_ref() != Some(menu) {
        return;
    }
    let key = match key {
        Key::Enter if !menu.next() => Key::Text("s".into()),
        Key::PageUp if menu.models && menu.above => key,
        Key::PageDown if menu.models && menu.below => key,
        Key::Left | Key::Right if menu.effort.is_none() => return,
        Key::Enter | Key::Escape | Key::Up | Key::Down | Key::Left | Key::Right => key,
        _ => return,
    };
    send_keys(s, tx, key, 1);
}

fn send_keys(s: &mut State, tx: &mut Tx, key: Key, count: usize) {
    let p = &mut s.chat.as_mut().unwrap().picker;
    p.waiting = Some(Instant::now());
    p.navigating = matches!(
        key,
        Key::Left | Key::Right | Key::Up | Key::Down | Key::PageUp | Key::PageDown
    );
    for _ in 0..count {
        terminal::compact_key(s, false, key.clone().into(), tx);
    }
    tx.wake_after(Duration::from_millis(80));
}

fn dismiss(s: &mut State, tx: &mut Tx) {
    s.chat.as_mut().unwrap().picker = Picker::default();
    tx.focus_when_shown(LOG, false);
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    if !picking(s) {
        return;
    }
    let p = &mut s.chat.as_mut().unwrap().picker;
    if p.dropdown && p.error.is_none() {
        dialog::close_dropdown(s, tx);
    } else if p.error.is_some() || !p.opened || s.demo {
        dismiss(s, tx);
    } else {
        p.closing = true;
        act(s, tx, Key::Escape);
    }
}

#[cfg(feature = "desktop")]
pub(super) fn proof(
    rt: &mut rune::Runtime<State>,
    dir: &std::path::Path,
    provider: &str,
) -> anyhow::Result<()> {
    use crate::proof::{screenshot, tap, wait};
    use anyhow::Context;
    let selected = |s: &State, i| {
        s.chat.as_ref().is_some_and(|c| {
            c.picker.waiting.is_none() && c.picker.models.as_ref().is_some_and(|m| m.selected == i)
        })
    };
    wait(rt, |s| selected(s, 0)).with_context(|| {
        format!(
            "Read live model list ({:?}), fixture screen {:?}",
            rt.state.chat.as_ref().and_then(|c| c.picker.error),
            rt.state
                .snapshot
                .frame
                .as_ref()
                .map(|f| f.logical_contents())
        )
    })?;
    for _ in 0..8 {
        crate::proof::step(rt);
    }
    let closed = rt
        .presented("model-dialog")
        .context("Closed model dialog")?
        .0;
    tap(rt, "model-dropdown")?;
    for _ in 0..8 {
        crate::proof::step(rt);
    }
    anyhow::ensure!(
        rt.presented("model-dialog").context("Open model dialog")?.0 == closed,
        "Opening the model menu moved or resized the dialog"
    );
    let ([x, y, w, h], _) = rt.presented("model-dropdown").context("Model field")?;
    let ([mx, my, mw, mh], _) = rt.presented("model-menu").context("Model menu")?;
    anyhow::ensure!(
        (mx - x).abs() < 0.5 && (mw - w).abs() < 0.5 && (my >= y + h || my + mh <= y),
        "Field {x} {y} {w} {h}, menu {mx} {my} {mw} {mh}"
    );
    screenshot(rt, &dir.join("model-versions.png"))?;
    rt.key(Key::Escape.into());
    crate::proof::step(rt);
    anyhow::ensure!(rt.find("model-menu").is_none() && rt.find("model-dialog").is_some());
    tap(rt, "model-dropdown")?;
    tap(rt, "model-close")?;
    anyhow::ensure!(
        rt.find("model-menu").is_none() && rt.find("model-dialog").is_some(),
        "Outside press must dismiss only the dropdown"
    );
    tap(rt, "model-dropdown")?;
    if provider == "claude" {
        let models = rt
            .state
            .chat
            .as_ref()
            .unwrap()
            .picker
            .models
            .as_ref()
            .unwrap();
        anyhow::ensure!(models.options[1..3] == ["Opus 5.6", "Opus 5.5"]);
        rt.set_viewport((256., 760.), 1.);
        for _ in 0..8 {
            crate::proof::step(rt);
        }
        screenshot(rt, &dir.join("model-overflow.png"))?;
        rt.set_viewport((390., 800.), 1.);
        for _ in 0..8 {
            crate::proof::step(rt);
        }
    } else {
        tap(rt, "model-next")?;
        wait(rt, |s| {
            selected(s, 0)
                && s.chat
                    .as_ref()
                    .unwrap()
                    .picker
                    .models
                    .as_ref()
                    .unwrap()
                    .above
        })
        .context("Next page of models")?;
    }
    tap(rt, "model-option-1")?;
    wait(rt, |s| selected(s, 1)).context("Select model")?;
    for _ in 0..12 {
        crate::proof::step(rt);
    }
    anyhow::ensure!(rt.find("model-current").is_none() && rt.find("model-level-2").is_some());
    screenshot(rt, &dir.join("model.png"))?;
    tap(rt, "model-level-2")?;
    wait(rt, |s| {
        selected(s, 1)
            && s.chat
                .as_ref()
                .and_then(|c| c.picker.menu.as_ref())
                .is_some_and(|m| {
                    if provider == "codex" {
                        !m.models && m.selected == 2
                    } else {
                        m.effort.as_deref() == Some("High")
                    }
                })
    })
    .context("Change effort")?;
    for _ in 0..12 {
        crate::proof::step(rt);
    }
    let ([_, top, width, height], _) = rt.presented("model-dialog").context("Model dialog")?;
    let (x, y) = rt.find("model-confirm").context("Apply action")?;
    let (cx, cy) = rt.find("model-dialog").context("Dialog centre")?;
    anyhow::ensure!(
        width <= 421. && height < 400. && x > cx && y > cy && y < top + height,
        "Expected a compact picker with Apply in its footer"
    );
    anyhow::ensure!(
        rt.find("compact-terminal-input").is_some(),
        "Composer unmounted"
    );
    screenshot(rt, &dir.join("effort.png"))?;
    tap(rt, "model-confirm")?;
    wait(rt, |s| visible(s) && !picking(s)).context("Apply without leaving Chat")
}
