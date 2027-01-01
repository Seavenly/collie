mod support;
use anyhow::{Context, Result, ensure};
use collie_protocol::{Event, PATH, Request, SUBPROTOCOL};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    time::timeout,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn isolated(binary: &str, root: &Path) -> Command {
    let mut command = if binary == "python3" {
        Command::new(support::python())
    } else {
        Command::new(binary)
    };
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("COLLIE_SERVER_STATE", root)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .kill_on_drop(true);
    command
}

async fn start(root: &Path) -> Result<(Child, String)> {
    start_with_path(
        root,
        std::env::join_paths([root.join("fixture-bin"), "/usr/bin".into(), "/bin".into()])?,
    )
    .await
}

async fn start_with_path(root: &Path, path: std::ffi::OsString) -> Result<(Child, String)> {
    let mut child = isolated(env!("CARGO_BIN_EXE_collie-server"), root)
        .env("PATH", path)
        .args(["serve", "--port", "0"])
        .stdout(Stdio::piped())
        .spawn()?;
    let line = timeout(
        Duration::from_secs(10),
        BufReader::new(child.stdout.take().unwrap())
            .lines()
            .next_line(),
    )
    .await??
    .context("Server exited")?;
    let address = line
        .strip_prefix("Collie Server listening on ")
        .context("Missing server address")?;
    Ok((child, address.into()))
}

async fn connect(address: &str, token: &str, protocol: &str) -> Result<Socket> {
    let mut request = format!("ws://{address}{PATH}").into_client_request()?;
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse()?);
    request
        .headers_mut()
        .insert("sec-websocket-protocol", protocol.parse()?);
    let (ws, reply) = connect_async(request).await?;
    ensure!(reply.headers()["sec-websocket-protocol"] == SUBPROTOCOL);
    Ok(ws)
}

async fn send(ws: &mut Socket, request: Request) -> Result<()> {
    ws.send(Message::text(serde_json::to_string(&request)?))
        .await?;
    Ok(())
}

async fn next(ws: &mut Socket) -> Result<Event<Value>> {
    let data = timeout(Duration::from_secs(3), ws.next())
        .await?
        .context("closed")??;
    Ok(serde_json::from_str(data.to_text()?)?)
}

async fn ask(root: &Path, prompt: &str) -> Result<()> {
    let status = isolated("python3", root)
        .arg("../scripts/reference/host.py")
        .args(["ask", prompt])
        .env(
            "REX_SESSION",
            "session:00000000-0000-0000-0000-000000000001",
        )
        .env("REX_BLOCK", "block:00000000-0000-0000-0000-000000000002")
        .stdout(Stdio::null())
        .status()
        .await?;
    ensure!(status.success());
    Ok(())
}

#[tokio::test]
async fn native_server_starts_and_streams_without_python_before_and_after_migration() -> Result<()>
{
    let home = support::tempdir()?;
    let root = home.path();
    let empty = root.join("empty-bin");
    std::fs::create_dir(&empty)?;
    let (mut first, address) = start_with_path(root, empty.clone().into_os_string()).await?;
    let secret = std::fs::read_to_string(root.join("token"))?;
    let mut ws = connect(&address, secret.trim(), SUBPROTOCOL).await?;
    send(&mut ws, Request::SubscribeAttention { revision: None }).await?;
    ensure!(matches!(next(&mut ws).await?, Event::Attention { .. }));
    first.kill().await?;

    // Pin an existing question and token across the one-time version check.
    ask(root, "Preserve this question?").await?;
    let db = rusqlite::Connection::open(root.join("attention.sqlite3"))?;
    let version =
        |db: &rusqlite::Connection| db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0));
    let current = version(&db)?;
    db.execute("ALTER TABLE agent_sessions DROP COLUMN launch_stamp", [])?;
    // A stale version stamp must not let a damaged workspace start serving.
    ensure!(
        start_with_path(root, empty.clone().into_os_string())
            .await
            .is_err()
    );
    ensure!(version(&db)? == current);
    db.pragma_update(None, "user_version", current - 1)?;
    let (mut migrated, _) = start_with_path(root, empty.clone().into_os_string()).await?;
    ensure!(version(&db)? == current);
    db.prepare("SELECT launch_stamp FROM agent_sessions")?;
    migrated.kill().await?;
    let (mut restarted, address) = start_with_path(root, empty.into_os_string()).await?;
    let mut ws = connect(&address, secret.trim(), SUBPROTOCOL).await?;
    send(&mut ws, Request::SubscribeAttention { revision: None }).await?;
    let Event::Attention { snapshot, .. } = next(&mut ws).await? else {
        anyhow::bail!("Missing migrated state")
    };
    assert_eq!(snapshot["questions"][0]["body"], "Preserve this question?");
    restarted.kill().await?;
    Ok(())
}

#[tokio::test]
async fn live_http_parity_external_writes_resume_and_recovery() -> Result<()> {
    let root = support::tempdir()?;
    let (mut child, address) = start(root.path()).await?;
    let file = std::fs::read_to_string(root.path().join("token"))?;
    let token = file.trim();
    assert!(connect(&address, "wrong", SUBPROTOCOL).await.is_err());
    assert!(connect(&address, token, "collie.events.v99").await.is_err());
    let mut a = connect(&address, token, SUBPROTOCOL).await?;
    send(&mut a, Request::SubscribeAttention { revision: None }).await?;
    let Event::Attention { revision, snapshot } = next(&mut a).await? else {
        anyhow::bail!("Missing initial state")
    };
    assert_eq!(snapshot["questions"], serde_json::json!([]));
    let mut b = connect(&address, token, SUBPROTOCOL).await?;
    send(
        &mut b,
        Request::SubscribeAttention {
            revision: Some(revision.clone()),
        },
    )
    .await?;
    assert_eq!(
        next(&mut b).await?,
        Event::Current {
            revision: revision.clone()
        }
    );
    assert!(timeout(Duration::from_millis(350), a.next()).await.is_err());
    ask(root.path(), "Review this?").await?;
    let event = next(&mut a).await?;
    assert_eq!(event, next(&mut b).await?);
    let Event::Attention {
        revision: updated,
        snapshot,
    } = event
    else {
        anyhow::bail!("Missing change")
    };
    assert_ne!(revision, updated);
    assert_eq!(snapshot["questions"][0]["body"], "Review this?");
    let output=isolated("python3",root.path()).args(["-c",r#"
import json, sys, http.client, pathlib
conn = http.client.HTTPConnection(sys.argv[1], timeout=3)
headers = {"Authorization": "Bearer " + pathlib.Path(sys.argv[2], "token").read_text().strip()}
conn.request("GET", "/v1/attention?scope=live", headers=headers)
data = json.load(conn.getresponse())
print(json.dumps(data))
conn.request("POST", "/v1/questions/" + data["questions"][0]["id"] + "/resolve", b"", headers=headers)
assert conn.getresponse().status in (200, 204)
"#, &address,root.path().to_str().unwrap()]).output().await?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(snapshot, serde_json::from_slice::<Value>(&output.stdout)?);
    let Event::Attention { snapshot, .. } = next(&mut b).await? else {
        anyhow::bail!("Missing resolution")
    };
    assert_eq!(snapshot["questions"], serde_json::json!([]));
    drop((a, b));
    child.kill().await?;
    ask(root.path(), "While offline").await?;
    let (mut child, address) = start(root.path()).await?;
    let mut c = connect(&address, token, SUBPROTOCOL).await?;
    send(
        &mut c,
        Request::SubscribeAttention {
            revision: Some(updated),
        },
    )
    .await?;
    let Event::Attention { snapshot, .. } = next(&mut c).await? else {
        anyhow::bail!("Missing recovery")
    };
    assert_eq!(snapshot["questions"][0]["body"], "While offline");
    child.kill().await?;
    Ok(())
}

#[tokio::test]
async fn native_live_reader_matches_python_and_conditional_http() -> Result<()> {
    let root = support::tempdir()?;
    let (mut child, address) = start(root.path()).await?;
    let status = isolated("python3", root.path())
        .args(["tests/parity.py", &address])
        .status()
        .await?;
    child.kill().await?;
    ensure!(status.success());
    Ok(())
}

#[tokio::test]
async fn workspace_changes_share_attention_stream_and_recover_independently() -> Result<()> {
    use collie_protocol::Workspace::{Review, Today};
    let root = support::tempdir()?;
    let config = root.path().join(".config/collie");
    let notes = root.path().join("notes");
    std::fs::create_dir_all(&config)?;
    std::fs::create_dir_all(notes.join("wiki"))?;
    std::fs::write(notes.join("wiki/inbox.md"), "## Open\n")?;
    let settings = config.join("today.json");
    let valid = serde_json::to_vec(&serde_json::json!({"notes_root":notes}))?;
    std::fs::write(&settings, &valid)?;
    let (mut child, address) = start(root.path()).await?;
    let token = std::fs::read_to_string(root.path().join("token"))?;
    let mut ws = connect(&address, token.trim(), SUBPROTOCOL).await?;
    send(&mut ws, Request::SubscribeAttention { revision: None }).await?;
    let Event::Attention { snapshot, .. } = next(&mut ws).await? else {
        anyhow::bail!("Missing initial attention")
    };
    let counts = if snapshot["today_counts"].is_null() {
        let Event::Attention { snapshot, .. } = next(&mut ws).await? else {
            anyhow::bail!("Missing startup counts")
        };
        snapshot["today_counts"].clone()
    } else {
        snapshot["today_counts"].clone()
    };
    assert_eq!(counts["open"], 0);
    send(
        &mut ws,
        Request::Watch {
            workspace: Today,
            enabled: true,
        },
    )
    .await?;
    let Event::WorkspaceChanged {
        workspace: Today,
        revision: Some(before),
    } = next(&mut ws).await?
    else {
        anyhow::bail!("Missing Today marker");
    };
    std::fs::write(notes.join("wiki/inbox.md"), "- [ ] Newly arrived")?;
    let Event::WorkspaceChanged {
        workspace: Today,
        revision: Some(after),
    } = next(&mut ws).await?
    else {
        anyhow::bail!("Missing file change");
    };
    assert_ne!(before, after);
    std::fs::write(&settings, "{")?;
    // A settings change invalidates both the workspace and its counts.
    // They share a socket but their observers run independently.
    async fn settings_change(ws: &mut Socket, valid: bool, expected: &Value) -> Result<()> {
        send(ws, Request::RefreshAttention).await?;
        let (mut attention, mut today) = (false, false);
        for _ in 0..2 {
            match next(ws).await? {
                Event::Attention { snapshot, .. } => {
                    assert_eq!(&snapshot["today_counts"], expected);
                    attention = true;
                }
                Event::WorkspaceChanged {
                    workspace: Today,
                    revision,
                } => {
                    assert_eq!(revision.is_some(), valid);
                    today = true;
                }
                other => anyhow::bail!("Unexpected event during settings change: {other:?}"),
            }
        }
        ensure!(attention && today);
        Ok(())
    }
    settings_change(&mut ws, false, &Value::Null).await?;
    send(
        &mut ws,
        Request::Watch {
            workspace: Review,
            enabled: true,
        },
    )
    .await?;
    ensure!(matches!(
        next(&mut ws).await?,
        Event::WorkspaceChanged {
            workspace: Review,
            revision: Some(_)
        }
    ));
    send(
        &mut ws,
        Request::Watch {
            workspace: Review,
            enabled: false,
        },
    )
    .await?;
    ask(root.path(), "Attention still works").await?;
    ensure!(matches!(next(&mut ws).await?, Event::Attention { .. }));
    std::fs::write(&settings, &valid)?;
    settings_change(&mut ws, true, &counts).await?;
    send(
        &mut ws,
        Request::Watch {
            workspace: Today,
            enabled: false,
        },
    )
    .await?;
    send(&mut ws, Request::RefreshAttention).await?;
    ensure!(matches!(next(&mut ws).await?, Event::Current { .. }));
    std::fs::write(notes.join("wiki/inbox.md"), "- [ ] Hidden")?;
    assert!(
        timeout(Duration::from_millis(2200), ws.next())
            .await
            .is_err()
    );
    child.kill().await?;
    Ok(())
}

#[tokio::test]
async fn review_state_and_mutations_match_python() -> Result<()> {
    let root = support::tempdir()?;
    ensure!(
        isolated("python3", root.path())
            .args(["tests/review.py", "prepare"])
            .status()
            .await?
            .success()
    );
    let (mut child, address) = start(root.path()).await?;
    std::fs::write(
        root.path().join("server-pid"),
        child.id().unwrap().to_string(),
    )?;
    let status = isolated("python3", root.path())
        .args(["tests/review.py", &address])
        .status()
        .await?;
    child.kill().await?;
    ensure!(status.success());
    Ok(())
}

#[tokio::test]
async fn native_waits_survive_restarts_and_slow_providers() -> Result<()> {
    let root = support::tempdir()?;
    let status = timeout(
        Duration::from_secs(35),
        isolated("python3", root.path())
            .args(["tests/waits.py", env!("CARGO_BIN_EXE_collie-server")])
            .status(),
    )
    .await??;
    ensure!(status.success());
    Ok(())
}

#[tokio::test]
async fn timer_completion_reaches_live_and_reconnecting_subscribers() -> Result<()> {
    let root = support::tempdir()?;
    let (mut child, address) = start(root.path()).await?;
    let token = std::fs::read_to_string(root.path().join("token"))?;
    let mut client = connect(&address, token.trim(), SUBPROTOCOL).await?;
    send(&mut client, Request::SubscribeAttention { revision: None }).await?;
    let Event::Attention { revision, .. } = next(&mut client).await? else {
        anyhow::bail!("Missing initial state")
    };
    let status = isolated(env!("CARGO_BIN_EXE_collie-server"), root.path())
        .env("PATH", "/nonexistent")
        .env(
            "REX_SESSION",
            "session:00000000-0000-0000-0000-000000000001",
        )
        .env("REX_BLOCK", "block:00000000-0000-0000-0000-000000000002")
        .args(["wait", "--seconds", "1", "Review result"])
        .status()
        .await?;
    ensure!(status.success());
    let completed = timeout(Duration::from_secs(5), async {
        loop {
            let Event::Attention { snapshot, .. } = next(&mut client).await? else {
                anyhow::bail!("Missing wait update")
            };
            if snapshot["waits"][0]["ready"] == true {
                break Ok::<_, anyhow::Error>(snapshot);
            }
        }
    })
    .await??;
    let alerts = completed["notifications"].as_array().unwrap();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0]["id"], completed["waits"][0]["id"]);
    assert_eq!(alerts[0]["source"], "wait");
    assert!(
        alerts[0]["body"]
            .as_str()
            .unwrap()
            .starts_with("Review result · ")
    );
    drop(client);
    let mut resumed = connect(&address, token.trim(), SUBPROTOCOL).await?;
    send(
        &mut resumed,
        Request::SubscribeAttention {
            revision: Some(revision),
        },
    )
    .await?;
    let Event::Attention { snapshot, .. } = next(&mut resumed).await? else {
        anyhow::bail!("Missing recovered wait")
    };
    assert_eq!(snapshot["notifications"], completed["notifications"]);
    child.kill().await?;
    Ok(())
}

#[tokio::test]
async fn tool_hooks_interoperate_across_upgrade_without_python_on_path() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/hooks.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Hook compatibility failed");
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn adopt_idle_rex_conversations() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/adoption.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Rex adoption failed");
    Ok(())
}

#[tokio::test]
async fn registration_tracks_worktree_ownership_and_cleanup() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/registration.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Registration compatibility failed");
    Ok(())
}

#[tokio::test]
async fn decision_inbox_round_trip() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/decisions.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Decision lifecycle failed");
    Ok(())
}

#[tokio::test]
async fn session_handoffs_match_offline_without_python_on_path() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/session.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Session handoff compatibility failed");
    Ok(())
}

#[tokio::test]
async fn report_patch_links_match_across_upgrades() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/patch.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Report patch compatibility failed");
    Ok(())
}

#[tokio::test]
async fn offline_brief_validation_and_publication() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/brief.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Brief compatibility failed");
    Ok(())
}

#[tokio::test]
async fn standup_claims_and_recovery_survive_restart() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/scheduler.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Standup scheduler failed");
    Ok(())
}

#[tokio::test]
async fn provider_launches_and_hooks_match_without_python_on_path() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/provider.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Provider launch compatibility failed");
    Ok(())
}

#[tokio::test]
async fn project_discovery_matches_host_and_refreshes() -> Result<()> {
    let root = support::tempdir()?;
    let (mut child, address) = start(root.path()).await?;
    let status = isolated("python3", root.path())
        .args(["tests/projects.py", &address])
        .status()
        .await?;
    child.kill().await?;
    ensure!(status.success());
    Ok(())
}

#[tokio::test]
async fn native_attention_and_missed_stop_survive_stalled_maintenance() -> Result<()> {
    use rusqlite::{Connection, params};
    use std::fs;
    let root = support::tempdir()?;
    let dir = root.path();
    use std::os::unix::fs::PermissionsExt;
    // This fixture verifies recovery of inferred questions on opted-out hosts.
    fs::create_dir_all(dir.join(".config/collie"))?;
    fs::write(
        dir.join(".config/collie/turn-briefs.json"),
        r#"{"decision_inbox":false}"#,
    )?;
    let bin = dir.join("fixture-bin");
    fs::create_dir(&bin)?;
    let cli = bin.join("tuicr");
    fs::write(&cli, "#!/bin/sh\ntouch \"$HOME/blocked\"\nexec sleep 10\n")?;
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o700))?;
    let (mut child, address) = start(dir).await?;
    let agent = "a".repeat(32);
    let thread = uuid::Uuid::new_v4().to_string();
    let transcript = dir
        .join(".claude/projects/fixture")
        .join(format!("{thread}.jsonl"));
    fs::create_dir_all(transcript.parent().unwrap())?;
    fs::write(
        &transcript,
        concat!(
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Ready. Should I publish it?"}]}}"#,
            "\n",
            r#"{"type":"system","subtype":"stop_hook_summary","timestamp":"2025-02-03T01:02:03Z"}"#,
            "\n"
        ),
    )?;
    fs::File::open(&transcript)?
        .set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1738544560))?;
    let db = Connection::open(dir.join("attention.sqlite3"))?;
    db.execute(
        "INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title,checkout_root)
        VALUES(?,'claude',?,'session:00000000-0000-0000-0000-000000000003',
        'block:00000000-0000-0000-0000-000000000004','/work','Task','/work')",
        params![agent, thread],
    )?;
    db.execute("INSERT INTO agent_activity(agent,phase,revision,changed_at) VALUES(?,'working',4,1738544520)",[&agent])?;
    let token = fs::read_to_string(dir.join("token"))?;
    let mut ws = connect(&address, token.trim(), SUBPROTOCOL).await?;
    send(&mut ws, Request::SubscribeAttention { revision: None }).await?;
    timeout(Duration::from_secs(3), async {
        loop {
            let Event::Attention { snapshot, .. } = next(&mut ws).await? else {
                anyhow::bail!("missing live state")
            };
            if snapshot["agents"][0]["phase"] == "done" {
                assert_eq!(snapshot["questions"][0]["body"], "Should I publish it?");
                break;
            }
        }
        while !dir.join("blocked").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    ask(dir, "Another task?").await?;
    let Event::Attention { snapshot, .. } = next(&mut ws).await? else {
        anyhow::bail!("missing external change")
    };
    assert_eq!(snapshot["questions"].as_array().unwrap().len(), 2);
    assert_eq!(
        db.query_row(
            "SELECT revision FROM agent_activity WHERE agent=?",
            [agent],
            |r| r.get::<_, i64>(0)
        )?,
        5
    );
    child.kill().await?;
    Ok(())
}

#[tokio::test]
async fn engineering_editions_use_verified_sources_and_preserve_saved_stories() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/engineering.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Engineering Brief compatibility failed");
    Ok(())
}

#[tokio::test]
async fn engineering_watch_observes_a_save_from_another_client() -> Result<()> {
    use collie_protocol::Workspace::Engineering;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let root = support::tempdir()?;
    let (mut child, address) = start(root.path()).await?;
    let token = std::fs::read_to_string(root.path().join("token"))?;
    let token = token.trim();
    let db = rusqlite::Connection::open(root.path().join("attention.sqlite3"))?;
    db.execute("INSERT INTO engineering_stories(id,edition,url,event,headline,data) VALUES(1,1,'example.org?','event','story','{}')",[])?;
    let mut ws = connect(&address, token, SUBPROTOCOL).await?;
    send(&mut ws, Request::SubscribeAttention { revision: None }).await?;
    send(
        &mut ws,
        Request::Watch {
            workspace: Engineering,
            enabled: true,
        },
    )
    .await?;
    async fn revision(ws: &mut Socket) -> Result<String> {
        loop {
            if let Event::WorkspaceChanged {
                workspace: Engineering,
                revision: Some(value),
            } = next(ws).await?
            {
                return Ok(value);
            }
        }
    }
    let first = timeout(Duration::from_secs(4), revision(&mut ws)).await??;
    let post = |value: &str| {
        format!(
            "POST /v1/today/engineering HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{value}",
            value.len()
        )
    };
    for (value, expected) in [(2, 409), (1, 200)] {
        let mut stream = TcpStream::connect(&address).await?;
        let body = serde_json::json!({"action":"saved","story":1,"value":value,"view":"saved"});
        stream.write_all(post(&body.to_string()).as_bytes()).await?;
        let mut response = String::new();
        timeout(Duration::from_secs(4), stream.read_to_string(&mut response)).await??;
        assert!(
            response.starts_with(&format!("HTTP/1.1 {expected}")),
            "{response}"
        );
        if expected == 409 {
            assert!(
                timeout(Duration::from_millis(150), revision(&mut ws))
                    .await
                    .is_err()
            );
        }
    }
    assert_ne!(
        first,
        timeout(Duration::from_secs(4), revision(&mut ws)).await??
    );
    child.kill().await?;
    Ok(())
}

#[tokio::test]
async fn turn_briefs_preserve_question_ids_and_superseded_jobs() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/turn_briefs.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Turn brief compatibility failed");
    Ok(())
}

#[tokio::test]
async fn epic_observes_external_ledger_writes_and_reconnects() -> Result<()> {
    use collie_protocol::Workspace::Epic;
    use std::fs;
    let root = support::tempdir()?;
    let runs = root.path().join(".agent-teams/runs");
    fs::create_dir_all(runs.join("epic-TASK-1"))?;
    fs::create_dir_all(runs.join("run1/gate"))?;
    fs::write(
        runs.join("epic-TASK-1/epic.json"),
        r#"{"stories":{"TASK-2":{"runs":["run1"]}}}"#,
    )?;
    let (mut child, address) = start(root.path()).await?;
    let token = fs::read_to_string(root.path().join("token"))?;
    let mut last = None;
    for turn in 0..2 {
        let mut ws = connect(&address, token.trim(), SUBPROTOCOL).await?;
        send(&mut ws, Request::SubscribeAttention { revision: None }).await?;
        send(
            &mut ws,
            Request::Watch {
                workspace: Epic,
                enabled: true,
            },
        )
        .await?;
        let marker = async |ws: &mut Socket| -> Result<String> {
            loop {
                if let Event::WorkspaceChanged {
                    workspace: Epic,
                    revision: Some(id),
                } = next(ws).await?
                {
                    return Ok(id);
                }
            }
        };
        let initial = marker(&mut ws).await?;
        if let Some(last) = last {
            assert_eq!(last, initial);
        }
        fs::write(
            runs.join("run1/gate/ledger.json"),
            format!(r#"[{{"kind":"suite","slice":"s1","exit":{turn}}}]"#),
        )?;
        let new = marker(&mut ws).await?;
        assert_ne!(new, initial);
        last = Some(new);
        ws.close(None).await?;
    }
    child.kill().await?;
    Ok(())
}

#[tokio::test]
async fn epic_sources_reuse_links_and_survive_rollback() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/epic.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Epic source compatibility failed");
    Ok(())
}

#[tokio::test]
async fn chat_scopes_incremental_reads_to_the_verified_agent() -> Result<()> {
    // Force the long-address path even on Linux with a short TMPDIR.
    let parent = support::tempdir()?;
    let root = tempfile::Builder::new().prefix(&"x".repeat(90)).tempdir_in(parent.path())?;
    let (mut child, address) = start(root.path()).await?;
    let status = isolated("python3", root.path())
        .args(["tests/chat.py", &address, env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    child.kill().await?;
    ensure!(status.success());
    Ok(())
}

#[tokio::test]
async fn inbox_queues_during_work_and_retries_after_a_draft() -> Result<()> {
    let root = support::tempdir()?;
    let status = isolated("python3", root.path())
        .args(["tests/inbox_delivery.py", env!("CARGO_BIN_EXE_collie-server")])
        .status()
        .await?;
    ensure!(status.success(), "Inbox delivery failed");
    Ok(())
}
