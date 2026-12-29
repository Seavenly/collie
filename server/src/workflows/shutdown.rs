//! The service manager sends SIGTERM before swapping releases. Keep the
//! scheduler lease until controllers finish or park at durable checkpoints.
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

static START: OnceLock<Instant> = OnceLock::new();
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

pub(super) fn draining() -> bool {
    START.get().is_some()
}

pub(super) fn stop_check() -> bool {
    START
        .get()
        .is_some_and(|at| at.elapsed() >= Duration::from_secs(4))
}

pub(super) struct Work;
impl Work {
    pub(super) fn track() -> Self {
        ACTIVE.fetch_add(1, Ordering::SeqCst);
        Self
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

pub async fn drain_workflows() {
    let start = START.get_or_init(Instant::now);
    // Stay inside the service manager's ten-second stop window.
    while ACTIVE.load(Ordering::SeqCst) > 0 {
        if start.elapsed() >= Duration::from_secs(7) {
            eprintln!("Trails shutdown deadline reached. Reconcile unfinished work on startup.");
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[derive(Debug)]
pub(super) struct Paused;
impl std::fmt::Display for Paused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Paused for server restart")
    }
}
impl std::error::Error for Paused {}
