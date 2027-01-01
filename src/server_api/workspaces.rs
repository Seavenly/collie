//! The authenticated Client owns its subscriptions. Replacing a server or
//! rotating credentials creates new topics, even if the display ID is reused.
use collie_protocol::Workspace;
use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::sync::watch;

#[derive(Default)]
pub(super) struct Topics {
    pub(super) reference_host: Mutex<Option<String>>,
    pub(super) workflows: AtomicBool,
    pub(super) flock: AtomicBool,
    pub(super) trails: AtomicBool,
    review: Mutex<Topic>,
    today: Mutex<Topic>,
    engineering: Mutex<Topic>,
    epic: Mutex<Topic>,
    changed: watch::Sender<()>,
}

impl Topics {
    pub(super) fn record_reference_host(&self, headers: &ureq::http::HeaderMap) {
        *self.reference_host.lock().expect("reference host") = headers
            .get(collie_protocol::HOST_HEADER)
            .and_then(|value| value.to_str().ok())
            .filter(|id| collie_protocol::reference::valid_host(id))
            .map(str::to_owned);
    }
}

#[derive(Default)]
struct Topic {
    listeners: Vec<Weak<Listener>>,
    ready: bool,
}

struct Listener {
    active: AtomicBool,
    ready: AtomicBool,
    dirty: AtomicBool,
    notify: Box<dyn Fn() + Send + Sync>,
}

pub(crate) struct Subscription {
    listener: Arc<Listener>,
    changed: watch::Sender<()>,
}

impl Subscription {
    /// Keep a slow reconciliation for changes outside our observers (for
    /// example a checkout switching branches). Errors retain normal backoff.
    pub(crate) fn delay(&self, normal: Duration, healthy: bool) -> Duration {
        if self.listener.dirty.load(Ordering::Acquire) {
            return Duration::ZERO;
        }
        if healthy && self.listener.ready.load(Ordering::Acquire) {
            normal.max(Duration::from_secs(60))
        } else {
            normal
        }
    }

    pub(crate) fn take_change(&self) -> bool {
        self.listener.dirty.swap(false, Ordering::AcqRel) && super::events::visible()
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // Mark inactive before signalling the socket, even if the socket
        // temporarily owns another strong reference while notifying us.
        self.listener.active.store(false, Ordering::Release);
        self.changed.send_replace(());
    }
}

/// A paused reader still processes explicit actions. Historical views use
/// the timer alone because live notifications describe the current snapshot.
pub(crate) enum ReadMode {
    Paused,
    Timed(Duration),
    Subscribed(Duration),
}

pub(crate) trait ReadAction: Send + 'static {
    fn revalidate() -> Self;
    fn is_revalidation(&self) -> bool;
}

/// Keep the sender weak so dropping a workspace disconnects its worker.
/// The subscription owns the dirty bit even when the action queue is full.
pub(crate) struct Reader<'a, A> {
    client: &'a super::Client,
    workspace: Workspace,
    signal: Weak<mpsc::SyncSender<A>>,
    actions: mpsc::Receiver<A>,
    subscription: Option<Subscription>,
    retry: crate::polling::WorkspaceRetry,
}

impl<'a, A: ReadAction> Reader<'a, A> {
    pub(crate) fn new(
        client: &'a super::Client,
        workspace: Workspace,
        signal: Weak<mpsc::SyncSender<A>>,
        actions: mpsc::Receiver<A>,
    ) -> Self {
        Self {
            client,
            workspace,
            signal,
            actions,
            subscription: None,
            retry: Default::default(),
        }
    }

    pub(crate) fn record(&mut self, healthy: bool) {
        self.retry.record(healthy);
    }

    pub(crate) fn next(&mut self, mode: ReadMode) -> Option<A> {
        if !matches!(mode, ReadMode::Subscribed(_)) {
            self.subscription = None;
        }
        loop {
            let interval = match mode {
                ReadMode::Paused => {
                    let action = self.actions.recv().ok()?;
                    if action.is_revalidation() {
                        continue;
                    }
                    return Some(action);
                }
                ReadMode::Subscribed(interval) => {
                    self.subscription.get_or_insert_with(|| {
                        self.client
                            .watch(self.workspace, self.signal.clone(), A::revalidate)
                    });
                    interval
                }
                ReadMode::Timed(interval) => interval,
            };
            let delay = self
                .retry
                .delay(crate::polling::current().workspace(interval));
            let delay = self
                .subscription
                .as_ref()
                .map_or(delay, |watch| watch.delay(delay, self.retry.healthy()));
            match super::passive_read(&self.actions, delay, None) {
                Ok(action) if !action.is_revalidation() => return Some(action),
                Ok(_) => {
                    // A queued wake can outlive the subscription or a timer read.
                    if self
                        .subscription
                        .as_ref()
                        .is_some_and(Subscription::take_change)
                    {
                        return Some(A::revalidate());
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(watch) = &self.subscription {
                        watch.take_change();
                    }
                    return Some(A::revalidate());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

impl Topics {
    fn listeners(&self, workspace: Workspace) -> &Mutex<Topic> {
        match workspace {
            Workspace::Review => &self.review,
            Workspace::Today => &self.today,
            Workspace::Engineering => &self.engineering,
            Workspace::Epic => &self.epic,
        }
    }

    pub(super) fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub(super) fn wanted(&self, workspace: Workspace) -> bool {
        let mut topic = self
            .listeners(workspace)
            .lock()
            .expect("Workspace listeners");
        topic.listeners.retain(|weak| {
            weak.upgrade()
                .is_some_and(|entry| entry.active.load(Ordering::Acquire))
        });
        if topic.listeners.is_empty() {
            topic.ready = false;
            return false;
        }
        true
    }

    pub(super) fn notify(&self, workspace: Workspace, ready: bool) {
        let mut topic = self
            .listeners(workspace)
            .lock()
            .expect("Workspace listeners");
        topic.ready = ready;
        for entry in topic.listeners.iter().filter_map(Weak::upgrade) {
            let previous = entry.ready.swap(ready, Ordering::AcqRel);
            if (ready || previous) && !entry.dirty.swap(true, Ordering::AcqRel) {
                (entry.notify)();
            }
        }
    }
}

impl super::Client {
    pub(crate) fn watch<T: Send + 'static>(
        &self,
        workspace: Workspace,
        sender: Weak<mpsc::SyncSender<T>>,
        message: fn() -> T,
    ) -> Subscription {
        self.watch_callback(workspace, move || {
            // The dirty flag survives a full action queue.
            if let Some(sender) = sender.upgrade() {
                let _ = sender.try_send(message());
            }
        })
    }

    pub(crate) fn watch_callback(
        &self,
        workspace: Workspace,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Subscription {
        let listener = Arc::new(Listener {
            active: AtomicBool::new(true),
            ready: AtomicBool::new(false),
            dirty: AtomicBool::new(false),
            notify: Box::new(notify),
        });
        let mut topic = self
            .topics
            .listeners(workspace)
            .lock()
            .expect("Workspace listeners");
        // A replacement view can take over a live subscription before the
        // socket processes the old view's drop. It will not get another ACK.
        if topic.ready {
            listener.ready.store(true, Ordering::Release);
            listener.dirty.store(true, Ordering::Release);
        }
        topic.listeners.retain(|weak| weak.strong_count() > 0);
        topic.listeners.push(Arc::downgrade(&listener));
        drop(topic);
        self.topics.changed.send_replace(());
        Subscription {
            listener,
            changed: self.topics.changed.clone(),
        }
    }
}

#[cfg(all(test, not(target_os = "android")))]
impl super::Worker {
    pub(crate) fn workspaces_streaming(&self) -> bool {
        let Ok(client) = self.client_for(self.primary_server()) else {
            return false;
        };
        [Workspace::Review, Workspace::Today]
            .iter()
            .all(|workspace| {
                client
                    .topics
                    .listeners(*workspace)
                    .lock()
                    .unwrap()
                    .listeners
                    .iter()
                    .filter_map(Weak::upgrade)
                    .any(|entry| {
                        entry.active.load(Ordering::Acquire) && entry.ready.load(Ordering::Acquire)
                    })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_a_reader_preserves_subscription_and_full_queue_does_not_lose_change() {
        let (client, _) = crate::server_api::attention_tests::server();
        let (tx, rx) = mpsc::sync_channel(1);
        let tx = Arc::new(tx);
        let listen = || client.watch(Workspace::Today, Arc::downgrade(&tx), || "event");
        let old = listen();
        assert!(client.topics.wanted(Workspace::Today));
        tx.try_send("edit").unwrap();
        client.topics.notify(Workspace::Today, true);
        assert_eq!(rx.try_recv().unwrap(), "edit");
        let normal = Duration::from_secs(15);
        assert_eq!(old.delay(normal, true), Duration::ZERO);
        assert!(old.take_change());
        drop(old);
        let new = listen();
        assert!(new.take_change());
        assert_eq!(new.delay(normal, true), Duration::from_secs(60));
        assert_eq!(new.delay(normal, false), normal);
        client.topics.notify(Workspace::Review, true);
        assert!(rx.try_recv().is_err());
        client.topics.notify(Workspace::Today, false);
        assert_eq!(rx.try_recv().unwrap(), "event");
        assert!(new.take_change());
        assert_eq!(new.delay(normal, true), normal);
        drop(new);
        assert!(!client.topics.wanted(Workspace::Today));
    }
}
