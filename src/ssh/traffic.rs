//! Count actual SSH socket traffic after compression, including handshakes.
//! Only totals and per-transport read progress are retained. The latter
//! protects busy SSH connections from false timeouts on network changes.
use std::{
    io::{IoSlice, Result},
    pin::Pin,
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::{oneshot, watch},
};

pub(super) static REX: Counter = Counter::new();
pub(super) static HQ: Counter = Counter::new();
#[cfg(any(target_os = "android", test))]
pub(super) static UPDATES: Counter = Counter::new();

// Read each cell once so both breakdowns always describe the same bytes,
// even if a download is still in progress during a settings refresh.
pub(super) struct Counter([AtomicU64; 3]);

impl Counter {
    pub(super) const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; 3])
    }

    fn record(&self, n: usize) {
        #[cfg(all(target_os = "android", collie_webview))]
        let metered = crate::android_host::network_metering();
        #[cfg(not(all(target_os = "android", collie_webview)))]
        let metered = None;
        self.add(n, metered);
    }

    fn add(&self, n: usize, metered: Option<bool>) {
        let index = match metered {
            Some(true) => 0,
            Some(false) => 1,
            None => 2,
        };
        self.0[index].fetch_add(n as u64, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(super) fn total(&self) -> u64 {
        self.0.iter().map(|n| n.load(Ordering::Relaxed)).sum()
    }
}

#[cfg(any(test, all(target_os = "android", collie_webview)))]
fn sample(services: [&Counter; 3]) -> ([u64; 3], [u64; 3]) {
    let mut networks = [0; 3];
    let by_service = services.map(|service| {
        let mut bytes = 0;
        for (total, cell) in networks.iter_mut().zip(&service.0) {
            let n = cell.load(Ordering::Relaxed);
            *total += n;
            bytes += n;
        }
        bytes
    });
    (by_service, networks)
}

#[cfg(all(target_os = "android", collie_webview))]
pub(crate) fn totals() -> ([u64; 3], [u64; 3]) {
    sample([&REX, &HQ, &UPDATES])
}

// Interrupt the transport itself on timeout. A queued SSH disconnect
// cannot get through when the TCP writer is blocked on the old network.
pub(super) struct Measured<'a, T> {
    stream: T,
    counter: &'a Counter,
    incoming: Arc<AtomicU64>,
    stop: Option<oneshot::Receiver<()>>,
}

pub(super) struct Probe {
    incoming: Arc<AtomicU64>,
    stop: oneshot::Sender<()>,
}

impl Probe {
    pub(super) fn monitor(
        mut self,
        handle: Weak<russh::client::Handle<super::HostKey>>,
        mut resume: watch::Receiver<u64>,
        target: Option<super::handoff::Target>,
    ) {
        tokio::spawn(async move {
            // A resume can arrive while the old route still works. Check once
            // more after it settles, coalescing newer wakes into a fresh pair.
            let mut follow_up = false;
            let mut sample = None;
            loop {
                let initial = tokio::select! {
                    biased;
                    _ = self.stop.closed() => return,
                    changed = resume.changed() => {
                        if changed.is_err() { return; }
                        true
                    }
                    _ = tokio::time::sleep(Duration::from_millis(750)), if follow_up => false,
                };
                let Some(ssh) = handle.upgrade() else { return };
                if initial {
                    sample = target.as_ref().and_then(|t| t.begin());
                } else if let Some(s) = &sample {
                    s.mark("ssh_recheck");
                }
                follow_up = initial;
                let before = self.incoming.load(Ordering::Relaxed);
                // Keep one ping outstanding through a transfer or rekey.
                // A final fragment on a dying path only extends the deadline.
                tokio::select! {
                    biased;
                    _ = self.stop.closed() => {
                        if let Some(s) = sample { s.mark("Closed"); }
                        return;
                    },
                    result = ssh.send_ping() => {
                        if let Some(s) = &sample {
                            // russh also resolves the ping when its reply channel closes.
                            let replied = result.is_ok() && !ssh.is_closed()
                                && self.incoming.load(Ordering::Relaxed) != before;
                            s.mark(if replied { "Reply" } else { "No reply" });
                        }
                        if !initial {
                            sample = None;
                        }
                    },
                    _ = quiet_period(&self.incoming, Duration::from_secs(3)) => {
                        if let Some(s) = sample { s.mark("Timeout"); }
                        let _ = self.stop.send(());
                        return;
                    }
                }
            }
        });
    }
}

// Sample only while waiting for a ping. A healthy link typically replies
// before the first sample, and downloads need no timer or wake per packet.
async fn quiet_period(incoming: &AtomicU64, limit: Duration) {
    let mut previous = incoming.load(Ordering::Relaxed);
    let mut quiet_since = tokio::time::Instant::now();
    loop {
        tokio::time::sleep(limit / 12).await;
        let current = incoming.load(Ordering::Relaxed);
        if current != previous {
            previous = current;
            quiet_since = tokio::time::Instant::now();
        } else if quiet_since.elapsed() >= limit {
            return;
        }
    }
}

impl<'a, T> Measured<'a, T> {
    pub(super) fn new(stream: T, counter: &'a Counter) -> (Self, Probe) {
        let incoming = Arc::new(AtomicU64::new(0));
        let (stop, receiver) = oneshot::channel();
        let measured = Self {
            stream,
            counter,
            incoming: incoming.clone(),
            stop: Some(receiver),
        };
        (measured, Probe { incoming, stop })
    }

    fn check(&mut self, cx: &mut Context<'_>) -> Result<()> {
        let Some(stop) = &mut self.stop else {
            return Ok(());
        };
        if stop.is_terminated() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        match Pin::new(stop).poll(cx) {
            Poll::Ready(Ok(())) => Err(std::io::ErrorKind::TimedOut.into()),
            Poll::Ready(Err(_)) => {
                // The last handle may be released before the final channel.
                // Only an explicit failed probe can interrupt that channel.
                self.stop = None;
                Ok(())
            }
            Poll::Pending => Ok(()),
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Measured<'_, T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<Result<()>> {
        self.check(cx)?;
        let before = buf.filled().len();
        let result = Pin::new(&mut self.stream).poll_read(cx, buf);
        let n = buf.filled().len() - before;
        if n != 0 {
            self.incoming.fetch_add(1, Ordering::Relaxed);
            self.counter.record(n);
        }
        result
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Measured<'_, T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize>> {
        self.check(cx)?;
        let result = Pin::new(&mut self.stream).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = result {
            self.counter.record(n);
        }
        result
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<Result<usize>> {
        self.check(cx)?;
        let result = Pin::new(&mut self.stream).poll_write_vectored(cx, bufs);
        if let Poll::Ready(Ok(n)) = result {
            self.counter.record(n);
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn network_switches_preserve_service_totals_without_guessing() {
        let [rex, hq, updates] = [const { Counter::new() }; 3];
        rex.add(300, Some(true));
        rex.add(100, Some(false));
        hq.add(40, None);
        updates.add(500, Some(false));
        updates.add(20, None);
        assert_eq!(
            sample([&rex, &hq, &updates]),
            ([400, 40, 520], [300, 600, 60])
        );
    }

    #[tokio::test]
    async fn download_extends_the_probe_only_while_data_keeps_arriving() {
        let incoming = AtomicU64::new(0);
        let limit = Duration::from_millis(120);
        let quiet = quiet_period(&incoming, limit);
        tokio::pin!(quiet);
        for _ in 0..6 {
            assert!(tokio::time::timeout(limit / 3, &mut quiet).await.is_err());
            incoming.fetch_add(1, Ordering::Relaxed);
        }
        let stopped = tokio::time::Instant::now();
        tokio::time::timeout(limit * 4, quiet).await.unwrap();
        assert!(stopped.elapsed() >= limit);
    }

    #[tokio::test]
    async fn interrupt_wakes_blocked_io_without_sending_more_data() {
        for writing in [true, false] {
            let counter = Counter::new();
            let (socket, _peer) = tokio::io::duplex(1);
            let (mut stream, probe) = Measured::new(socket, &counter);
            stream.write_all(b"x").await.unwrap();
            let operation = async {
                if writing {
                    stream.write_u8(1).await
                } else {
                    stream.read_u8().await.map(drop)
                }
            };
            tokio::pin!(operation);
            assert!(futures_util::poll!(&mut operation).is_pending());
            probe.stop.send(()).unwrap();
            let error = tokio::time::timeout(Duration::from_secs(1), operation)
                .await
                .unwrap()
                .unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
            assert_eq!(counter.total(), 1);
        }
    }

    #[tokio::test]
    async fn releasing_the_monitor_keeps_existing_channels_alive() {
        let counter = Counter::new();
        let (socket, mut peer) = tokio::io::duplex(1);
        let (mut stream, probe) = Measured::new(socket, &counter);
        drop(probe);
        stream.write_u8(1).await.unwrap();
        assert_eq!(peer.read_u8().await.unwrap(), 1);
        peer.write_u8(2).await.unwrap();
        assert_eq!(stream.read_u8().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn counts_only_transferred_bytes_in_both_directions() {
        let total = Counter::new();
        let (socket, mut peer) = tokio::io::duplex(3);
        let (mut stream, _probe) = Measured::new(socket, &total);
        assert_eq!(stream.write(b"abcdef").await.unwrap(), 3);
        let mut data = [0; 3];
        peer.read_exact(&mut data).await.unwrap();
        assert_eq!(&data, b"abc");
        let parts = [IoSlice::new(b"d"), IoSlice::new(b"efgh")];
        let written = stream.write_vectored(&parts).await.unwrap();
        peer.write_all(b"hi").await.unwrap();
        let mut buf = ReadBuf::new(&mut data);
        buf.put_slice(b"a");
        std::future::poll_fn(|cx| Pin::new(&mut stream).poll_read(cx, &mut buf))
            .await
            .unwrap();
        assert_eq!(buf.filled(), b"ahi");
        drop(peer);
        assert!(stream.write(b"lost").await.is_err());
        assert_eq!(total.total(), 5 + written as u64);
    }
}
