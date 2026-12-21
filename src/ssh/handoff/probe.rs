//! Use separate read-only channels on the real transports. Dropping the
//! worker, ending the test or switching tests cancels outstanding samples.
use super::*;
use crate::protocol::{API_REVISION, Control, Endpoint};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep_until, timeout},
};

impl Run {
    pub(super) fn fresh(self: &Arc<Self>, peer: SocketAddr) {
        let mut start = false;
        self.record(|data, now| {
            if data
                .probing
                .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(21))
            {
                data.probing = Some(now);
                data.events.push((self.ms(now), "tcp_start"));
                start = true;
            }
        });
        if !start {
            return;
        }
        let run = self.clone();
        tokio::spawn(async move {
            for _ in 0..20 {
                if !run.live() {
                    return;
                }
                let step = Duration::from_secs(1);
                let next = tokio::time::Instant::now() + step;
                if let Ok(Ok(_)) = timeout(step, TcpStream::connect(peer)).await {
                    run.record(|data, now| {
                        data.events.push((run.ms(now), "tcp_ready"));
                        data.probing = None;
                    });
                    return;
                }
                sleep_until(next).await;
            }
            run.record(|data, now| {
                data.events.push((run.ms(now), "tcp_timeout"));
                data.probing = None;
            });
        });
    }

    async fn rex(&self, endpoint: &Endpoint, interactive: &impl Fn() -> bool) {
        let mut control = None;
        loop {
            let next = tokio::time::Instant::now() + Duration::from_millis(500);
            let result: anyhow::Result<()> = async {
                if control.is_none() {
                    control = Some(Control::handshake(endpoint, API_REVISION).await?);
                }
                control
                    .as_mut()
                    .unwrap()
                    .call("server.version", serde_json::json!({}))
                    .await?;
                Ok(())
            }
            .await;
            if result.is_ok() {
                let usable = interactive();
                self.record(|data, now| {
                    let t = self.ms(now);
                    data.rex.push(t);
                    if usable {
                        data.interactive.push(t);
                    }
                });
            } else {
                control = None;
            }
            sleep_until(next).await;
        }
    }

    // The VPN can hide a switch from Android. Also check fresh TCP when
    // three successive half-second replies are missing without a callback.
    async fn gaps(self: &Arc<Self>, peer: SocketAddr) {
        let mut previous = None;
        loop {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let mut start = false;
            self.record(|data, now| {
                let last = data.rex.last().copied().unwrap_or(0);
                if self.ms(now).saturating_sub(last) >= GAP.as_millis() as u64
                    && previous != Some(last)
                {
                    previous = Some(last);
                    data.events.push((self.ms(now), "rex_stall"));
                    start = !data
                        .events
                        .iter()
                        .rev()
                        .take_while(|(t, _)| *t >= last)
                        .any(|(_, name)| *name == "tcp_start");
                }
            });
            if start {
                self.fresh(peer);
            }
        }
    }

    async fn server(&self, local: SocketAddr) {
        // Both servers return a short HTTP status for HEAD /. No credentials,
        // database queries, agent data or changes to the live reader.
        loop {
            let next = tokio::time::Instant::now() + Duration::from_secs(1);
            let request = async {
                let mut stream = TcpStream::connect(local).await?;
                stream
                    .write_all(b"HEAD / HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                    .await?;
                let mut status = [0; 12];
                stream.read_exact(&mut status).await?;
                std::io::Result::Ok(
                    status.starts_with(b"HTTP/") && status[9..].iter().all(u8::is_ascii_digit),
                )
            };
            if matches!(
                timeout(Duration::from_secs(10), request).await,
                Ok(Ok(true))
            ) {
                self.record(|data, now| data.server.push(self.ms(now)));
            }
            sleep_until(next).await;
        }
    }
}

async fn observe(id: u64, mut probe: impl AsyncFnMut(&Arc<Run>)) {
    let mut changes = ACTIVE.subscribe();
    loop {
        let current = changes.borrow_and_update().clone();
        if let Some(run) = current.filter(|r| r.key == id && r.live()) {
            tokio::select! {
                _ = probe(&run) => (),
                _ = sleep_until(run.until().into()) => (),
                _ = changes.changed() => continue,
            }
        }
        if changes.changed().await.is_err() {
            return;
        }
    }
}

pub(crate) async fn observe_rex(
    profile: &SshProfile,
    endpoint: &Endpoint,
    epoch: u64,
    interactive: impl Fn() -> bool,
) {
    let Endpoint::Ssh(ssh) = endpoint else {
        return;
    };
    observe(key(profile), async |run| {
        run.record(|data, _| {
            data.epoch = epoch;
            data.last_frame = None;
            data.frame = None;
        });
        tokio::select! {
            _ = run.rex(endpoint, &interactive) => (),
            _ = async { if let Some(peer) = ssh.peer { run.gaps(peer).await; } }, if ssh.peer.is_some() => (),
        }
    }).await
}

pub(in crate::ssh) async fn observe_server(profile: &SshProfile, local: SocketAddr) {
    observe(key(profile), async |run| run.server(local).await).await
}
