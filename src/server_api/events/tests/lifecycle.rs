use super::*;

#[test]
fn inactive_startup_and_queued_refresh_do_not_open_a_connection() -> Result<()> {
    let (client, listener) = server();
    let (_host, interest) = watch::channel(Interest::default());
    let (refresh, requests) = tokio::sync::mpsc::channel(1);
    refresh.try_send(())?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let reader =
                run_with_interest(client, requests, interest, |_| panic!("unexpected update"));
            tokio::pin!(reader);
            assert!(
                timeout(Duration::from_millis(100), &mut reader)
                    .await
                    .is_err()
            );
            assert_idle(&listener);
            drop(refresh);
            timeout(Duration::from_secs(1), reader).await
        })?;
    Ok(())
}

#[test]
fn live_alerts_keep_attention_only_until_push_or_permission_change() -> Result<()> {
    let (client, listener) = server();
    let visible = Interest {
        visible: true,
        alerts: true,
    };
    let alerts = Interest {
        visible: false,
        alerts: true,
    };
    let (host, interest) = watch::channel(visible);
    let (refresh, requests) = tokio::sync::mpsc::channel(1);
    let (snapshots, observed) = std::sync::mpsc::channel();
    let (changes, changed) = std::sync::mpsc::channel();
    let workspace = Workspace::Today;
    let _today = client.watch_callback(workspace, move || {
        let _ = changes.send(());
    });
    let worker = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_with_interest(client, requests, interest, |result| {
                if let Some(snapshot) = result.unwrap() {
                    snapshots.send(snapshot.notifications).unwrap();
                }
                0
            }));
    });
    let limit = Duration::from_secs(3);
    let bootstrap = || -> Result<_> {
        let mut http = receive(&listener, "GET /v1/attention?scope=live", None);
        write!(
            http,
            "HTTP/1.0 200 OK\r\nCollie-Events: {SUBPROTOCOL}\r\n\r\n{}",
            r#"{"questions":[],"waits":[],"reports":[]}"#
        )?;
        drop(http);
        assert!(observed.recv_timeout(limit)?.is_empty());
        let mut ws = upgrade(&listener, true, true, true)?;
        assert_eq!(
            serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
            Request::SubscribeAttention { revision: None }
        );
        Ok(ws)
    };
    let watch = |enabled| Request::Watch { workspace, enabled };
    let mut ws = bootstrap()?;
    assert_eq!(
        serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
        watch(true)
    );
    host.send_replace(alerts);
    assert_eq!(
        serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
        watch(false)
    );
    // An in-flight workspace response must not wake an offscreen view.
    ws.send(Message::text(serde_json::to_string(
        &Event::<()>::WorkspaceChanged {
            workspace,
            revision: Some("late".into()),
        },
    )?))?;
    ws.send(Message::text(
        serde_json::json!({
            "type":"attention", "revision":"background",
            "snapshot":{"questions":[],"waits":[],"reports":[], "notifications":[{
                "id":"0123456789abcdef0123456789abcdef","source":"agent","question":"q",
                "title":"Review","body":"Ready?","level":"info"
            }]}
        })
        .to_string(),
    ))?;
    let received = observed.recv_timeout(limit)?;
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].question.as_deref(), Some("q"));
    assert!(changed.try_recv().is_err());
    // Interrupt an established background feed. It should resubscribe
    // before the four-second poll and still leave workspace views asleep.
    drop(ws);
    let mut ws = bootstrap()?;
    ws.send(Message::Ping(Default::default()))?;
    assert!(matches!(ws.read()?, Message::Pong(_)));
    host.send_replace(visible);
    assert_eq!(
        serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
        watch(true)
    );
    host.send_replace(Interest::default());
    assert!(matches!(ws.read()?, Message::Close(_)));
    assert_idle(&listener);
    // Losing push coverage while offscreen restores the alert listener
    // without waiting for an Activity or opening any workspace observers.
    host.send_replace(alerts);
    let mut ws = bootstrap()?;
    ws.send(Message::Ping(Default::default()))?;
    assert!(matches!(ws.read()?, Message::Pong(_)));
    host.send_replace(Interest::default());
    assert!(matches!(ws.read()?, Message::Close(_)));
    drop(refresh);
    worker.join().unwrap();
    Ok(())
}

#[cfg(feature = "client")]
#[test]
#[ignore = "requires COLLIE_TEST_SERVER pointing to the Rust executable"]
fn native_background_question_posts_once_and_clears_on_answer() -> Result<()> {
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
        sync::mpsc,
    };

    struct Host(Child);
    impl Drop for Host {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let root = tempfile::tempdir()?;
    let binary = std::env::var_os("COLLIE_TEST_SERVER").context("Set COLLIE_TEST_SERVER")?;
    let command = || {
        let mut cmd = Command::new(&binary);
        cmd.env_clear()
            .env("HOME", root.path())
            .env("PATH", root.path().join("empty"))
            .env("COLLIE_SERVER_STATE", root.path())
            .stdout(Stdio::null());
        cmd
    };
    let mut host = Host(
        command()
            .args(["serve", "--port", "0"])
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let stdout = host.0.stdout.take().unwrap();
    let (ready, startup) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = ready.send(BufReader::new(stdout).lines().next());
    });
    let line = startup
        .recv_timeout(Duration::from_secs(10))?
        .context("No startup message")??;
    let address = line
        .strip_prefix("Collie Server listening on ")
        .context("Unexpected server")?;
    let token = std::fs::read_to_string(root.path().join("token"))?;
    let client = Client::with_token(&format!("http://{address}"), token.trim())?;
    let terminal = |args: &[&str]| -> Result<()> {
        ensure!(
            command()
                .env(
                    "REX_SESSION",
                    "session:00000000-0000-0000-0000-000000000001"
                )
                .env("REX_BLOCK", "block:00000000-0000-0000-0000-000000000002")
                .args(args)
                .status()?
                .success(),
            "Terminal command failed"
        );
        Ok(())
    };
    let (activity, interest) = watch::channel(Interest {
        visible: false,
        alerts: true,
    });
    let (refresh, requests) = tokio::sync::mpsc::channel(1);
    let (updates, results) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut tracker = crate::notifications::live_alerts::Tracker::default();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_with_interest(client, requests, interest, |result| {
                let mut events = vec![];
                if let Some(attention) = result.unwrap() {
                    tracker.observe(&attention, 1, 7, true, |event| events.push(event));
                }
                let _ = updates.send(events);
                0
            }));
    });
    // HTTP bootstrap followed by a WebSocket revision confirmation. Each
    // write must arrive sooner than the fastest hidden HTTP poll (4 s).
    let next = || results.recv_timeout(Duration::from_secs(3));
    assert!(next()?.is_empty());
    assert!(next()?.is_empty());
    terminal(&["ask", "--notify", "Review the result?"])?;
    let post = next()?;
    assert_eq!(post.len(), 1);
    assert_eq!(post[0]["op"], "post");
    assert_eq!(post[0]["generation"], 7);
    assert!(post[0]["id"].is_string());
    activity.send_replace(Interest {
        visible: true,
        alerts: true,
    });
    refresh.try_send(())?;
    assert!(next()?.is_empty(), "resume duplicated an alert");
    terminal(&["answer", "last"])?;
    assert_eq!(
        next()?,
        vec![serde_json::json!({"op":"remove","id":post[0]["id"],"generation":7})]
    );
    drop(refresh);
    reader.join().unwrap();
    Ok(())
}

#[test]
fn only_a_confirmed_stream_gets_one_fast_reconnect() -> Result<()> {
    let revision = "a".repeat(64);
    let empty = r#"{"questions":[],"waits":[],"reports":[]}"#;
    for confirmed in [true, false] {
        let (client, listener) = server();
        let worker = crate::server_api::Worker::with_client(client, || {}, |_| {})?;
        let bootstrap = || -> Result<()> {
            let mut http = receive(&listener, "GET /v1/attention?scope=live", None);
            write!(
                http,
                "HTTP/1.0 200 OK\r\nETag: \"{revision}\"\r\nCollie-Events: {SUBPROTOCOL}\r\n\r\n{empty}"
            )?;
            Ok(())
        };
        bootstrap()?;
        // Simulate either a server that repeatedly closes after the first
        // good message or one that never confirms the subscription at all.
        for _ in 0..if confirmed { 2 } else { 1 } {
            let mut ws = upgrade(&listener, false, false, false)?;
            assert_eq!(
                serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
                Request::SubscribeAttention {
                    revision: Some(revision.clone())
                }
            );
            if confirmed {
                ws.send(Message::text(serde_json::to_string(
                    &Event::<()>::Current {
                        revision: revision.clone(),
                    },
                )?))?;
                // Only a confirmed subscription can answer a refresh.
                worker.resume_attention();
                assert_eq!(
                    serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
                    Request::RefreshAttention
                );
            }
            drop(ws);
            bootstrap()?;
        }
        // More wakes cannot turn a broken event stream into a tight loop.
        worker.resume_attention();
        let poll = receive(
            &listener,
            "GET /v1/attention?scope=live",
            Some(&format!("\"{revision}\"")),
        );
        respond(poll, "200 OK", None, empty);
    }
    Ok(())
}
