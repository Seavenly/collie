//! Drop each live SSH transport independently, preserving the real server and PTY.
use super::*;
use crate::{
    backend::{Backend, Target},
    server_api,
    worker::{Command, Connection, InputRequirement, Snapshot, Worker, forward},
};
use std::{
    env, fs,
    path::PathBuf,
    process::Stdio,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Instant,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinSet,
    time::{sleep, timeout},
};

#[derive(Clone, Copy, PartialEq)]
enum Link {
    Online,
    Offline,
    StallExisting,
    StallAfterFragment,
}

#[derive(Default)]
struct Traffic {
    connections: AtomicUsize,
    late_fragment: AtomicBool,
}

// Two local ports lead to the same disposable sshd. Cutting a path also
// refuses retries until restored, even if the client reconnects immediately.
async fn relay(profile: &SshProfile) -> Result<(SshProfile, watch::Sender<Link>, Arc<Traffic>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let mut forwarded = profile.clone();
    forwarded.port = listener.local_addr()?.port();
    let port = profile.port;
    let (available, mut gate) = watch::channel(Link::Online);
    let count = Arc::new(Traffic::default());
    let accepted = count.clone();
    tokio::spawn(async move {
        let mut streams = JoinSet::new();
        loop {
            tokio::select! {
                result = gate.changed() => {
                    if result.is_err() { return; }
                    if *gate.borrow_and_update() == Link::Offline { streams.abort_all(); }
                }
                result = listener.accept() => {
                    let Ok((mut client, _)) = result else { return };
                    accepted.connections.fetch_add(1, Ordering::Relaxed);
                    let traffic = accepted.clone();
                    let mut link = gate.clone();
                    if *link.borrow_and_update() != Link::Offline {
                        streams.spawn(async move {
                            let mut server = TcpStream::connect(("127.0.0.1", port)).await?;
                            loop {
                                tokio::select! {
                                    biased;
                                    changed = link.changed() => {
                                        if changed.is_err() { return Ok((0, 0)); }
                                        // Keep both TCP endpoints open but stop forwarding.
                                        // Fresh connections can still reach the same sshd.
                                        let mode = *link.borrow_and_update();
                                        if mode == Link::StallAfterFragment {
                                            // Deliver the start of a final SSH packet after wake.
                                            let byte = server.read_u8().await?;
                                            sleep(Duration::from_millis(450)).await;
                                            client.write_u8(byte).await?;
                                            traffic.late_fragment.store(true, Ordering::Relaxed);
                                            std::future::pending::<()>().await;
                                        }
                                        if mode == Link::StallExisting {
                                            std::future::pending::<()>().await;
                                        }
                                    }
                                    result = tokio::io::copy_bidirectional(&mut client, &mut server) => return result,
                                }
                            }
                        });
                    }
                }
                Some(_) = streams.join_next(), if !streams.is_empty() => {}
            }
        }
    });
    Ok((forwarded, available, count))
}

async fn until<T>(label: &str, mut check: impl FnMut() -> Option<T>) -> Result<T> {
    let start = Instant::now();
    let result = timeout(Duration::from_secs(25), async {
        loop {
            if let Some(value) = check() {
                break value;
            }
            sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .with_context(|| format!("Timed out: {label}"))?;
    eprintln!("{label} ({:?})", start.elapsed());
    Ok(result)
}

async fn terminal(rex: &Worker, marker: &str) -> Result<Snapshot> {
    until(marker, || {
        let snapshot = rex.snapshot(0)?.1;
        let text = snapshot.frame.as_ref()?.contents();
        (matches!(snapshot.connection, Connection::Online(_)) && text.contains(marker))
            .then_some(snapshot)
    })
    .await
}

fn input(rex: &Worker, snapshot: &Snapshot, text: &str) -> Result<()> {
    let epoch = snapshot.connection_epoch;
    rex.send_for(
        epoch,
        Command::Input(
            snapshot.selected.clone().context("Missing terminal")?,
            serde_json::json!({"type":"paste","payload":{"text":text}}).into(),
            epoch,
            InputRequirement::Frame,
        ),
    )
}

async fn download(
    rex: &Worker,
    target: &Target,
    chunk: &mut [u8],
) -> Result<(forward::Lease, TcpStream)> {
    let (reply, lease) = tokio::sync::oneshot::channel();
    rex.send(Command::Forward {
        target: target.clone(),
        request: forward::Request {
            port: env::var("COLLIE_PREVIEW_PORT")?.parse()?,
        },
        reply,
    })?;
    let lease = timeout(Duration::from_secs(5), lease)
        .await??
        .map_err(anyhow::Error::msg)?;
    let mut browser = TcpStream::connect(("127.0.0.1", lease.port)).await?;
    browser
        .write_all(b"GET / HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .await?;
    timeout(Duration::from_secs(3), browser.read_exact(chunk)).await??;
    ensure!(chunk.starts_with(b"HTTP/1.0 200"));
    Ok((lease, browser))
}

#[tokio::test]
#[ignore = "scripts/test-rex-launch.py --server-preflight"]
async fn independent_transport_recovery() -> Result<()> {
    let spec: serde_json::Value =
        serde_json::from_slice(&fs::read(env::var("COLLIE_PHONE_PROFILE")?)?)?;
    let profile: SshProfile = serde_json::from_value(spec.clone())?;
    let encoded = fs::read_to_string(env::var("COLLIE_SSH_PROOF_KEY")?)?;
    let identity = Identity(Arc::new(russh::keys::decode_secret_key(&encoded, None)?));
    let state = PathBuf::from(env::var("COLLIE_LIVE_SERVER_FIXTURE")?);
    let (rex_profile, rex_gate, rex_traffic) = relay(&profile).await?;
    let (server_profile, server_gate, server_traffic) = relay(&profile).await?;
    let rex = Worker::empty(|| {}, None);
    rex.attach_ssh("", rex_profile.clone(), identity.clone())?;
    let port = serde_json::from_value(spec["hq"]["port"].clone())?;
    let forward = ServerForward::start(server_profile.clone(), identity.clone(), port)?;
    let feed = server_api::Worker::start(&forward.origin, &state.join("token"), || {})?;
    let initial = terminal(&rex, "BUNDLE_TERMINAL_READY").await?;
    let target = initial.selected.clone().context("Missing selected pane")?;
    rex.send(Command::TakeTerminalSize {
        target: target.clone(),
        cols: 80,
        rows: 24,
        selection: initial.selection_ack,
    })?;
    until("interactive PTY", || {
        rex.snapshot(0)?.1.interactive.then_some(())
    })
    .await?;
    until("initial attention", || feed.take_update()?.ok()).await?;
    let ask = |body: &str| -> Result<()> {
        let status = std::process::Command::new(env::var("COLLIE_TEST_SERVER")?)
            .env_clear()
            .env("HOME", &state)
            .env("PATH", "/usr/bin:/bin")
            .env("COLLIE_SERVER_STATE", &state)
            .env("REX_SESSION", &target.session)
            .env("REX_BLOCK", &target.block)
            .args(["ask", "--notify", body])
            .stdout(Stdio::null())
            .status()?;
        ensure!(status.success());
        Ok(())
    };
    let question = |body: &str| {
        feed.take_update()?
            .ok()?
            .questions
            .into_iter()
            .find(|q| q.body == body)
    };

    let today = feed.today(|| {})?;
    today.read(1, None)?;
    let review = feed.review(|| {})?;
    review.send(crate::review::Action::Watch(Some(Duration::from_secs(15))))?;
    until("initial workspace subscriptions", || {
        feed.workspaces_streaming().then_some(())
    })
    .await?;

    // Workspace acknowledgements and the initial attention confirmation
    // can arrive in either order. Cut a known working attention stream.
    ask("Before the outage")?;
    until("initial streamed question", || {
        question("Before the outage")
    })
    .await?;
    // Resuming with a working path should not cause either side to
    // reconnect. Wait beyond the SSH probe deadline before cutting it.
    crate::worker::resume_connections();
    feed.resume_attention();
    sleep(Duration::from_millis(3400)).await;
    assert!(rex.last_drop("").is_none());
    assert!(feed.workspaces_streaming());
    assert_eq!(rex_traffic.connections.load(Ordering::Relaxed), 1);
    assert_eq!(server_traffic.connections.load(Ordering::Relaxed), 1);
    // One bare TCP check per signal, with no speculative SSH login.
    handoff::arm(&rex_profile);
    crate::worker::resume_connections();
    sleep(Duration::from_millis(100)).await;
    assert_eq!(rex_traffic.connections.load(Ordering::Relaxed), 1);
    handoff::network_changed();
    crate::worker::resume_connections();
    until("healthy handoff timings", || {
        let report = handoff::export(&rex_profile);
        (report.contains("Reply") && report.contains("tcp_ready")).then_some(())
    })
    .await?;
    assert_eq!(rex_traffic.connections.load(Ordering::Relaxed), 2);
    assert_eq!(server_traffic.connections.load(Ordering::Relaxed), 1);
    assert!(handoff::details(&profile).is_empty());
    handoff::radio(2);
    handoff::network_changed();
    crate::worker::resume_connections();
    until("second signal in same recording", || {
        let report = handoff::export(&rex_profile);
        (report.matches("tcp_ready").count() == 2 && report.matches("Reply").count() == 2)
            .then_some(())
    })
    .await?;
    assert_eq!(
        rex.snapshot(0).unwrap().1.connection_epoch,
        initial.connection_epoch
    );
    until("healthy SSH recheck", || {
        let report = handoff::export(&rex_profile);
        (report.contains("ssh_recheck") && report.matches("Reply").count() >= 3).then_some(())
    })
    .await?;
    assert_eq!(rex_traffic.connections.load(Ordering::Relaxed), 3);
    assert_eq!(server_traffic.connections.load(Ordering::Relaxed), 1);
    eprintln!("Healthy handoffs {}", handoff::export(&rex_profile));
    handoff::clear();
    handoff::arm(&server_profile);
    until("Collie Server HTTP samples", || {
        let report: serde_json::Value =
            serde_json::from_str(&handoff::export(&server_profile)).ok()?;
        (report["http_ms"].as_array()?.len() >= 2).then_some(())
    })
    .await?;
    handoff::clear();
    server_gate.send(Link::Offline)?;
    until("server interruption", || feed.take_update()?.err()).await?;
    assert!(!feed.workspaces_streaming());
    ask("While offline")?;
    input(&rex, &initial, "DURING")?;
    let active = terminal(&rex, "DURING").await?;
    assert_eq!(active.connection_epoch, initial.connection_epoch);
    assert!(rex.last_drop("").is_none());
    server_gate.send(Link::Online)?;
    crate::worker::resume_connections();
    feed.resume_attention();
    // The failed SSH handshake arms a one-second cooldown. If the resume
    // refresh hits that cooldown the next timer fires after four seconds.
    timeout(
        Duration::from_secs(3),
        until("missed question recovered", || question("While offline")),
    )
    .await
    .context("Network resume missed the immediate attention refresh")??;

    timeout(
        Duration::from_secs(3),
        until("workspace subscriptions restored", || {
            feed.workspaces_streaming().then_some(())
        }),
    )
    .await
    .context("Workspace subscriptions stayed on the HTTP fallback after resume")??;
    rex_gate.send(Link::Offline)?;
    until("Rex interruption", || rex.last_drop("")).await?;
    ask("While Rex is down")?;
    let active = until("live question during Rex outage", || {
        question("While Rex is down")
    })
    .await?;
    feed.resolve(&active.id)?;
    until("question resolved with Rex offline", || {
        let attention = feed.take_update()?.ok()?;
        (!attention.questions.iter().any(|q| q.id == active.id)).then_some(())
    })
    .await?;
    assert!(feed.workspaces_streaming());
    rex_gate.send(Link::Online)?;
    rex.retry_server("")?;
    let restored = terminal(&rex, "DURING").await?;
    assert_eq!(restored.selected, initial.selected);
    assert_ne!(restored.connection_epoch, initial.connection_epoch);
    rex.send(Command::TakeTerminalSize {
        target: target.clone(),
        cols: 80,
        rows: 24,
        selection: restored.selection_ack,
    })?;
    until("recovered PTY", || {
        rex.snapshot(0)?.1.interactive.then_some(())
    })
    .await?;
    // Commands can be enqueued from an old view. The worker must discard
    // them before writing to the new connection, even with the same target.
    input(&rex, &initial, "STALE")?;
    input(&rex, &restored, "AFTER")?;
    let text = terminal(&rex, "AFTER").await?.frame.unwrap().contents();
    assert_eq!(text.matches("DURING").count(), 1);
    assert_eq!(text.matches("AFTER").count(), 1);
    assert!(!text.contains("STALE"));

    // A real browser download shares the authenticated Rex connection.
    let mut chunk = vec![0; 256 * 1024];
    let (lease, mut browser) = download(&rex, &target, &mut chunk).await?;
    input(&rex, &restored, "BUSY")?;
    timeout(Duration::from_secs(2), terminal(&rex, "BUSY")).await??;
    timeout(Duration::from_secs(3), browser.read_exact(&mut chunk)).await??;

    // A network handoff can leave TCP open on a dead path. Neither
    // endpoint sends a FIN. New connections still reach both services.
    handoff::arm(&rex_profile);
    sleep(Duration::from_millis(1100)).await;
    server_gate.send(Link::StallExisting)?;
    rex_gate.send(Link::StallAfterFragment)?;
    sleep(Duration::from_millis(50)).await;
    ask("Missed during handoff")?;
    // Android can report the same VPN before and after the physical switch.
    // The sampling gap alone must trigger a new TCP check before any callback.
    until("fresh TCP without an Android signal", || {
        let report = handoff::export(&rex_profile);
        (report.contains("rex_stall") && report.contains("tcp_ready")).then_some(())
    })
    .await?;
    handoff::network_changed();
    crate::worker::resume_connections();
    feed.resume_attention();
    let (attention, recovered) = timeout(Duration::from_secs(6), async {
        tokio::join!(
            until("stalled attention recovered", || question(
                "Missed during handoff"
            )),
            until("stalled terminal recovered", || {
                let current = rex.snapshot(0)?.1;
                (matches!(current.connection, Connection::Online(_))
                    && current.connection_epoch != restored.connection_epoch
                    && current.selected.as_ref() == Some(&target)
                    && current.frame.as_ref()?.contents().contains("AFTER"))
                .then_some(current)
            }),
        )
    })
    .await
    .context("Stalled SSH connections survived the network handoff")?;
    attention?;
    let recovered = recovered?;
    until("continuous Rex samples resumed", || {
        let report: serde_json::Value =
            serde_json::from_str(&handoff::export(&rex_profile)).ok()?;
        report["rex_ms"]
            .as_array()?
            .windows(2)
            .any(|pair| pair[1].as_u64().unwrap() - pair[0].as_u64().unwrap() >= 3000)
            .then_some(())
    })
    .await?;
    handoff::stop();
    let timing = handoff::export(&rex_profile);
    eprintln!("Stalled handoff {timing}");
    for label in ["Timeout", "tcp_ready", "ssh_ready", "rex_stall"] {
        assert!(timing.contains(label), "Missing {label}");
    }
    for private in [
        &rex_profile.host,
        &rex_profile.user,
        &rex_profile.fingerprint,
        &target.session,
        &target.block,
    ] {
        assert!(!timing.contains(private));
    }
    // Saving needs only an authenticated forward. The fixture key refuses
    // arbitrary SSH commands, just like a restricted phone login.
    handoff::save(&rex_profile, Some(feed.clone()), String::new());
    until("save timing report", || {
        (handoff::receipt(&rex_profile) == Some("Saved to server")).then_some(())
    })
    .await?;
    let saved = state.join("handoff-latest.json");
    assert_eq!(fs::read_to_string(&saved)?, timing);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(&saved)?.permissions().mode() & 0o777, 0o600);
    handoff::clear();
    ensure!(
        rex_traffic.late_fragment.load(Ordering::Relaxed),
        "Missing final SSH fragment"
    );
    ensure!(!lease.active(), "Old preview survived transport loss");
    ensure!(TcpStream::connect(("127.0.0.1", lease.port)).await.is_err());
    rex.send(Command::TakeTerminalSize {
        target: target.clone(),
        cols: 80,
        rows: 24,
        selection: recovered.selection_ack,
    })?;
    until("interactive after stalled handoff", || {
        rex.snapshot(0)?.1.interactive.then_some(())
    })
    .await?;
    input(&rex, &restored, "OBSOLETE")?;
    input(&rex, &recovered, "RESUMED")?;
    let text = terminal(&rex, "RESUMED").await?.frame.unwrap().contents();
    assert_eq!(text.matches("AFTER").count(), 1);
    assert_eq!(text.matches("RESUMED").count(), 1);
    assert!(!text.contains("OBSOLETE"));
    assert_eq!(text.matches("BUSY").count(), 1);
    // Opening again must recheck ownership and reuse the restored SSH transport.
    let before = rex_traffic.connections.load(Ordering::Relaxed);
    let (reopened, _download) = download(&rex, &target, &mut chunk).await?;
    assert_eq!(rex_traffic.connections.load(Ordering::Relaxed), before);
    drop(reopened);

    // A positive ping can precede the old path going silent. No second
    // network callback arrives, but new connections still work.
    handoff::arm(&rex_profile);
    handoff::network_changed();
    crate::worker::resume_connections();
    until("first SSH ping answered", || {
        handoff::export(&rex_profile)
            .contains("Reply")
            .then_some(())
    })
    .await?;
    rex_gate.send(Link::StallExisting)?;
    let start = std::time::Instant::now();
    let recovered_again = timeout(
        Duration::from_secs(6),
        until("terminal after late stall", || {
            let current = rex.snapshot(0)?.1;
            (current.connection_epoch != recovered.connection_epoch
                && current.frame.as_ref()?.contents().contains("RESUMED")
                && matches!(current.connection, Connection::Online(_)))
            .then_some(())
        }),
    )
    .await;
    eprintln!(
        "Late stall after {:?} {}",
        start.elapsed(),
        handoff::export(&rex_profile)
    );
    let late = handoff::export(&rex_profile);

    recovered_again.context("Rex stayed silent after successful SSH ping")??;
    assert!(
        late.contains("Timeout") && late.contains("ssh_recheck"),
        "{late}"
    );
    let restored_again = rex.snapshot(0).unwrap().1;
    assert!(!restored_again.interactive);
    assert_eq!(restored_again.selected, recovered.selected);
    input(&rex, &recovered, "OLD_PATH")?;
    input(&rex, &restored_again, "NEW_PATH")?;
    let text = terminal(&rex, "NEW_PATH").await?.frame.unwrap().contents();
    assert!(!text.contains("OLD_PATH"));
    assert_eq!(text.matches("NEW_PATH").count(), 1);
    handoff::clear();

    // A native client still reaches the same pane without the SSH relays.
    let mut direct = Backend::connect(&profile.socket).await?;
    direct.attach(&target.session).await?;
    ensure!(
        direct
            .catalog()
            .await?
            .iter()
            .any(|s| s.session_id == target.session
                && s.blocks.iter().any(|b| b.block_id == target.block))
    );
    Ok(())
}
