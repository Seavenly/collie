//! The provider lists its models and effort levels through Collie Server,
//! which asks it directly at startup. Applying a choice restarts the
//! conversation with launch flags. Never read or drive the terminal here.
use super::*;
use crate::ui::{
    self,
    controls::{self, ActionIcon},
};
use collie_protocol::chat::{ModelCatalog, ModelChoice, ModelOption};
use rune::{El, Key};
use std::sync::mpsc::TryRecvError;
mod dialog;
pub(crate) use dialog::dialog;

type Pending<T> = std::sync::mpsc::Receiver<Result<T, String>>;

#[derive(Default)]
pub(super) struct Picker {
    visit: Option<u64>,
    agent: String,
    loading: Option<Pending<ModelCatalog>>,
    catalog: Option<ModelCatalog>,
    model: usize,
    effort: Option<String>,
    dropdown: bool,
    applying: Option<Pending<crate::backend::Target>>,
    /// The terminal the restart replaces, and its draft, kept aside because
    /// Collie forgets the drafts of terminals that have closed.
    replacing: Option<(crate::backend::Target, Option<rune::TextEdit>)>,
    /// The restarted terminal, until Collie lists it and the draft can move.
    landing: Option<(crate::backend::Target, Instant)>,
    chosen: Option<status::Chosen>,
    error: Option<String>,
}

impl Picker {
    fn option(&self) -> Option<&ModelOption> {
        self.catalog.as_ref()?.models.get(self.model)
    }

    fn choice(&self) -> Option<ModelChoice> {
        Some(ModelChoice {
            model: self.option()?.id.clone(),
            effort: self.effort.clone(),
        })
    }

    fn changed(&self) -> bool {
        self.catalog
            .as_ref()
            .is_some_and(|c| self.choice().is_some_and(|choice| choice != c.choice))
    }

    fn busy(&self) -> bool {
        self.loading.is_some() || self.restarting()
    }

    pub(super) fn restarting(&self) -> bool {
        self.applying.is_some() || self.landing.is_some()
    }

    /// Chat reopened on the restarted conversation's new terminal.
    pub(super) fn resume(self, visit: u64) -> Self {
        Self {
            visit: Some(visit),
            ..self
        }
    }
}

pub(crate) fn picking(s: &State) -> bool {
    visible(s) && s.chat.as_ref().is_some_and(|c| c.picker.visit.is_some())
}

/// A restart must not interrupt a turn or a message on its way.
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
    let Some(id) = agent(s).map(|a| a.id.clone()) else {
        return;
    };
    crate::ui::close_expanded_terminal_draft(s, tx);
    index::panel(s, Panel::None, tx);
    tx.focus_when_shown("model-dialog", false);
    let loading = s.server_worker.as_ref().and_then(|w| w.models(&id).ok());
    let error = loading
        .is_none()
        .then(|| "Model choices need a connection to Collie Server.".to_owned());
    s.chat.as_mut().unwrap().picker = Picker {
        visit: Some(s.selection_request),
        agent: id,
        loading,
        error,
        ..Default::default()
    };
    tx.wake_after(Duration::ZERO);
}

// A restart moves the conversation to a new terminal, so follow the
// selected conversation rather than its terminal.
fn current(s: &State) -> bool {
    s.chat.as_ref().is_some_and(|c| {
        c.picker.visit == Some(s.selection_request)
            && agent(s).is_some_and(|a| a.id == c.picker.agent)
    })
}

fn receive<T>(pending: &mut Option<Pending<T>>, tx: &mut Tx) -> Option<Result<T, String>> {
    let result = match pending.as_ref()?.try_recv() {
        Err(TryRecvError::Empty) => {
            tx.wake_after(Duration::from_millis(40));
            return None;
        }
        Err(TryRecvError::Disconnected) => Err("Couldn’t reach Collie Server.".to_owned()),
        Ok(result) => result,
    };
    *pending = None;
    Some(result)
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if !picking(s) {
        return false;
    }
    // Keep the dialog while a restart replaces the terminal under it.
    let restarting = s.chat.as_ref().unwrap().picker.restarting();
    if !restarting && !current(s) {
        dismiss(s, tx);
        return true;
    }
    let p = &mut s.chat.as_mut().unwrap().picker;
    if let Some(result) = receive(&mut p.loading, tx) {
        match result {
            Ok(catalog) => {
                p.model = catalog
                    .models
                    .iter()
                    .position(|m| m.id == catalog.choice.model)
                    .unwrap_or(0);
                p.effort = catalog
                    .choice
                    .effort
                    .clone()
                    .filter(|e| catalog.models[p.model].efforts.iter().any(|l| &l.id == e));
                p.catalog = Some(catalog);
            }
            Err(message) => p.error = Some(message),
        }
        return true;
    }
    if let Some(result) = receive(&mut p.applying, tx) {
        match result {
            Ok(new) => p.landing = Some((new, Instant::now())),
            Err(message) => {
                p.replacing = None;
                p.error = Some(message);
            }
        }
        return true;
    }
    if let Some((new, since)) = p.landing.clone() {
        // Collie drops drafts for terminals it doesn't list yet, so move the
        // draft once the restarted terminal is there.
        if !listed(s, &new) && since.elapsed() < LANDING {
            tx.wake_after(Duration::from_millis(40));
            return false;
        }
        if let Some((old, draft)) = s.chat.as_mut().unwrap().picker.replacing.take()
            && old != new
        {
            carry_draft(s, &old, new, draft);
        }
        let c = s.chat.as_mut().unwrap();
        c.chosen = c.picker.chosen.take();
        dismiss(s, tx);
        return true;
    }
    false
}

/// How long to wait for Collie to list the restarted terminal.
const LANDING: Duration = Duration::from_secs(20);

fn listed(s: &State, target: &crate::backend::Target) -> bool {
    s.snapshot.sessions.iter().any(|session| {
        session.session_id == target.session
            && session.blocks.iter().any(|b| b.block_id == target.block)
    })
}

// The restarted conversation answers in a new terminal. Keep what the user
// was typing unless the new terminal somehow has its own draft.
fn carry_draft(
    s: &mut State,
    old: &crate::backend::Target,
    new: crate::backend::Target,
    kept: Option<rune::TextEdit>,
) {
    if s.compact_drafts
        .get(&new)
        .is_some_and(|d| !d.text.is_empty())
    {
        return;
    }
    let draft = s
        .compact_drafts
        .remove(old)
        .or(kept)
        .filter(|d| !d.text.is_empty());
    if let Some(draft) = draft {
        s.compact_drafts.insert(new.clone(), draft);
        terminal::composer::draft_changed(s, false, old);
        terminal::composer::draft_changed(s, false, &new);
    }
}

fn choose_model(s: &mut State, tx: &mut Tx, index: usize) {
    dialog::close_dropdown(s, tx);
    let p = &mut s.chat.as_mut().unwrap().picker;
    if p.busy() {
        return;
    }
    let Some(option) = p.catalog.as_ref().and_then(|c| c.models.get(index)) else {
        return;
    };
    if p.effort
        .as_ref()
        .is_some_and(|e| !option.efforts.iter().any(|l| &l.id == e))
    {
        p.effort = None;
    }
    p.model = index;
    p.error = None;
}

fn choose_effort(s: &mut State, effort: Option<String>) {
    let p = &mut s.chat.as_mut().unwrap().picker;
    if !p.busy() {
        p.effort = effort;
        p.error = None;
    }
}

fn apply(s: &mut State, tx: &mut Tx) {
    if !picking(s) {
        return;
    }
    let ready = available(s);
    let p = &s.chat.as_ref().unwrap().picker;
    if p.busy() || !p.changed() {
        return;
    }
    let Some(choice) = p.choice() else { return };
    let replacing = agent(s).map(|a| {
        let draft = s
            .compact_drafts
            .get(&a.target)
            .filter(|d| !d.text.is_empty())
            .cloned();
        (a.target.clone(), draft)
    });
    let started = if !ready {
        Err("Wait until the task is idle and connected, then apply.".to_owned())
    } else {
        match s.server_worker.as_ref() {
            Some(w) => w.choose_model(&p.agent, &choice).map_err(|e| e.to_string()),
            None => Err("Model choices need a connection to Collie Server.".to_owned()),
        }
    };
    let c = s.chat.as_mut().unwrap();
    let chosen = c.picker.option().map(|o| status::Chosen {
        model: o.name.clone(),
        effort: choice.effort.clone(),
        before: c.usage.clone(),
    });
    let p = &mut c.picker;
    match started {
        Ok(pending) => {
            p.applying = Some(pending);
            p.chosen = chosen;
            p.replacing = replacing;
            p.error = None;
            tx.wake_after(Duration::ZERO);
        }
        Err(message) => p.error = Some(message),
    }
}

fn dismiss(s: &mut State, tx: &mut Tx) {
    s.chat.as_mut().unwrap().picker = Picker::default();
    tx.focus_when_shown(LOG, false);
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    if !picking(s) {
        return;
    }
    if s.chat.as_ref().unwrap().picker.dropdown {
        dialog::close_dropdown(s, tx);
    } else {
        dismiss(s, tx);
    }
}

#[cfg(feature = "desktop")]
pub(super) fn proof(
    rt: &mut rune::Runtime<State>,
    dir: &std::path::Path,
    unavailable: bool,
) -> anyhow::Result<()> {
    use crate::proof::{screenshot, tap, wait};
    use anyhow::Context;
    fn picker(s: &State) -> Option<&Picker> {
        s.chat.as_ref().map(|c| &c.picker)
    }
    if unavailable {
        // A managed policy that could run hooks at startup means Collie
        // never asks the provider, and says so instead of guessing.
        wait(rt, |s| {
            picker(s).is_some_and(|p| p.error.is_some() && p.catalog.is_none())
        })
        .context("Explain that the models are unavailable")?;
        screenshot(rt, &dir.join("model-unavailable.png"))?;
        tap(rt, "model-close")?;
        return wait(rt, |s| visible(s) && !picking(s)).context("Close without leaving Chat");
    }
    wait(rt, |s| picker(s).is_some_and(|p| p.catalog.is_some())).with_context(|| {
        format!(
            "Read model catalog ({:?})",
            picker(&rt.state).and_then(|p| p.error.clone())
        )
    })?;
    for _ in 0..8 {
        crate::proof::step(rt);
    }
    anyhow::ensure!(
        rt.find("model-confirm").is_some() && !picker(&rt.state).unwrap().changed(),
        "Apply must wait for a change"
    );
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
    rt.set_viewport((256., 760.), 1.);
    for _ in 0..8 {
        crate::proof::step(rt);
    }
    screenshot(rt, &dir.join("model-overflow.png"))?;
    rt.set_viewport((390., 800.), 1.);
    for _ in 0..8 {
        crate::proof::step(rt);
    }
    tap(rt, "model-option-1")?;
    for _ in 0..8 {
        crate::proof::step(rt);
    }
    anyhow::ensure!(
        picker(&rt.state).unwrap().model == 1 && rt.find("model-menu").is_none(),
        "Select a model"
    );
    screenshot(rt, &dir.join("model.png"))?;
    tap(rt, "model-level-2")?;
    for _ in 0..8 {
        crate::proof::step(rt);
    }
    let p = picker(&rt.state).unwrap();
    anyhow::ensure!(p.effort.is_some() && p.changed(), "Choose an effort");
    let ([_, top, width, height], _) = rt.presented("model-dialog").context("Model dialog")?;
    let (x, y) = rt.find("model-confirm").context("Apply action")?;
    let (cx, cy) = rt.find("model-dialog").context("Dialog centre")?;
    anyhow::ensure!(
        width <= 421. && height < 440. && x > cx && y > cy && y < top + height,
        "Expected a compact picker with Apply in its footer"
    );
    anyhow::ensure!(
        rt.find("compact-terminal-input").is_some(),
        "Composer unmounted"
    );
    screenshot(rt, &dir.join("effort.png"))?;
    let old = agent(&rt.state)
        .map(|a| a.target.clone())
        .context("Live task")?;
    tap(rt, "model-confirm")?;
    crate::proof::step(rt);
    screenshot(rt, &dir.join("model-applying.png"))?;
    // A restart closes the terminal, waits for the provider to exit, then
    // for Collie to list the new terminal.
    crate::proof::wait_for(rt, Duration::from_secs(60), true, |s| {
        picker(s).is_none_or(|p| !p.restarting())
    })
    .with_context(|| {
        format!(
            "Apply ({:?})",
            picker(&rt.state).and_then(|p| p.error.clone())
        )
    })?;
    anyhow::ensure!(
        !picking(&rt.state),
        "Apply failed: {:?}",
        picker(&rt.state).and_then(|p| p.error.clone())
    );
    crate::proof::wait_for(rt, Duration::from_secs(30), true, |s| {
        ready(s) && agent(s).is_some_and(|a| a.target != old)
    })
    .context("Chat follows the restarted conversation")
}
