use super::*;
use crate::database;
use axum::{body::Body, http::HeaderValue};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{collections::VecDeque, os::unix::fs::PermissionsExt, sync::Mutex as Lock};

#[derive(Default, Clone)]
pub(super) struct Fake {
    pub(super) sent: Arc<Lock<Vec<Value>>>,
    outcomes: Arc<Lock<VecDeque<Result<Outcome>>>>,
}
#[async_trait::async_trait]
impl Sender for Fake {
    async fn send(&self, message: Value) -> Result<Outcome> {
        self.sent.lock().unwrap().push(message);
        self.outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(Outcome::Accepted))
    }
}
pub(super) fn registration() -> Value {
    json!({"binding":"a".repeat(32),"project":"fixture","secret":STANDARD.encode(std::array::from_fn::<_,32,_>(|i| i as u8)),"token":"first".repeat(6)})
}

#[test]
fn android_push_envelope() -> Result<()> {
    let device = Device::parse(&registration(), &"a".repeat(32), "fixture", 123)?;
    let message = envelope::message(&device, "event", json!({"title":"Café · done"}), 123)?;
    let data = &message["message"]["data"];
    assert_eq!(data["binding"], device.binding);
    assert_eq!(data.as_object().unwrap().len(), 2);
    assert!(!message.to_string().contains("Café"));
    let sealed = data["sealed"].as_str().unwrap();
    assert!(STANDARD.decode(sealed)?.len() > 28);
    if let Some(path) = std::env::var_os("COLLIE_TEST_PUSH_ENVELOPE") {
        std::fs::write(path, format!("{sealed}\n"))?;
    }
    Ok(())
}

// The push registry refuses to open through a symlink. On macOS the system
// temporary directory is under /var, a symlink to /private/var.
fn state() -> Result<tempfile::TempDir> {
    Ok(tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)?)
}

#[tokio::test]
async fn authenticated_registration_validates_before_replacing() -> Result<()> {
    let root = state()?;
    database::initialize(root.path())?;
    let fake = Fake::default();
    let (push, _) = Push::open(root.path(), "fixture".into(), fake.clone())?;
    let request = |token, data: Value| {
        Request::post("/v1/push/register")
            .header(header::AUTHORIZATION, token)
            .body(Body::from(data.to_string()))
            .unwrap()
    };
    let auth = "Bearer test";
    let service = Service {
        reference_host: None,
        default_space: Default::default(),
        root: Arc::new(root.path().to_owned()),
        github: Default::default(),
        authorization: HeaderValue::from_static(auth),
        attention: Default::default(),
        archive: Default::default(),
        usage: Default::default(),
        health: Default::default(),
        projects: Default::default(),
        contexts: Default::default(),
        runtime: Default::default(),
        epics: Default::default(),
        overviews: Default::default(),
        cleanups: std::sync::Arc::new(crate::cleanup::Runs::new().unwrap()),
        registry: Default::default(),
        review_terminals: Default::default(),
        inbox: Default::default(),
        waits: Default::default(),
        workflows_ready: tokio::sync::watch::Sender::new(false),
        today: Default::default(),
        push: Default::default(),
    };
    assert_eq!(
        handle(&service, request(auth, registration()))
            .await
            .unwrap_err(),
        StatusCode::NOT_FOUND
    );
    let prepare = json!({"op":"prepare"});
    assert_eq!(
        handle(&service, request("Bearer wrong", prepare.clone()))
            .await
            .unwrap_err(),
        StatusCode::NOT_FOUND
    );
    assert!(!root.path().join("relay.seed").exists());
    assert_eq!(
        handle(&service, request(auth, prepare))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let key = relay::prepare(root.path())?;
    let bad = json!({"op":"activate","origin":"https://fixture.invalid","epoch":"a".repeat(32),"project":"fixture","key":key});
    assert_eq!(
        handle(&service, request(auth, bad)).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    assert!(!root.path().join("relay.json").exists());
    assert!(service.push.set(Arc::new(push)).is_ok());
    assert_eq!(
        handle(&service, request("Bearer wrong", registration()))
            .await
            .unwrap_err(),
        StatusCode::NOT_FOUND
    );
    for key in ["binding", "token", "secret", "project"] {
        let mut data = registration();
        data[key] = "bad".into();
        assert_eq!(
            handle(&service, request(auth, data))
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert!(fake.sent.lock().unwrap().is_empty());
    let response = handle(&service, request(auth, registration()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(fake.sent.lock().unwrap()[0]["validate_only"], true);
    let push = service.push.get().unwrap().clone();
    assert_eq!(
        push.registry.metadata()?.permissions().mode() & 0o777,
        0o600
    );
    let binding = "a".repeat(32);
    let mut replacement = registration();
    replacement["token"] = "other".repeat(6).into();
    fake.outcomes
        .lock()
        .unwrap()
        .push_back(Ok(Outcome::Unregistered));
    assert!(push.register(replacement).await.is_err());
    let saved = devices::destination(&push.registry, &binding, now())?.unwrap();
    assert_eq!(saved.token, registration()["token"]);
    assert!(devices::active(&push.registry, saved.registered + LEASE)?.is_empty());
    let mut migrated = registration();
    migrated["binding"] = "b".repeat(32).into();
    push.register(migrated).await?;
    assert!(devices::destination(&push.registry, &binding, now())?.is_none());
    push.register(json!({"binding":"b".repeat(32),"remove":true}))
        .await?;
    assert!(devices::active(&push.registry, now())?.is_empty());
    Ok(())
}

#[tokio::test]
async fn queued_completion_tracks_rotation_retries_and_restarts() -> Result<()> {
    let root = state()?;
    let db = database::initialize(root.path())?;
    let fake = Fake::default();
    let (push, mut watch) = Push::open(root.path(), "fixture".into(), fake.clone())?;
    push.register(registration()).await?;
    let t = now() + 1;
    db.execute_batch(
        "INSERT INTO agent_sessions(id,provider,agent_id,session,block,cwd,title)
         VALUES('task','codex','agent','s','b','/workspace/demo/','Private task')",
    )?;
    db.execute(
        "INSERT INTO push_previews VALUES('task',1,'**Prompt**','[Reply](url)',?)",
        [t],
    )?;
    db.execute(
        "INSERT INTO agent_activity VALUES('task','done',NULL,1,?)",
        [t],
    )?;
    let batch = watch.scan(t)?;
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].pair.1, "done-task-1");
    assert_eq!(
        batch[0].fields,
        json!({"title":"Codex finished · Private task","prompt":"Prompt","reply":"Reply","space":"demo"})
    );
    let mut replacement = registration();
    replacement["token"] = "other".repeat(6).into();
    push.register(replacement.clone()).await?;
    fake.outcomes
        .lock()
        .unwrap()
        .push_back(Err(anyhow::anyhow!("offline")));
    push.flush(&mut watch, batch).await;
    {
        let sent = fake.sent.lock().unwrap();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2]["message"]["token"], replacement["token"]);
        assert!(sent[2]["validate_only"].is_null());
        assert!(!sent[2].to_string().contains("Private task"));
    }
    assert!(watch.scan(t)?.is_empty());
    let retry = watch.scan(t + 10)?;
    assert_eq!(retry[0].attempt, 2);
    push.flush(&mut watch, retry).await;
    assert!(watch.scan(t + 30)?.is_empty());
    let (_, mut restarted) = Push::open(root.path(), "fixture".into(), fake.clone())?;
    assert!(restarted.scan(t + 30)?.is_empty());
    db.execute("UPDATE agent_activity SET revision=2", [])?;
    let batch = restarted.scan(t + 31)?;
    assert!(batch[0].fields["reply"].is_null());
    push.register(json!({"binding":"a".repeat(32),"remove":true}))
        .await?;
    push.flush(&mut restarted, batch).await;
    assert_eq!(fake.sent.lock().unwrap().len(), 4);
    Ok(())
}

#[tokio::test]
async fn grouped_questions_dismissals_waits_and_retirement() -> Result<()> {
    let root = state()?;
    let db = database::initialize(root.path())?;
    let fake = Fake::default();
    let (push, mut watch) = Push::open(root.path(), "fixture".into(), fake.clone())?;
    push.register(registration()).await?;
    let t = now() + 1;
    for (id, at) in [("one", t), ("two", t + 1)] {
        db.execute("INSERT INTO questions(id,session,block,event_key,body,created,kind) VALUES(?1,'s','b','reply:a:b:1:'||?1,'Private text',?2,'reply')",rusqlite::params![id,at])?;
        db.execute("INSERT INTO question_notices(question) VALUES(?)", [id])?;
    }
    let batch = watch.scan(t + 1)?;
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].pair.1, "one");
    assert_eq!(
        batch[0].fields,
        json!({"title":"2 questions from a Rex terminal"})
    );
    watch.retry(&batch[0].pair, t + 1);
    db.execute("UPDATE question_notices SET dismissed=?", [t + 2])?;
    assert!(watch.scan(t + 10)?.is_empty());
    db.execute("INSERT INTO wait_events(id,session,block,title,body,level,at) VALUES('wait','s','b','Time','private','info',?),('orphan','','','No','private','info',?)",[t,t])?;
    let batch = watch.scan(t + TTL)?;
    assert!(batch.is_empty());
    db.execute("INSERT INTO wait_events(id,session,block,title,body,level,at) VALUES('fresh','s','b','Time','private','info',?),('missing','','','No','private','info',?)",[t+TTL,t+TTL])?;
    let batch = watch.scan(t + TTL)?;
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].pair.1, "fresh");
    fake.outcomes
        .lock()
        .unwrap()
        .push_back(Ok(Outcome::Unregistered));
    push.flush(&mut watch, batch).await;
    assert!(devices::active(&push.registry, now())?.is_empty());
    Ok(())
}

#[tokio::test]
async fn load_disposable_service_account_without_sending() -> Result<()> {
    use aws_lc_rs::{
        encoding::{AsDer, Pkcs8V1Der},
        rsa::{KeyPair, KeySize},
    };
    let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der: Pkcs8V1Der<'_> = key.as_der().unwrap();
    let encoded = STANDARD.encode(der.as_ref());
    let lines = encoded
        .as_bytes()
        .chunks(64)
        .map(|s| std::str::from_utf8(s).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let file = tempfile::NamedTempFile::new()?;
    let mut config = json!({"type":"service_account","project_id":"demo-collie",
        "token_uri":"https://oauth2.googleapis.com/token","client_email":"fixture@example.invalid",
        "private_key":format!("-----BEGIN PRIVATE KEY-----\n{lines}\n-----END PRIVATE KEY-----\n")});
    std::fs::write(file.path(), serde_json::to_vec(&config)?)?;
    let (project, _) = fcm::Firebase::load(file.path())?;
    assert_eq!(project, "demo-collie");
    config["token_uri"] = "https://example.invalid/token".into();
    std::fs::write(file.path(), serde_json::to_vec(&config)?)?;
    assert!(fcm::Firebase::load(file.path()).is_err());
    Ok(())
}

#[tokio::test]
async fn relay_pins_private_sender_and_keeps_direct_registry_separate() -> Result<()> {
    let dir = state()?;
    let root = dir.path();
    database::initialize(root)?;
    let key = relay::prepare(root)?;
    assert_eq!(key, relay::prepare(root)?);
    let mut cfg = json!({"key":key,"epoch":"b".repeat(32),"origin":"https://relay.invalid","project":"fixture"});
    for bad in [
        "http://relay.invalid",
        "https://user@relay.invalid",
        "https://relay.invalid/path",
    ] {
        let mut attempt = cfg.clone();
        attempt["origin"] = bad.into();
        assert!(relay::Relay::candidate(root, &attempt).is_err());
    }
    let (_, pin) = relay::Relay::candidate(root, &cfg)?;
    relay::Relay::pin(root, pin.clone())?;
    relay::Relay::pin(root, pin)?;
    assert_eq!(relay::Relay::load(root)?.0, "fixture");
    cfg["origin"] = "https://other.invalid".into();
    assert!(relay::Relay::candidate(root, &cfg).is_err());
    let (push, _) = Push::open_mode(root, "fixture".into(), Fake::default(), Mode::Secondary)?;
    let mut reg = registration();
    reg["token"] = reg["binding"].clone();
    assert!(push.register(reg.clone()).await.is_err());
    reg["op"] = "activate".into();
    push.register(reg.clone()).await?;
    assert!(devices::destination(&push.registry, &"a".repeat(32), now())?.is_some());
    reg["remove"] = true.into();
    push.register(reg).await?;
    assert!(devices::active(&push.registry, now())?.is_empty());
    std::fs::set_permissions(
        root.join("relay.seed"),
        std::fs::Permissions::from_mode(0o644),
    )?;
    assert!(relay::prepare(root).is_err());
    Ok(())
}

#[test]
fn relay_retries_preserve_identity_without_exposing_task() {
    let first = relay::event("one", "done-private", 42, &json!("encrypted"));
    let retry = relay::event("one", "done-private", 43, &json!("different"));
    assert_eq!(first["id"], retry["id"]);
    assert_ne!(
        first["id"],
        relay::event("two", "done-private", 42, &Value::Null)["id"]
    );
    assert_eq!(first["expires"], 42 + TTL);
    assert!(!first.to_string().contains("private"));
}

#[tokio::test]
async fn health_alerts_only_reach_opted_in_devices() -> Result<()> {
    let root = state()?;
    database::initialize(root.path())?;
    let fake = Fake::default();
    let (push, mut watch) = Push::open(root.path(), "fixture".into(), fake.clone())?;
    for enabled in [false, true, false] {
        let mut body = registration();
        body["health"] = enabled.into();
        push.register(body).await?;
        let before = fake.sent.lock().unwrap().len();
        let at = now() + 1;
        push.health_events(&[collie_protocol::health::Kind::Disk], at);
        watch.health = std::mem::take(&mut *push.health.lock().unwrap());
        let batch = watch.scan(at)?;
        push.flush(&mut watch, batch).await;
        assert_eq!(
            fake.sent.lock().unwrap().len(),
            before + usize::from(enabled)
        );
        assert!(watch.scan(at + 1)?.is_empty());
        if enabled {
            use collie_protocol::health::Kind;
            watch.health.push((Kind::Disk, at + 2));
            assert_eq!(watch.scan(at + 2)?.len(), 1);
            watch.health.push((Kind::DiskRecovered, at + 3));
            assert!(watch.scan(at + 3)?.is_empty());
        }
    }
    Ok(())
}
