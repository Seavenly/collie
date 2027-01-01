//! Switch to the versioned event stream only after an authenticated HTTP
//! snapshot advertises it. A failed stream always revalidates through HTTP.
use super::{Attention, Client, SnapshotValidator};
use crate::polling::Interest;
use anyhow::{Context, Result, bail, ensure};
use collie_protocol::{Event, PATH, Request, SUBPROTOCOL, Workspace};
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::{
    net::TcpStream,
    sync::{mpsc::Receiver, watch},
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};

type Socket = WebSocketStream<TcpStream>;
type Read = std::result::Result<Option<Attention>, String>;

async fn open(client: &Client) -> Result<(Socket, bool, bool, bool)> {
    // Client validates an IPv4 loopback origin with no userinfo or path.
    // Never accept a URL supplied by a remote response or follow redirects.
    let address = client
        .origin
        .strip_prefix("http://")
        .context("Missing server address")?;
    let mut request = format!("ws://{address}{PATH}").into_client_request()?;
    let mut authorization = client.authorization.parse::<ureq::http::HeaderValue>()?;
    authorization.set_sensitive(true);
    request.headers_mut().insert("authorization", authorization);
    request
        .headers_mut()
        .insert("sec-websocket-protocol", SUBPROTOCOL.parse()?);
    let stream = TcpStream::connect(address).await?;
    stream.set_nodelay(true)?;
    let (ws, response) = tokio_tungstenite::client_async(request, stream).await?;
    ensure!(
        response
            .headers()
            .get("sec-websocket-protocol")
            .is_some_and(|h| h == SUBPROTOCOL),
        "Incompatible Collie Server version"
    );
    client.topics.record_reference_host(response.headers());
    client.topics.trails.store(
        response
            .headers()
            .get(collie_protocol::TRAILS_HEADER)
            .is_some_and(|v| v == "v1"),
        std::sync::atomic::Ordering::Relaxed,
    );
    client.topics.flock.store(
        response
            .headers()
            .get(collie_protocol::FLOCK_HEADER)
            .is_some_and(|v| v == "v1"),
        std::sync::atomic::Ordering::Relaxed,
    );
    client.topics.workflows.store(
        response
            .headers()
            .get(collie_protocol::WORKFLOWS_HEADER)
            .is_some_and(|v| v == "v1"),
        std::sync::atomic::Ordering::Relaxed,
    );
    let supports_workspaces = response
        .headers()
        .get(collie_protocol::WORKSPACES_HEADER)
        .is_some_and(|v| v == collie_protocol::WORKSPACES_VERSION);
    let engineering = response
        .headers()
        .get(collie_protocol::ENGINEERING_HEADER)
        .is_some_and(|v| v == collie_protocol::WORKSPACES_VERSION);
    let epic = response
        .headers()
        .get(collie_protocol::EPIC_HEADER)
        .is_some_and(|v| v == collie_protocol::WORKSPACES_VERSION);
    Ok((ws, supports_workspaces, engineering, epic))
}

async fn send(ws: &mut Socket, message: Request) -> Result<()> {
    timeout(
        Duration::from_secs(3),
        ws.send(Message::text(serde_json::to_string(&message)?)),
    )
    .await??;
    Ok(())
}

pub(super) fn visible() -> bool {
    #[cfg(all(target_os = "android", collie_webview))]
    return crate::android_host::interest().visible;
    #[cfg(not(all(target_os = "android", collie_webview)))]
    true
}

fn listening(interest: Interest) -> bool {
    interest.visible || interest.alerts
}

async fn subscribe(
    client: &Client,
    mut revision: Option<String>,
    requests: &mut Receiver<()>,
    interest: &mut watch::Receiver<Interest>,
    publish: &mut impl FnMut(Read) -> u8,
) -> Result<()> {
    let (mut ws, supports_workspaces, engineering, epic) =
        timeout(Duration::from_secs(5), open(client)).await??;
    send(
        &mut ws,
        Request::SubscribeAttention {
            revision: revision.clone(),
        },
    )
    .await?;
    let mut changes = client.topics.changes();
    let mut watching = [false; 4];
    if supports_workspaces {
        changes.mark_changed();
    }
    let mut pending = true;
    let mut deadline = Instant::now() + Duration::from_secs(12);
    while listening(*interest.borrow()) {
        tokio::select! {
            changed = interest.changed() => {
                if changed.is_err() { return Ok(()); }
                // Keep a single attention stream for the fallback alert
                // listener. Only visible views need workspace observers.
                if supports_workspaces { changes.mark_changed(); }
            }
            _ = changes.changed(), if supports_workspaces => {
                for (active,workspace) in watching.iter_mut().zip([Workspace::Review,Workspace::Today,Workspace::Engineering,Workspace::Epic]) {
                    if workspace == Workspace::Engineering && !engineering { continue; }
                    if workspace == Workspace::Epic && !epic { continue; }
                    let enabled=interest.borrow().visible && client.topics.wanted(workspace);
                    if *active!=enabled {
                        send(&mut ws,Request::Watch{workspace,enabled}).await?;
                        *active=enabled;
                        if !enabled { client.topics.notify(workspace, false); }
                    }
                }
            }
            _ = tokio::time::sleep_until(deadline) => bail!("Attention stream timed out"),
            refresh = requests.recv(), if !pending => {
                if refresh.is_none() { return Ok(()); }
                send(&mut ws, Request::RefreshAttention).await?;
                pending=true;
                deadline=Instant::now()+Duration::from_secs(12);
            }
            message = ws.next() => {
                let update = match message.context("Attention stream closed")?? {
                    Message::Ping(_) => {
                        timeout(Duration::from_secs(3),ws.flush()).await??;
                        if pending { continue; }
                        None
                    }
                    Message::Text(text) => match serde_json::from_str::<Event<Attention>>(&text)? {
                        Event::WorkspaceChanged{workspace,revision} if supports_workspaces => {
                            ensure!(revision.as_ref().is_none_or(|s|!s.is_empty() && s.len()<=128),"Invalid workspace revision");
                            // A final update can race the unsubscribe.
                            if interest.borrow().visible && client.topics.wanted(workspace) {
                                client.topics.notify(workspace,revision.is_some());
                            }
                            // A workspace update cannot confirm attention health.
                            continue;
                        }
                        Event::Attention {revision:next,snapshot} => {
                            ensure!(!next.is_empty() && next.len()<=128,"Invalid attention revision");
                            revision=Some(next);
                            Some(snapshot)
                        }
                        Event::Current {revision:current} if revision.as_ref()==Some(&current) => None,
                        _ => bail!("Attention unavailable or out of sync"),
                    }
                    _ => bail!("Unexpected message on attention stream"),
                };
                pending=false;
                deadline=Instant::now()+Duration::from_secs(35);
                publish(Ok(update));
            }
        }
    }
    // Do not let a stalled SSH forward hold up a later resume.
    let _ = timeout(Duration::from_secs(1), ws.close(None)).await;
    Ok(())
}

async fn wait(
    requests: &mut Receiver<()>,
    interest: &mut watch::Receiver<Interest>,
    misses: u8,
) -> bool {
    let started = Instant::now();
    loop {
        let current = *interest.borrow_and_update();
        let (foreground, background) = crate::polling::current().attention_retry(misses);
        let delay = if current.visible {
            foreground
        } else {
            background
        };
        tokio::select! {
            request = requests.recv() => {
                if request.is_none() { return false; }
                if listening(*interest.borrow()) { return true; }
            }
            changed = interest.changed() => {
                if changed.is_err() { return false; }
                let next = *interest.borrow();
                if listening(next) && (!listening(current) || (next.visible && !current.visible)) {
                    return true;
                }
            }
            _ = tokio::time::sleep_until(started + delay), if listening(current) => {
                if *interest.borrow() == current { return true; }
            }
        }
    }
}

pub(super) async fn run(client: Client, requests: Receiver<()>, publish: impl FnMut(Read) -> u8) {
    #[cfg(all(target_os = "android", collie_webview))]
    let interest = crate::android_host::catalog_interest();
    #[cfg(not(all(target_os = "android", collie_webview)))]
    let (_desktop, interest) = watch::channel(Interest {
        visible: true,
        alerts: false,
    });
    run_with_interest(client, requests, interest, publish).await;
}

async fn run_with_interest(
    client: Client,
    mut requests: Receiver<()>,
    mut interest: watch::Receiver<Interest>,
    mut publish: impl FnMut(Read) -> u8,
) {
    let mut validator = SnapshotValidator::default();
    let mut retry = Instant::now();
    let mut next_fast_retry = retry;
    loop {
        // A service can outlive the Activity. When push takes over, wait
        // for new demand without a timer, including on cold startup.
        while !listening(*interest.borrow_and_update()) {
            tokio::select! {
                changed = interest.changed() => if changed.is_err() { return; },
                request = requests.recv() => if request.is_none() { return; },
            }
        }
        if requests.is_closed() {
            break;
        }
        let result = client.poll_attention(Duration::from_secs(3), &mut validator);
        let stream = result.is_ok()
            && validator.events
            && listening(*interest.borrow())
            && Instant::now() >= retry;
        let misses = publish(result.map_err(|e| e.to_string()));
        if stream {
            let revision = validator
                .last
                .as_ref()
                .and_then(|(_, etag)| etag.to_str().ok())
                .and_then(collie_protocol::attention_revision)
                .map(str::to_owned);
            // An upgrade alone does not establish a working feed. The
            // subscriber publishes only after validating attention state.
            let mut confirmed = false;
            let outcome = subscribe(
                &client,
                revision,
                &mut requests,
                &mut interest,
                &mut |update| {
                    confirmed = true;
                    publish(update)
                },
            )
            .await;
            for workspace in [
                Workspace::Review,
                Workspace::Today,
                Workspace::Engineering,
                Workspace::Epic,
            ] {
                client.topics.notify(workspace, false);
            }
            // The stream may have replaced the validated HTTP state. Never
            // accept a 304 against a snapshot that is no longer displayed.
            validator.reset();
            if outcome.is_ok() {
                // Suspension and worker shutdown are intentional. Recheck
                // demand immediately in case it changed during the close.
                continue;
            }
            // A dropped working stream often means the SSH path changed.
            // Revalidate over HTTP immediately and let the first successful
            // read restore subscriptions. Limit this to one fast retry per
            // window even if the server acknowledges and closes in a loop.
            let now = Instant::now();
            let deadline = now + Duration::from_secs(15);
            if confirmed && now >= next_fast_retry {
                next_fast_retry = deadline;
                continue;
            }
            retry = deadline;
            if interest.borrow().visible {
                continue;
            }
        }
        if !wait(&mut requests, &mut interest, misses).await {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_api::attention_tests::{assert_idle, receive, respond, server};
    use std::io::Write;
    use tokio_tungstenite::tungstenite::{
        accept_hdr,
        handshake::server::{Request as Upgrade, Response},
    };

    fn upgrade(
        listener: &std::net::TcpListener,
        workspaces: bool,
        engineering: bool,
        epic: bool,
    ) -> Result<tokio_tungstenite::tungstenite::WebSocket<std::net::TcpStream>> {
        let limit = Duration::from_secs(3);
        let deadline = Instant::now() + limit;
        loop {
            ensure!(Instant::now() < deadline, "Missing event subscription");
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            stream.set_nonblocking(false)?;
            stream.set_read_timeout(Some(limit))?;
            if let Ok(ws) = accept_hdr(stream, |req: &Upgrade, mut reply: Response| {
                assert_eq!(req.uri().path(), PATH);
                assert_eq!(
                    req.headers()["authorization"],
                    format!("Bearer {}", "a".repeat(64))
                );
                reply
                    .headers_mut()
                    .insert("sec-websocket-protocol", SUBPROTOCOL.parse().unwrap());
                if workspaces {
                    reply.headers_mut().insert(
                        collie_protocol::WORKSPACES_HEADER,
                        collie_protocol::WORKSPACES_VERSION.parse().unwrap(),
                    );
                }
                if epic {
                    reply.headers_mut().insert(
                        collie_protocol::EPIC_HEADER,
                        collie_protocol::WORKSPACES_VERSION.parse().unwrap(),
                    );
                }
                if engineering {
                    reply.headers_mut().insert(
                        collie_protocol::ENGINEERING_HEADER,
                        collie_protocol::WORKSPACES_VERSION.parse().unwrap(),
                    );
                }
                Ok(reply)
            }) {
                return Ok(ws);
            }
        }
    }

    mod lifecycle;

    #[test]
    fn epic_negotiates_and_retains_a_change_until_the_current_read_finishes() -> Result<()> {
        for supported in [false, true] {
            let (client, listener) = server();
            let server_api = crate::server_api::Worker::with_client(client, || {}, |_| {})?;
            let mut http = receive(&listener, "GET /v1/attention?scope=live", None);
            write!(
                http,
                "HTTP/1.0 200 OK\r\nCollie-Events: {SUBPROTOCOL}\r\n\r\n{}",
                r#"{"questions":[],"waits":[],"reports":[]}"#
            )?;
            drop(http);
            let mut ws = upgrade(&listener, true, true, supported)?;
            assert_eq!(
                serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
                Request::SubscribeAttention { revision: None }
            );
            let (wake, signal) = std::sync::mpsc::channel();
            let mut worker = server_api.epic(move || {
                let _ = wake.send(());
            })?;
            let normal = Duration::from_secs(15);
            assert!(!worker.watch(true, false));
            assert_eq!(worker.delay(normal, true), normal);
            if !supported {
                let today = server_api.today(|| {})?;
                let _watch = today.watch_engineering();
                assert_eq!(
                    serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
                    Request::Watch {
                        workspace: Workspace::Engineering,
                        enabled: true
                    }
                );
                continue;
            }
            let workspace = Workspace::Epic;
            assert_eq!(
                serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
                Request::Watch {
                    workspace,
                    enabled: true
                }
            );
            ws.send(Message::text(serde_json::to_string(
                &Event::<()>::WorkspaceChanged {
                    workspace,
                    revision: Some("changed".into()),
                },
            )?))?;
            signal.recv_timeout(Duration::from_secs(3))?;
            assert!(!worker.watch(true, true));
            assert!(worker.watch(true, false));
            assert!(!worker.watch(true, false));
            assert_eq!(worker.delay(normal, true), Duration::from_secs(60));
            assert_eq!(worker.delay(normal, false), normal);
            assert!(!worker.watch(false, false));
            assert_eq!(
                serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
                Request::Watch {
                    workspace,
                    enabled: false
                }
            );
        }
        Ok(())
    }

    #[test]
    fn engineering_requires_negotiation_and_drops_its_watch_with_the_reader() -> Result<()> {
        for supported in [false, true] {
            let (client, listener) = server();
            let server_api = crate::server_api::Worker::with_client(client, || {}, |_| {})?;
            let mut http = receive(&listener, "GET /v1/attention?scope=live", None);
            write!(
                http,
                "HTTP/1.0 200 OK\r\nCollie-Events: {SUBPROTOCOL}\r\n\r\n{}",
                r#"{"questions":[],"waits":[],"reports":[]}"#
            )?;
            drop(http);
            let mut ws = upgrade(&listener, true, supported, false)?;
            assert_eq!(
                serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
                Request::SubscribeAttention { revision: None }
            );
            let (wake, signal) = std::sync::mpsc::channel();
            let worker = server_api.today(move || {
                let _ = wake.send(());
            })?;
            let watch = worker.watch_engineering();
            assert_eq!(watch.progress_interval(), Duration::from_secs(12));
            if !supported {
                // A known topic still works. Sending an unsupported request
                // first would disconnect this older server.
                let review = server_api.review(|| {})?;
                review.send(crate::review::Action::Watch(Some(Duration::from_secs(30))))?;
                respond(
                    receive(&listener, "GET /v1/review", None),
                    "200 OK",
                    None,
                    r#"{"repositories":[],"pulls":[],"registry":[],"errors":[],"refreshing":false}"#,
                );
                assert_eq!(
                    serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
                    Request::Watch {
                        workspace: Workspace::Review,
                        enabled: true
                    }
                );
                continue;
            }
            let workspace = Workspace::Engineering;
            assert_eq!(
                serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
                Request::Watch {
                    workspace,
                    enabled: true
                }
            );
            ws.send(Message::text(serde_json::to_string(
                &Event::<()>::WorkspaceChanged {
                    workspace,
                    revision: Some("new".into()),
                },
            )?))?;
            signal.recv_timeout(Duration::from_secs(3))?;
            assert!(watch.changed());
            assert!(!watch.changed());
            assert_eq!(watch.progress_interval(), Duration::from_secs(60));
            drop(watch);
            assert_eq!(
                serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
                Request::Watch {
                    workspace,
                    enabled: false
                }
            );
        }
        Ok(())
    }

    #[test]
    fn workspace_watch_revalidates_on_change_and_falls_back_on_failure() -> Result<()> {
        use crate::review::Action;
        let (client, listener) = server();
        let server_api = crate::server_api::Worker::with_client(client, || {}, |_| {})?;
        let mut http = receive(&listener, "GET /v1/attention?scope=live", None);
        let empty = r#"{"questions":[],"waits":[],"reports":[]}"#;
        write!(
            http,
            "HTTP/1.0 200 OK\r\nCollie-Events: {SUBPROTOCOL}\r\n\r\n{empty}"
        )?;
        drop(http);
        let mut ws = upgrade(&listener, true, false, false)?;
        assert_eq!(
            serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
            Request::SubscribeAttention { revision: None }
        );
        ws.send(Message::text(serde_json::json!({"type":"attention","revision":"initial","snapshot":serde_json::from_str::<serde_json::Value>(empty)?}).to_string()))?;
        let review = server_api.review(|| {})?;
        let get = |tag| receive(&listener, "GET /v1/review", tag);
        let tag = Some("\"feed\"");
        let body = r#"{"repositories":[],"pulls":[],"registry":[],"errors":[],"refreshing":false}"#;
        review.send(Action::Watch(Some(Duration::from_millis(300))))?;
        respond(get(None), "200 OK", tag, body);
        let watch = |enabled| Request::Watch {
            workspace: Workspace::Review,
            enabled,
        };
        assert_eq!(
            serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
            watch(true)
        );
        let changed = |revision| {
            Message::text(
                serde_json::to_string(&Event::<()>::WorkspaceChanged {
                    workspace: Workspace::Review,
                    revision,
                })
                .unwrap(),
            )
        };
        ws.send(changed(Some("initial".into())))?;
        respond(get(tag), "304 Not Modified", tag, "");
        std::thread::sleep(Duration::from_millis(650));
        assert_idle(&listener);
        ws.send(changed(Some("new".into())))?;
        respond(get(tag), "200 OK", tag, &body.replace("false", "true"));
        ws.send(changed(None))?;
        respond(get(tag), "304 Not Modified", tag, "");
        let pending = get(tag);
        review.send(Action::Watch(None))?;
        respond(pending, "304 Not Modified", tag, "");
        assert_eq!(
            serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
            watch(false)
        );
        assert_eq!(review.updates().count(), 2);
        Ok(())
    }

    #[test]
    fn stream_resumes_http_revision_and_revalidates_after_disconnect() -> Result<()> {
        let (client, listener) = server();
        let (observed, updates) = std::sync::mpsc::channel();
        let worker = crate::server_api::Worker::with_client(
            client,
            || {},
            move |attention| {
                let _ = observed.send(attention.questions.len());
            },
        )?;
        let revision = "e".repeat(64);
        let empty = r#"{"questions":[],"waits":[],"reports":[]}"#;
        let mut http = receive(&listener, "GET /v1/attention?scope=live", None);
        write!(
            http,
            "HTTP/1.0 200 OK\r\nETag: \"{revision}\"\r\nCollie-Events: {SUBPROTOCOL}\r\n\r\n{empty}"
        )?;
        drop(http);
        let limit = Duration::from_secs(3);
        assert_eq!(updates.recv_timeout(limit)?, 0);
        let mut ws = upgrade(&listener, false, false, false)?;
        assert_eq!(
            serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
            Request::SubscribeAttention {
                revision: Some(revision.clone())
            }
        );
        ws.send(Message::text(serde_json::to_string(
            &Event::<()>::Current { revision },
        )?))?;
        worker.resume_attention();
        assert_eq!(
            serde_json::from_str::<Request>(ws.read()?.to_text()?)?,
            Request::RefreshAttention
        );
        ws.send(Message::text(serde_json::json!({
            "type":"attention", "revision":"updated",
            "snapshot":{"questions":[{"id":"q","session":"s","block":"b","body":"Check?"}],"waits":[],"reports":[]}
        }).to_string()))?;
        assert_eq!(updates.recv_timeout(limit)?, 1);
        // Longer than the normal foreground interval. No parallel HTTP poll.
        std::thread::sleep(Duration::from_millis(1200));
        assert_idle(&listener);
        drop(ws);
        respond(
            receive(&listener, "GET /v1/attention?scope=live", None),
            "200 OK",
            None,
            empty,
        );
        assert_eq!(updates.recv_timeout(limit)?, 0);
        Ok(())
    }
}
