//! Route only against authenticated, connected Collie Server members. A URL never adds a server.
use super::{Catalog, navigation};
use crate::State;
use anyhow::{Context, Result, ensure};
use collie::{backend::Target, server_id::qualify};
use collie_protocol::reference::{Entity, Reference};
use rune::Tx;

pub(crate) fn url(s: &State, server: &str, entity: Entity) -> Option<String> {
    let worker = s.server_worker.as_ref()?;
    let host = worker.reference_host(server)?;
    // Copy the durable identity even if the host is briefly unreachable.
    // Resolution checks connection state and uniqueness before navigation.
    entity.url(&host)
}

pub(crate) fn copy(s: &mut State, tx: &mut Tx, server: &str, entity: Entity) {
    if let Some(url) = url(s, server, entity) {
        navigation::copy_with_feedback(s, url, "Copied", "Collie reference copied", tx);
    } else {
        navigation::set_feedback(
            s,
            "Reference unavailable. Check the server connection and version.".into(),
            tx,
        );
    }
}

pub(crate) fn open(s: &mut State, url: &str, tx: &mut Tx) -> bool {
    let Some(reference) = Reference::parse(url) else {
        return false;
    };
    if let Err(error) = route(s, reference, url, tx) {
        navigation::set_feedback(s, error.to_string(), tx);
    }
    true
}

fn route(s: &mut State, reference: Reference, url: &str, tx: &mut Tx) -> Result<()> {
    let server = s
        .server_worker
        .as_ref()
        .context("Connect Collie Server to open this reference.")?
        .reference_server(reference.host)?
        .to_owned();
    let local = |id: &str| qualify(&server, id);
    match reference.entity {
        Entity::Agent(id) => {
            let id = local(&id.to_ascii_lowercase());
            ensure!(
                crate::chat::open_agent(s, &id, tx),
                "Agent unavailable on this host."
            );
        }
        Entity::Terminal(session, block) => {
            let target = Target {
                session: local(&format!("session:{session}")),
                block: local(&format!("block:{block}")),
            };
            ensure!(
                Catalog::new(s).has_target(&target),
                "Terminal unavailable on this host."
            );
            s.hide_report();
            s.show_task(&target, tx);
        }
        Entity::Inbox(batch) => {
            let id = s.attention.questions.iter().find(|q|
                collie::server_id::server_of(&q.id) == server &&
                q.decision().and_then(|d| d.batch.as_deref()) == Some(batch)
            ).context("These responses are no longer pending.")?.id.clone();
            crate::decisions::select(s, tx, &id);
        }
        Entity::Decision(id) => {
            let id = local(id);
            if !crate::decisions::select(s, tx, &id) {
                let target = s
                    .attention
                    .questions
                    .iter()
                    .find(|q| q.id == id)
                    .context("Request closed or unavailable.")?
                    .target
                    .clone();
                ensure!(
                    super::inspector::show_question(s, tx, &target, &id),
                    "Request unavailable."
                );
            }
        }
        Entity::TrailReport(id) => {
            #[cfg(collie_webview)]
            crate::local_html::open_trail_report(s, tx, &server, id, url)?;
            #[cfg(not(collie_webview))]
            anyhow::bail!("Report viewer unavailable for {id}");
        }
        Entity::Trail(id, step) => {
            crate::trails_ui::open_reference(s, tx, &server, id, step);
        }
        Entity::Epic(key) => {
            ensure!(
                s.epic.worker.as_ref().is_some_and(|w| w.server() == server),
                "Select the referenced host for Epic first."
            );
            s.show_epic_at(key, tx);
        }
        Entity::Report(_) => {
            #[cfg(collie_webview)]
            crate::local_html::queue_report_link(s, url, tx);
            #[cfg(not(collie_webview))]
            anyhow::bail!("Report viewer unavailable for {url}");
        }
    }
    Ok(())
}

#[cfg(feature = "desktop")]
pub(crate) fn queue_link(s: &mut State, address: &str) -> bool {
    if Reference::parse(address).is_none() && !address.starts_with("collie://open-host/name/") {
        return false;
    }
    s.pending_link = Some((
        address.to_owned(),
        std::time::Instant::now() + std::time::Duration::from_secs(15),
    ));
    true
}

#[cfg(feature = "desktop")]
pub(crate) fn poll_link(s: &mut State, tx: &mut Tx) -> bool {
    let Some((address, deadline)) = s.pending_link.take() else {
        return false;
    };
    if let Some(name) = address.strip_prefix("collie://open-host/name/") {
        crate::connection_ui::named_server(s, name, tx);
        return true;
    }
    // Launch Services can deliver a URL before the first authenticated catalog.
    let ready = if crate::servers::multiple(s) {
        crate::servers::portable_links_ready(s)
    } else {
        s.attention_loaded && s.snapshot.catalog_loaded
    };
    if ready {
        return open(s, &address, tx);
    }
    let now = std::time::Instant::now();
    if now < deadline {
        tx.wake_after(deadline - now);
        s.pending_link = Some((address, deadline));
        return false;
    }
    navigation::set_feedback(s, "Reconnect the server and open the link again.".into(), tx);
    true
}
