use std::{
    ffi::OsStr,
    io::{BufRead, BufReader},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use collie::{hq, protocol::Control};
use rune::{Tx, Waker};
use serde::Deserialize;

#[derive(Clone, Deserialize)]
pub struct Bundle {
    pub demo: bool,
    pub socket: Option<String>,
    hq: Option<Hq>,
    ssh: Option<Ssh>,
    #[serde(default, deserialize_with = "pinned_profile")]
    pub(crate) collie_ssh: Option<crate::servers::Config>,
    #[serde(skip)]
    resources: PathBuf,
}

fn pinned_profile<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<crate::servers::Config>, D::Error> {
    use serde::de::Error;
    let code = String::deserialize(input)?;
    public_profile(&code).map(Some).map_err(D::Error::custom)
}

fn public_profile(code: &str) -> Result<crate::servers::Config> {
    let config = crate::connection_ui::setup::parse(code)?;
    ensure!(config.hq_token.is_empty(), "Use a public Collie setup code without --include-hq");
    Ok(config)
}

// Rebuild the public setup code from an explicit allowlist. The packaging
// process must never embed input verbatim, including ignored JSON fields.
#[cfg(feature = "desktop")]
pub(crate) fn package_profile() -> Result<()> {
    use std::io::Read;
    let mut code = String::new();
    std::io::stdin().lock().take(4097).read_to_string(&mut code)?;
    let config = public_profile(&code)?;
    let public = serde_json::json!({
        "name": config.name, "host": config.host, "port": config.port.parse::<u16>()?,
        "user": config.user, "socket": config.socket, "fingerprint": config.fingerprint,
    });
    println!("collie-v1:{public}");
    Ok(())
}

#[derive(Clone, Deserialize)]
struct Hq {
    token: PathBuf,
    client: Option<PathBuf>,
    port: u16,
}

#[derive(Clone, Deserialize)]
struct Ssh {
    host: String,
    socket: String,
    config: Option<PathBuf>,
}

struct Forward {
    hq: Option<(String, PathBuf)>,
    exit: mpsc::Receiver<()>,
    // Closing this pipe ends the helper and cleans up its Rex session.
    _lifetime: ChildStdin,
}

const FIRST_RETRY: Duration = Duration::from_secs(1);

pub enum Update {
    Ready(Option<(String, PathBuf)>),
    Unavailable(String),
}

pub struct Tunnel {
    bundle: Bundle,
    pub wake: Waker,
    forward: Option<Forward>,
    starting: Option<mpsc::Receiver<Result<Forward>>>,
    retry_at: Instant,
    retry_delay: Duration,
    pub generation: u64,
    _private_socket: Option<tempfile::TempDir>,
}

impl Tunnel {
    pub fn new(mut bundle: Bundle, wake: Waker, use_bundle_hq: bool) -> Result<Option<Self>> {
        ensure!(bundle.collie_ssh.is_none(), "Pinned profiles require embedded SSH");
        if !use_bundle_hq {
            bundle.hq = None;
        }
        if bundle.hq.is_none() && bundle.ssh.is_none() {
            return Ok(None);
        }
        let private_socket = bundle.prepare_socket()?;
        Ok(Some(Self {
            bundle,
            wake,
            forward: None,
            starting: None,
            retry_at: Instant::now(),
            retry_delay: FIRST_RETRY,
            generation: 0,
            _private_socket: private_socket,
        }))
    }

    pub fn socket(&self) -> Option<&str> {
        self.bundle.socket.as_deref()
    }

    pub fn direct_ssh(&self) -> bool {
        self.bundle.ssh.is_some()
    }

    pub fn carries_hq(&self) -> bool {
        self.bundle.hq.is_some()
    }

    #[cfg(not(target_os = "android"))]
    pub fn hq_endpoint(&self) -> Option<(&str, &Path)> {
        let (origin, token) = self.forward.as_ref()?.hq.as_ref()?;
        Some((origin, token))
    }

    pub fn retry_now(&mut self) {
        self.retry_at = Instant::now();
        self.retry_delay = FIRST_RETRY;
    }

    pub fn failed(&mut self) {
        self.forward = None;
        self.retry_at = Instant::now() + self.retry_delay;
        self.retry_delay = (self.retry_delay * 2).min(Duration::from_secs(20));
    }

    pub fn poll(&mut self, rex_online: bool, tx: &mut Tx) -> Option<Update> {
        let mut update = None;
        if self
            .forward
            .as_ref()
            .is_some_and(|forward| forward.exit.try_recv().is_ok())
        {
            self.failed();
            update = Some(Update::Unavailable(if self.direct_ssh() {
                "The SSH connection was interrupted. Reconnecting…".into()
            } else {
                "The Collie Server connection was interrupted. Retrying…".into()
            }));
        }
        if let Some(start) = &self.starting {
            let result = match start.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("The host connection could not start.")))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                self.starting = None;
                update = Some(match result {
                    Ok(forward) => {
                        let ready = Update::Ready(forward.hq.clone());
                        self.forward = Some(forward);
                        self.generation = self.generation.wrapping_add(1);
                        ready
                    }
                    Err(error) => {
                        self.failed();
                        Update::Unavailable(error.to_string())
                    }
                });
            }
        }
        if (self.direct_ssh() || rex_online) && self.forward.is_none() && self.starting.is_none() {
            let now = Instant::now();
            if self.retry_at <= now {
                let (send, receive) = mpsc::sync_channel(1);
                let bundle = self.bundle.clone();
                let wake = self.wake.clone();
                std::thread::spawn(move || {
                    let on_exit = wake.clone();
                    let _ = send.send(bundle.connect(move || on_exit()));
                    wake();
                });
                self.starting = Some(receive);
            } else {
                tx.wake_after(self.retry_at.saturating_duration_since(now));
            }
        }
        update
    }
}

impl Bundle {
    pub fn hq_port(&self) -> Option<u16> {
        self.hq.as_ref().map(|hq| hq.port)
    }

    #[cfg(not(target_os = "android"))]
    pub fn additional(base: Option<&Self>, config: &crate::servers::Config) -> Result<Self> {
        Ok(Self {
            demo: false,
            socket: None,
            collie_ssh: None,
            ssh: Some(Ssh {
                host: config.openssh_alias().context("Expected an OpenSSH alias")?.into(),
                socket: config.socket.clone(),
                config: base.and_then(|b| b.ssh.as_ref()?.config.clone()),
            }),
            hq: config.hq_port.parse().ok().map(|port| Hq {
                token: PathBuf::from(&config.token_file),
                client: None,
                port,
            }),
            resources: base.map(|b| b.resources.clone())
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR"))),
        })
    }

    fn prepare_socket(&mut self) -> Result<Option<tempfile::TempDir>> {
        if self.ssh.is_none() {
            return Ok(None);
        }
        ensure!(
            self.socket.is_none(),
            "Choose one Rex transport in the Collie app settings."
        );
        let dir = tempfile::Builder::new()
            .prefix("collie-rx.")
            .tempdir_in("/tmp")
            .context("Cannot create a private Rex socket directory")?;
        self.socket = Some(
            dir.path()
                .join("rex.sock")
                .to_str()
                .context("Invalid Rex socket path")?
                .to_owned(),
        );
        Ok(Some(dir))
    }

    pub fn check_connection() -> Result<()> {
        let mut bundle = Self::discover()?
            .context("Run --check-connection with the executable inside a packaged Collie app.")?;
        ensure!(
            !bundle.demo,
            "This is a demo app. Package an app with a Rex connection to check it."
        );
        #[cfg(not(target_os = "android"))]
        if let Some(config) = &bundle.collie_ssh {
            return Self::check_pinned(config);
        }
        let private_socket = bundle.prepare_socket()?;
        let ssh = bundle.ssh.is_some();
        let mut forward = if ssh {
            Some(
                bundle
                    .connect(|| {})
                    .context("Could not open the SSH forward")?,
            )
        } else {
            None
        };
        let socket = bundle
            .socket
            .as_deref()
            .context("The Collie app has no Rex socket.")?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let control = runtime
            .block_on(Control::connect(socket))
            .context("Could not connect to Rex")?;
        println!(
            "Rex connected ({}, API {})",
            control.version, control.api_revision
        );
        if bundle.hq.is_none() {
            println!("Terminal only. Package with --hq-token to check HQ and tracked agents.");
        } else {
            if !ssh {
                forward = Some(
                    bundle
                        .connect(|| {})
                        .context("Could not open the Collie Server forward")?,
                );
            }
            let (origin, token) = forward
                .as_ref()
                .and_then(|forward| forward.hq.as_ref())
                .context("The Collie Server forward did not provide a connection")?;
            let attention =
                hq::check_attention(origin, token).context("Collie Server connection check failed")?;
            Self::print_attention(&attention);
        }
        drop(forward);
        drop(private_socket);
        Ok(())
    }

    fn print_attention(attention: &hq::Attention) {
        let live = attention
            .agents
            .iter()
            .filter(|agent| agent.archived_at.is_none() && !agent.background_viewer);
        let claude = live
            .clone()
            .filter(|agent| agent.provider == hq::Provider::Claude)
            .count();
        let codex = live
            .filter(|agent| agent.provider == hq::Provider::Codex)
            .count();
        println!("HQ connected. Tracked conversations: {claude} Claude, {codex} Codex.");
    }

    #[cfg(not(target_os = "android"))]
    fn check_pinned(config: &crate::servers::Config) -> Result<()> {
        let profile = config.ssh_profile()?;
        let identity = crate::servers::desktop::identity()?;
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        // Dropping a russh channel schedules its close on the active runtime.
        runtime.block_on(async {
            let endpoint = crate::ssh::connect(&profile, &identity).await?;
            let control = Control::connect_endpoint(&endpoint, crate::protocol::API_REVISION).await?;
            println!("Rex connected ({}, API {})", control.version, control.api_revision);
            Ok::<_, anyhow::Error>(())
        })?;
        if config.hq_port.is_empty() {
            println!("Terminal only. Use --hq-token to check Collie Server.");
        } else {
            let forward = crate::ssh::HqForward::start(profile, identity, config.hq_port.parse()?)?;
            let attention = hq::check_attention(&forward.origin, Path::new(&config.token_file))
                .context("Collie Server connection check failed")?;
            Self::print_attention(&attention);
        }
        Ok(())
    }

    pub(crate) fn ssh_config(&self) -> Option<PathBuf> {
        self.ssh.as_ref()?.config.clone()
    }

    pub fn ssh_destination(&self) -> Option<(&str, &str)> {
        self.ssh
            .as_ref()
            .map(|ssh| (ssh.host.as_str(), ssh.socket.as_str()))
    }

    #[cfg(feature = "desktop")]
    fn from_source(path: &OsStr) -> Result<Self> {
        use std::io::Read;
        let mut code = String::new();
        std::fs::File::open(path)
            .context("Cannot open Collie SSH setup file")?
            .take(4097)
            .read_to_string(&mut code)?;
        let hq = std::env::var_os("COLLIE_SOURCE_HQ_PORT")
            .map(|port| -> Result<Hq> {
                Ok(Hq {
                    client: None,
                    token: std::env::var_os("COLLIE_HQ_TOKEN_FILE")
                        .context("Missing Collie Server token file")?.into(),
                    port: port.to_str().context("Invalid Collie Server port")?.parse()?,
                })
            })
            .transpose()?;
        Self {
            demo: false,
            socket: None,
            ssh: None,
            collie_ssh: Some(public_profile(&code)?),
            hq,
            resources: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        }
        .validated()
    }

    pub fn discover() -> Result<Option<Self>> {
        let executable = std::env::current_exe()?;
        let Some(resources) = resources_for(&executable) else {
            #[cfg(feature = "desktop")]
            if let Some(path) = std::env::var_os("COLLIE_SOURCE_SSH") {
                return Self::from_source(&path).map(Some);
            }
            return Ok(None);
        };
        // Bundles packaged as Rune Rex name their settings rune-rex.json.
        let current = resources.join("collie.json");
        let settings = match std::fs::symlink_metadata(&current) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::read(resources.join("rune-rex.json"))
            }
            Err(e) => Err(e),
            Ok(_) => std::fs::read(current),
        }
        .context("Cannot open Collie app settings")?;
        let mut bundle: Self =
            serde_json::from_slice(&settings).context("Invalid Collie app settings")?;
        bundle.resources = resources;
        bundle.validated().map(Some)
    }

    fn validated(mut self) -> Result<Self> {
        let modes = [self.demo, self.socket.is_some(), self.ssh.is_some(), self.collie_ssh.is_some()];
        ensure!(
            modes.into_iter().filter(|selected| *selected).count() == 1,
            "Choose one connection in the Collie app settings"
        );
        if let Some(config) = &mut self.collie_ssh {
            if let Some(hq) = &self.hq {
                ensure!(hq.client.is_none(), "Collie SSH does not use a Rex CLI");
                config.hq_port = hq.port.to_string();
                config.token_file = hq.token.to_str().context("Invalid token path")?.into();
            }
            config.validate()?;
        }
        Ok(self)
    }

    fn connect(&self, wake: impl FnOnce() + Send + 'static) -> Result<Forward> {
        let socket = self
            .socket
            .as_ref()
            .context("The Collie app has no Rex socket.")?;
        let mut command = if let Some(ssh) = &self.ssh {
            let mut command = Command::new(self.resources.join("scripts/forward-ssh.sh"));
            command
                .env("COLLIE_SSH_HOST", &ssh.host)
                .env("COLLIE_SSH_SOCKET", &ssh.socket)
                .env_remove("COLLIE_SSH_CONFIG")
                .env_remove("COLLIE_LOCAL_HQ_PORT");
            if let Some(config) = &ssh.config {
                command.env("COLLIE_SSH_CONFIG", config);
            }
            if let Some(hq) = &self.hq {
                let port = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?
                    .local_addr()?
                    .port();
                command
                    .env("COLLIE_LOCAL_HQ_PORT", port.to_string())
                    .env("COLLIE_HQ_PORT", hq.port.to_string());
            }
            command
        } else {
            let hq = self
                .hq
                .as_ref()
                .context("The Collie app has no Collie Server configuration.")?;
            let client = hq
                .client
                .as_ref()
                .context("The Collie app has no Rex CLI path.")?;
            let mut command = Command::new(self.resources.join("scripts/run-with-rex.sh"));
            command
                .arg("--forward-only")
                .env("COLLIE_CLIENT", client)
                .env("COLLIE_HQ_TOKEN_FILE", &hq.token)
                .env("COLLIE_HQ_PORT", hq.port.to_string());
            command
        };
        let mut helper = command
            .env("COLLIE_SOCKET", socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Cannot start the host connection helper")?;
        let output = helper
            .stdout
            .take()
            .context("Missing host connection output")?;
        let lifetime = helper
            .stdin
            .take()
            .context("Missing host connection pipe")?;
        let (report, exit) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = helper.wait();
            let _ = report.send(());
            wake();
        });
        let mut origin = String::new();
        BufReader::new(output).read_line(&mut origin)?;
        let origin = origin.trim();
        if let Some(error) = origin.strip_prefix("error: ") {
            anyhow::bail!("{error}");
        }
        ensure!(
            !origin.is_empty(),
            if self.ssh.is_some() {
                "SSH forward unavailable."
            } else {
                "Rex cannot forward Collie Server. Connect to the host in Rex before opening Collie."
            }
        );
        Ok(Forward {
            hq: self
                .hq
                .as_ref()
                .map(|hq| (origin.to_owned(), hq.token.clone())),
            exit,
            _lifetime: lifetime,
        })
    }
}

fn resources_for(executable: &Path) -> Option<PathBuf> {
    let macos = executable.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension() == Some(OsStr::new("app")))
    .then(|| contents.join("Resources"))
}
