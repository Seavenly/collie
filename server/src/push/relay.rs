//! The phone carries a public sender key to the trusted home server.
//! Only home has the registrar seed. A secondary never receives that seed.
use super::{Outcome, Sender, TTL, commands, host};
use anyhow::{Context, Result, ensure};
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use axum::{body::Body, http::Request};
use base64::{Engine, engine::general_purpose::STANDARD};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    time::Duration,
};
use zeroize::Zeroizing;

pub struct Relay {
    origin: String,
    epoch: String,
    key: Ed25519KeyPair,
}

fn private(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    use std::os::unix::fs::PermissionsExt;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.permissions().mode() & 0o077 == 0 && meta.len() <= 8192,
        "Unsafe relay settings"
    );
    let mut bytes = Zeroizing::new(vec![]);
    file.take(8193).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn create(root: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    if let Err(e) = file.persist_noclobber(root.join(name)) {
        ensure!(
            e.error.kind() == std::io::ErrorKind::AlreadyExists,
            "Cannot save relay settings"
        );
    }
    Ok(())
}

fn key(seed: &[u8]) -> Result<Ed25519KeyPair> {
    Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| anyhow::anyhow!("Invalid signing key"))
}

pub fn prepare(root: &Path) -> Result<String> {
    Ok(STANDARD.encode(local_key(root, "relay.seed")?.public_key().as_ref()))
}

fn local_key(root: &Path, name: &str) -> Result<Ed25519KeyPair> {
    let path = root.join(name);
    if !path.try_exists()? {
        let mut bytes = Zeroizing::new([0u8; 32]);
        getrandom::fill(bytes.as_mut())?;
        create(root, name, bytes.as_ref())?;
    }
    key(&private(&path)?)
}

pub struct Home {
    registrar: Relay,
    public: String,
}

impl Home {
    pub fn connect(root: &Path, registrar: Relay) -> Result<(Self, Relay)> {
        let key = local_key(root, "home-relay.seed")?;
        let public = STANDARD.encode(key.public_key().as_ref());
        let sender = Relay {
            origin: registrar.origin.clone(),
            epoch: registrar.epoch.clone(),
            key,
        };
        Ok((Self { registrar, public }, sender))
    }

    pub async fn register(&self, device: &super::Device) -> Result<()> {
        self.registrar
            .enroll(
                &json!({"binding":device.binding,"key":self.public}),
                &device.token,
            )
            .await?;
        Ok(())
    }

    pub async fn remove(&self, binding: &str) -> Result<()> {
        self.registrar
            .enroll(&json!({"binding":binding,"remove":true}), "")
            .await?;
        Ok(())
    }
}

impl Relay {
    fn new(config: &Value, key: Ed25519KeyPair) -> Result<Self> {
        let origin = config["origin"].as_str().context("Missing origin")?;
        let url = url::Url::parse(origin)?;
        ensure!(
            url.scheme() == "https"
                && url.origin().ascii_serialization() == origin
                && url.domain().is_some(),
            "Invalid relay origin"
        );
        let epoch = config["epoch"]
            .as_str()
            .filter(|s| commands::valid(s))
            .context("Invalid epoch")?;
        Ok(Self {
            origin: origin.into(),
            epoch: epoch.into(),
            key,
        })
    }

    pub fn home() -> Result<Self> {
        let path = host::variable("COLLIE_PUSH_REGISTRAR").context("No registrar")?;
        let cfg: Value = serde_json::from_slice(&private(&path)?)?;
        let seed = Zeroizing::new(STANDARD.decode(cfg["seed"].as_str().context("Missing seed")?)?);
        Self::new(&cfg, key(&seed)?)
    }

    pub fn load(root: &Path) -> Result<(String, Self)> {
        let cfg: Value = serde_json::from_slice(&private(&root.join("relay.json"))?)?;
        let project = cfg["project"]
            .as_str()
            .context("Missing project")?
            .to_owned();
        Ok((
            project,
            Self::new(&cfg, key(&private(&root.join("relay.seed"))?)?)?,
        ))
    }

    pub fn candidate(root: &Path, data: &Value) -> Result<(Self, Value)> {
        let cfg = json!({"origin":data["origin"],"epoch":data["epoch"],"project":data["project"]});
        let sender = Self::new(&cfg, key(&private(&root.join("relay.seed"))?)?)?;
        ensure!(
            cfg["project"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 128)
                && data["key"] == STANDARD.encode(sender.key.public_key().as_ref()),
            "Invalid sender"
        );
        if root.join("relay.json").try_exists()? {
            ensure!(
                serde_json::from_slice::<Value>(&private(&root.join("relay.json"))?)? == cfg,
                "Relay changed"
            );
        }
        Ok((sender, cfg))
    }

    pub fn pin(root: &Path, cfg: Value) -> Result<()> {
        create(root, "relay.json", &serde_json::to_vec(&cfg)?)?;
        ensure!(
            serde_json::from_slice::<Value>(&private(&root.join("relay.json"))?)? == cfg,
            "Relay changed"
        );
        Ok(())
    }

    async fn post(&self, op: &str, body: Value) -> Result<u16> {
        let raw = serde_json::to_vec(&body)?;
        let domain = if op == "events" {
            "schott.push.v1"
        } else {
            "schott.push.enroll.v1"
        };
        let mut signed = format!("{domain}\n{}\n", self.epoch).into_bytes();
        signed.extend_from_slice(&raw);
        let request = Request::post(format!("{}/v1/{op}", self.origin))
            .header("Content-Type", "application/json")
            .header(
                "X-Push-Signature",
                STANDARD.encode(self.key.sign(&signed).as_ref()),
            )
            .body(Body::from(raw))?;
        Self::status(request).await
    }

    pub async fn check(&self) -> Result<()> {
        let request = Request::get(format!("{}/health", self.origin)).body(Body::empty())?;
        ensure!(Self::status(request).await? == 200, "Relay unreachable");
        Ok(())
    }

    async fn status(request: Request<Body>) -> Result<u16> {
        let connector = HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(rustls::crypto::aws_lc_rs::default_provider())?
            .https_only()
            .enable_http1()
            .build();
        let client = Client::builder(TokioExecutor::new()).build(connector);
        Ok(
            tokio::time::timeout(Duration::from_secs(8), client.request(request))
                .await??
                .status()
                .as_u16(),
        )
    }

    pub async fn enroll(&self, data: &Value, token: &str) -> Result<Value> {
        let binding = data["binding"]
            .as_str()
            .filter(|v| commands::valid(v))
            .context("Invalid binding")?;
        let revoke = data["remove"] == true;
        let issued = jiff::Timestamp::now().as_millisecond();
        let status=self.post("enroll",json!({"binding":binding,"key":data["key"],"token":token,"issued":issued,"revoke":revoke})).await?;
        ensure!(status == 204, "Enrollment refused");
        Ok(json!({"registered":true,"origin":self.origin,"epoch":self.epoch}))
    }
}

pub fn event(binding: &str, id: &str, at: i64, sealed: &Value) -> Value {
    let hash = Sha256::digest(format!("{binding}\n{id}"));
    let outer = format!("{hash:x}");
    json!({"binding":binding,"id":&outer[..32],"expires":at+TTL,"sealed":sealed})
}

#[async_trait::async_trait]
impl Sender for Relay {
    async fn send(&self, message: Value) -> Result<Outcome> {
        let status = self.post("events", message).await?;
        match status {
            202 | 409 => Ok(Outcome::Accepted),
            403 => Ok(Outcome::Unregistered),
            _ => anyhow::bail!("Relay unavailable"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database,
        push::{
            self, Mode, Push, devices, events,
            tests::{Fake, registration},
        },
    };

    #[tokio::test]
    async fn home_routes_existing_phone_without_exposing_token() -> Result<()> {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)?;
        let root = root.path();
        database::initialize(root)?;
        let registrar = || {
            Relay::new(
                &json!({"origin":"https://relay.invalid","epoch":"b".repeat(32)}),
                key(&[42; 32])?,
            )
        };
        let (home, sender) = Home::connect(root, registrar()?)?;
        assert_ne!(
            home.registrar.key.public_key().as_ref(),
            sender.key.public_key().as_ref()
        );
        assert_eq!(home.public, Home::connect(root, registrar()?)?.0.public);
        let (direct, _) = Push::open(root, "fixture".into(), Fake::default())?;
        direct.register(registration()).await?;
        let fake = Fake::default();
        let (push, mut watch) = Push::open_mode(
            root,
            "fixture".into(),
            fake.clone(),
            Mode::Home(Box::new(home)),
        )?;
        let binding = "a".repeat(32);
        let at = push::now();
        assert!(devices::destination(&push.registry, &binding, at)?.is_some());
        push.flush(
            &mut watch,
            vec![events::Delivery {
                pair: (binding.clone(), "c".repeat(32)),
                fields: json!({"title":"private title"}),
                at,
                attempt: 1,
            }],
        )
        .await;
        let sent = fake.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["binding"], binding);
        assert!(sent[0]["sealed"].is_string());
        assert!(!sent[0].to_string().contains("private title"));
        assert!(!sent[0].to_string().contains("first"));
        Ok(())
    }
}
