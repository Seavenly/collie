//! Prefer the same host-qualified URL for people and agents. Keep the
//! original command and local session link for servers without a host tag.

use collie::{backend::Target, server_api::Agent};
use collie::{server_id::local, terminal_screen::SessionLink};
use rune::Tx;

use crate::State;

pub(crate) fn text(s: &State, agent: &Agent) -> String {
    if let Some(url) = super::references::url(
        s,
        collie::server_id::server_of(&agent.id),
        collie_protocol::reference::Entity::Agent(local(&agent.id)),
    ) {
        return url;
    }
    let id = local(&agent.id);
    let mut reference = format!("Collie session \"{}\"\ncollie session {id}", agent.title);
    let link = format!("collie://agent/{id}");
    if SessionLink::parse(&link).is_some() {
        reference.push('\n');
        reference.push_str(&link);
    }
    reference
}

pub(crate) fn label(agent: bool, target: &Target) -> Option<&'static str> {
    if agent {
        Some("Copy session reference")
    } else {
        SessionLink::terminal_url(target).map(|_| "Copy session link")
    }
}

pub(crate) fn copy(s: &mut State, target: &Target, tx: &mut Tx) {
    let Some(reference) = s
        .active_terminal_agent(target)
        .map(|agent| text(s, agent))
        .or_else(|| {
            let legacy = SessionLink::terminal_url(target)?;
            let SessionLink::Terminal(session, block) = SessionLink::parse(&legacy)? else {
                return None;
            };
            super::references::url(
                s,
                collie::server_id::server_of(&target.session),
                collie_protocol::reference::Entity::Terminal(session, block),
            )
            .or(Some(legacy))
        })
    else {
        super::navigation::set_feedback(s, "Session link unavailable".into(), tx);
        return;
    };
    super::navigation::copy_with_feedback(
        s,
        reference,
        "Copied session",
        "Session reference copied",
        tx,
    );
}
