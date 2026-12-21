//! One observer per workspace per server, independent of the number of
//! desktop and mobile subscribers. Neither a slow read nor a failed observer
//! can hold up attention, the heartbeat, or the other workspace.
mod today;
use crate::Service;
use anyhow::Result;
use axum::extract::ws::Message;
use collie_protocol::{Event, Workspace};
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};

type Updates = watch::Receiver<Option<String>>;

#[derive(Clone)]
pub struct Observer {
    current: watch::Sender<Option<String>>,
    wake: mpsc::Sender<()>,
}

// Engineering is written exclusively by this service. Only externally
// editable workspaces need a background observer.
pub enum Observed {
    Review,
    Today,
    Epic,
}

impl Observer {
    pub fn start(service: Service, workspace: Observed) -> Self {
        let (current, _) = watch::channel(None);
        let (wake, mut wakeups) = mpsc::channel(1);
        let updates = current.clone();
        tokio::spawn(async move {
            let mut previous = None::<String>;
            let reader = Arc::new(crate::database::Reader::default());
            loop {
                let requested = tokio::select! {
                    request=wakeups.recv()=>{if request.is_none(){break;} true}
                    _=tokio::time::sleep(Duration::from_secs(2)),if updates.receiver_count()>0=>false,
                };
                if updates.receiver_count() == 0 {
                    continue;
                }
                let read = async {
                    match workspace {
                        Observed::Review => crate::review::revision(&service, reader.clone()).await,
                        Observed::Epic => crate::epics::revision(&service, reader.clone()).await,
                        Observed::Today => {
                            let reader = reader.clone();
                            let root = service.root.clone();
                            tokio::task::spawn_blocking(move || reader.with(&root, today::revision))
                                .await?
                        }
                    }
                };
                let next = timeout(Duration::from_secs(8), read)
                    .await
                    .ok()
                    .and_then(Result::ok);
                if requested || next != previous {
                    updates.send_replace(next.clone());
                    previous = next;
                }
            }
        });
        Self { current, wake }
    }
    pub fn refresh(&self) {
        if self.current.receiver_count() > 0 {
            let _ = self.wake.try_send(());
        }
    }
    pub fn subscribe(&self) -> Subscription {
        let updates = self.current.subscribe();
        let _ = self.wake.try_send(());
        Subscription {
            updates,
            known: None,
        }
    }
}

pub struct Subscription {
    updates: Updates,
    known: Option<Option<String>>,
}

impl Subscription {
    pub fn direct(mut updates: Updates) -> Self {
        updates.mark_changed();
        Self {
            updates,
            known: None,
        }
    }
}

pub async fn changed(
    subscription: &mut Option<Subscription>,
    workspace: Workspace,
) -> Result<Message> {
    let Some(active) = subscription else {
        return std::future::pending().await;
    };
    loop {
        active.updates.changed().await?;
        let revision = active.updates.borrow_and_update().clone();
        if active.known.as_ref() == Some(&revision) {
            continue;
        }
        active.known = Some(revision.clone());
        return Ok(Message::text(serde_json::to_string(
            &Event::<()>::WorkspaceChanged {
                workspace,
                revision,
            },
        )?));
    }
}

pub(crate) fn stamp(hash: &mut sha2::Sha256, file: &std::path::Path) -> Result<()> {
    use sha2::Digest;
    use std::os::unix::fs::MetadataExt;
    match file.symlink_metadata() {
        Ok(m) => {
            for n in [
                m.dev(),
                m.ino(),
                m.len(),
                m.mtime() as u64,
                m.mtime_nsec() as u64,
                m.ctime() as u64,
                m.ctime_nsec() as u64,
            ] {
                hash.update(n.to_le_bytes());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => hash.update([0]),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
