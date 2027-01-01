//! Confirm a snapshot of the exact panes. Archive through Collie Server before stopping
//! shells, then ask Rex to remove the empty Space on the original server.
use super::{Catalog, CommandView, navigation, tabs};
use crate::{
    State, theme,
    ui::{color, controls, danger_button, divider, font, form_overlay, label},
};
use collie::{backend::Target, server_id::server_of, worker::Command};
use rune::{El, ScrollSpec, Tx, col, el, row, text};
use tokio::sync::oneshot;

const CANCEL: &str = "remove-space-cancel";
const CHANGED: &str = "This Space changed. Check its contents and try again.";

#[derive(PartialEq, Eq)]
struct Pane {
    block: String,
    agent: Option<String>,
}

pub(super) struct Removal {
    epoch: u64,
    session: String,
    name: String,
    panes: Vec<Pane>,
    next: usize,
    workspace_enabled: bool,
    pending: Option<oneshot::Receiver<Result<(), String>>>,
    error: Option<String>,
}

fn inventory(s: &State, session: &str, closed: &[Pane]) -> Result<Vec<Pane>, String> {
    let catalog = Catalog::new(s);
    let (space, tabs) = catalog
        .spaces
        .iter()
        .find(|(space, _)| space.session_id == session)
        .ok_or(CHANGED)?;
    if space.blocks.len() != tabs.len() {
        return Err("Move non-terminal panes out of this Space first.".into());
    }
    let mut panes = Vec::new();
    for tab in tabs {
        // Collie Server and Rex publish independently. A closed pane may lose its agent
        // record before its block disappears from the Rex catalog.
        if closed.iter().any(|pane| pane.block == tab.block.block_id) {
            continue;
        }
        let owner = tab.agent;
        if owner.is_none() && !tab.block.warning.is_empty() {
            return Err(format!("Can’t verify “{}”. Reconnect and try again.", tab.title()));
        }
        if owner.is_some_and(|agent| agent.background_viewer) {
            return Err(format!(
                "Close the viewer for “{}” or move it to another Space first. Its background job will keep running.",
                tab.title()
            ));
        }
        if owner.is_none() && (tab.provider.is_some() || tab.group.is_some()) {
            return Err(format!(
                "“{}” can’t be archived. Move it to another Space first.",
                tab.title()
            ));
        }
        panes.push(Pane {
            block: tab.block.block_id.clone(),
            agent: owner.map(|a| a.id.clone()),
        });
    }
    panes.sort_by(|a, b| (a.agent.is_none(), &a.block).cmp(&(b.agent.is_none(), &b.block)));
    Ok(panes)
}

pub(super) fn open(s: &mut State, id: &str, tx: &mut Tx) {
    if s.command.removal.is_some() || CommandView::default_space(s, id) {
        return;
    }
    let Some(space) = s
        .snapshot
        .sessions
        .iter()
        .find(|space| space.session_id == id)
    else {
        return;
    };
    let name = super::task_row::with_server(
        &space.label,
        crate::servers::multiple(s)
            .then(|| crate::servers::name(s, server_of(id)))
            .flatten(),
    );
    let (panes, error) = match inventory(s, id, &[]) {
        Ok(panes) => (panes, None),
        Err(error) => (vec![], Some(error)),
    };
    s.take_active_menu_trigger();
    s.command.removal = Some(Removal {
        epoch: s.snapshot.connection_epoch,
        session: id.into(),
        name,
        panes,
        next: 0,
        pending: None,
        workspace_enabled: s.server_expected(),
        error,
    });
    tx.focus_when_shown(CANCEL, tx.by_keys());
}

impl Removal {
    fn advance(&mut self, s: &State) -> Result<(), String> {
        let id = &self.session;
        if s.snapshot.connection_epoch != self.epoch
            || !tabs::actions::space_online(s, id)
            || CommandView::default_space(s, id)
            || self.workspace_enabled != s.server_expected()
        {
            return Err(CHANGED.into());
        }
        // Acknowledged closes may still be visible until the next catalog update.
        let current = inventory(s, id, &self.panes[..self.next])?;
        if current != self.panes[self.next..] {
            return Err(CHANGED.into());
        }
        if let Some(pane) = current.first()
            && (self.workspace_enabled || pane.agent.is_some())
        {
            let server_api = s
                .server_worker
                .as_ref()
                .filter(|w| w.exact_terminal_close_for(server_of(id)))
                .ok_or("Reconnect to a Collie Server that supports verified archiving.")?;
            let target = Target {
                session: id.clone(),
                block: pane.block.clone(),
            };
            self.pending = Some(
                server_api.close_terminal(&target, s.active_terminal_agent(&target), false)
                    .map_err(|e| e.to_string())?,
            );
        } else {
            let (reply, receive) = oneshot::channel();
            let command = Command::RemoveSpace {
                session: id.clone(),
                shells: current.into_iter().map(|pane| pane.block).collect(),
                reply,
            };
            s.worker
                .as_ref()
                .ok_or(CHANGED)?
                .send_for(self.epoch, command)
                .map_err(|e| e.to_string())?;
            self.next = self.panes.len();
            self.pending = Some(receive);
        }
        Ok(())
    }

    fn start(&mut self, s: &State, tx: &mut Tx) {
        if let Err(error) = self.advance(s) {
            self.error = Some(error);
            tx.focus_when_shown(CANCEL, true);
        }
    }
}

fn confirm(s: &mut State, tx: &mut Tx) {
    if let Some(mut r) = s.command.removal.take() {
        if r.pending.is_none() && r.error.is_none() {
            r.start(s, tx);
        }
        s.command.removal = Some(r);
    }
}

fn cancel(s: &mut State, tx: &mut Tx) {
    if s.command
        .removal
        .as_ref()
        .is_some_and(|r| r.pending.is_none())
    {
        s.command.removal = None;
        tx.focus_when_shown("space-filter", tx.by_keys());
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(reply) = s.command.removal.as_mut().and_then(|r| r.pending.as_mut()) else {
        return false;
    };
    let result = match reply.try_recv() {
        Ok(result) => result,
        Err(oneshot::error::TryRecvError::Empty) => return false,
        Err(_) => Err("Connection lost. Check the Space before retrying.".into()),
    };
    let mut r = s.command.removal.take().unwrap();
    r.pending = None;
    match result {
        Err(error) => {
            r.error = Some(error);
            tx.focus_when_shown(CANCEL, true);
        }
        Ok(()) if r.next < r.panes.len() => {
            r.next += 1;
            r.start(s, tx);
        }
        Ok(()) => {
            let session = r.session;
            s.command.space_filter.remove(&session);
            CommandView::change(s, move |prefs| {
                prefs.space_colors.remove(&session);
                prefs.folded_spaces.remove(&session);
            });
            navigation::set_feedback(s, format!("Removed “{}”", r.name), tx);
            tx.focus_when_shown("space-filter", tx.by_keys());
            return true;
        }
    }
    s.command.removal = Some(r);
    true
}

pub(crate) fn view(s: &State, bounds @ [_, _, width, height]: [f32; 4], touch: bool) -> Option<El> {
    let r = s.command.removal.as_ref()?;
    let busy = r.pending.is_some();
    let agents = r.panes.iter().filter(|p| p.agent.is_some()).count();
    let shells = r.panes.len() - agents;
    let title = if r.error.is_some() {
        format!("Can’t remove “{}”", r.name)
    } else if busy {
        format!("Removing “{}”…", r.name)
    } else {
        format!("Remove “{}”?", r.name)
    };
    let mut body = col().w_full().padding(14.).gap(9.).child(
        text(&title)
            .font(font(16., 650.))
            .color(color(theme::TEXT))
            .wrap(),
    );
    if let Some(error) = &r.error {
        body = body.child(label(error).wrap().color(color(theme::WORKING)));
        if r.next > 0 {
            body = body.child(label("Completed steps were kept. Check Archive and the remaining panes before retrying.").wrap());
        }
    } else if busy {
        body = body.child(
            label(if r.next < agents {
                "Archiving agents…"
            } else {
                "Finishing removal…"
            })
            .wrap(),
        );
    } else {
        if agents > 0 {
            let noun = if agents == 1 { "agent" } else { "agents" };
            body = body.child(
                label(&format!(
                    "{agents} {noun} will be archived. You can resume them from Archive."
                ))
                .wrap(),
            );
        }
        if shells > 0 {
            let noun = if shells == 1 { "terminal" } else { "terminals" };
            body = body.child(
                label(&format!(
                    "{shells} {noun} will stop. Running commands will be interrupted."
                ))
                .wrap(),
            );
        }
        if r.panes.is_empty() {
            body = body.child(label("This Space is empty.").wrap());
        }
    }
    let buttons = row()
        .w_full()
        .gap(6.)
        .px(12.)
        .py(controls::action_inset(height < 240.))
        .items_center()
        .child(el().grow(1.))
        .child(controls::secondary_button(
            CANCEL,
            if r.error.is_some() { "Close" } else { "Cancel" },
            touch,
            cancel,
        ))
        .children(r.error.is_none().then(|| {
            danger_button(
                "remove-space-confirm",
                if width < 300. {
                    "Remove"
                } else {
                    "Remove space"
                },
                confirm,
            )
            .h(if touch { 44. } else { 30. })
        }));
    Some(
        form_overlay("remove-space-overlay", bounds).child(
            controls::dialog("remove-space-dialog", &title, theme::PANEL)
                .modal_tx(!busy, cancel)
                .w((width - 24.).clamp(0., 420.))
                .max_h((height - 24.).max(0.))
                .child(body.shrink().min_h(0.).scroll(ScrollSpec::default()))
                .children((!busy).then(divider))
                .children((!busy).then_some(buttons)),
        ),
    )
}
