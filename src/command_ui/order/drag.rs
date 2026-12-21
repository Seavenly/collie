use std::rc::Rc;

use collie::backend::Target;
use rune::{El, PayloadHoverPhase, el};

use super::{Catalog, State, Tab, apply, visible_peers};
use crate::{command_ui::task_row, theme, ui::color};

struct Agent {
    target: Target,
    epoch: u64,
}

pub(crate) struct AgentDrag {
    source: String,
    over: Option<String>,
    moved: bool,
    touch: bool,
}

fn lands_after(peers: &[String], source: &str, target: &str) -> Option<bool> {
    let from = peers.iter().position(|id| id == source)?;
    let to = peers.iter().position(|id| id == target)?;
    (from != to).then_some(from < to)
}

pub(crate) fn bind_drag(mut card: El, s: &State, tab: &Tab<'_>, peers: Rc<[String]>) -> El {
    let target = tab.id();
    let id = target.block.clone();
    if let Some(drag) = &s.command.agent_drag {
        if drag.source == id {
            card = card.opacity(0.4);
        } else if drag.over.as_ref() == Some(&id)
            && let Some(after) = lands_after(&peers, &drag.source, &id)
        {
            let edge = el()
                .key("agent-drop-edge")
                .h(2.)
                .radius(1.)
                .fill(color(theme::LINK))
                .pin(
                    Some(3.),
                    (!after).then_some(0.),
                    Some(3.),
                    after.then_some(0.),
                );
            card = card.child(edge);
        }
    }
    let hover_id = id.clone();
    let title = tab.title().to_owned();
    card.drag_payload(Agent {
        target,
        epoch: s.snapshot.connection_epoch,
    })
    .drag_preview(move |_: &State| {
        rune::row()
            .w_full()
            .h_full()
            .items_center()
            .px(10.)
            .radius(5.)
            .fill(color(theme::SELECTED))
            .shadow(3., 9., color(theme::SCRIM))
            .child(
                rune::text(title.as_str())
                    .font(crate::ui::font(13., 500.))
                    .color(color(theme::TEXT))
                    .truncate(),
            )
    })
    .drag_ghost_offset(0., -44.)
    .drag_preview_opacity(1.)
    .on_payload_drag_start(|s: &mut State, payload, _| {
        let Some(agent) = payload.downcast_ref::<Agent>() else {
            return;
        };
        s.command.agent_drag = Some(AgentDrag {
            source: agent.target.block.clone(),
            over: None,
            moved: false,
            touch: false,
        });
    })
    .on_payload_drag_end(|s: &mut State, _, _| s.command.agent_drag = None)
    .accepts_payload(move |s: &State, payload| {
        payload.downcast_ref::<Agent>().is_some_and(|agent| {
            agent.epoch == s.snapshot.connection_epoch && peers.contains(&agent.target.block)
        })
    })
    .on_payload_hover(move |s: &mut State, hover, _| {
        let Some(drag) = &mut s.command.agent_drag else {
            return;
        };
        if let Some(point) = hover.point() {
            drag.touch |= point.touch();
        }
        match hover.phase() {
            PayloadHoverPhase::Enter => {
                drag.moved |= hover_id != drag.source;
                drag.over = Some(hover_id.clone());
            }
            PayloadHoverPhase::Leave => drag.over = None,
            PayloadHoverPhase::Over => {}
        }
    })
    .on_payload_drop_as::<State, Agent>(move |s, agent, point, tx| {
        let source = &agent.target.block;
        if agent.epoch != s.snapshot.connection_epoch {
            return;
        }
        if source == &id {
            // A stationary hold still opens the same menu as a right click.
            if s.command.agent_drag.as_ref().is_some_and(|d| {
                !d.moved
                    && (point.touch() || d.touch || s.compact_layout || cfg!(target_os = "android"))
            }) {
                task_row::task_menu(s, &agent.target, agent.epoch, point.window(), tx);
            }
            return;
        }
        // Recheck group membership after status changes during a drag.
        let Some(current) = visible_peers(s, &Catalog::new(s), source) else {
            return;
        };
        if let Some(after) = lands_after(&current, source, &id) {
            apply(s, source, &id, after, tx);
        }
    })
}
