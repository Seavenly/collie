use std::{
    ffi::OsStr,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use collie::{server_api, protocol::Control};
use rune::{Tx, Waker};
use serde::Deserialize;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub demo: bool,
    pub socket: Option<String>,
    #[serde(rename = "hq")]
    server_api: Option<ServerEndpoint>,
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
    ensure!(config.server_token.is_empty(), "Use a public Collie setup code without --include-server");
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
struct ServerEndpoint {
    token: PathBuf,
    client: Option<PathBuf>,
    port: u16,
}

struct Forward {
    server_api: (String, PathBuf),
    exit: mpsc::Receiver<()>,
    // Closing this pipe ends the helper and cleans up its Rex session.
    // A direct connection has no helper and keeps the exit channel open instead.
    lifetime: Result<ChildStdin, mpsc::SyncSender<()>>,
}

const FIRST_RETRY: Duration = Duration::from_secs(1);

pub enum Update {
    Ready((String, PathBuf)),
    Unavailable(String),
}

pub struct RexForward {
    bundle: Bundle,
    pub wake: Waker,
    forward: Option<Forward>,
    starting: Option<mpsc::Receiver<Result<Forward>>>,
    retry_at: Instant,
    retry_delay: Duration,
    pub generation: u64,
}

impl RexForward {
    pub fn new(bundle: Bundle, wake: Waker) -> Option<Self> {
        // Only local Rex bundles use the CLI to forward Collie Server.
        bundle.socket.as_ref()?;
        bundle.server_api.as_ref()?;
        Some(Self {
            bundle,
            wake,
            forward: None,
            starting: None,
            retry_at: Instant::now(),
            retry_delay: FIRST_RETRY,
            generation: 0,
        })
    }

    #[cfg(not(target_os = "android"))]
    pub fn server_endpoint(&self) -> Option<(&str, &Path)> {
        let (origin, token) = &self.forward.as_ref()?.server_api;
        Some((origin, token))
    }

    /// Whether Collie Server is reached on this machine without a Rex forward.
    pub fn is_direct(&self) -> bool {
        self.forward
            .as_ref()
            .is_some_and(|forward| forward.lifetime.is_err())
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
            update = Some(Update::Unavailable(
                "The Collie Server connection was interrupted. Retrying…".into(),
            ));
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
                        let ready = Update::Ready(forward.server_api.clone());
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
        if rex_online && self.forward.is_none() && self.starting.is_none() {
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
    pub fn server_port(&self) -> Option<u16> {
        self.server_api.as_ref().map(|server_api| server_api.port)
    }

    pub fn check_connection() -> Result<()> {
        let bundle = Self::discover()?
            .context("Run --check-connection with the executable inside a packaged Collie app.")?;
        ensure!(
            !bundle.demo,
            "This is a demo app. Package an app with a Rex connection to check it."
        );
        #[cfg(not(target_os = "android"))]
        if let Some(config) = &bundle.collie_ssh {
            return Self::check_pinned(config);
        }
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
        if bundle.server_api.is_none() {
            println!("Terminal only. Package with --server-token to check Collie Server and tracked agents.");
        } else {
            let forward = bundle.connect(|| {})
                .context("Could not open the Collie Server forward")?;
            let (origin, token) = &forward.server_api;
            let attention =
                server_api::check_attention(origin, token).context("Collie Server connection check failed")?;
            println!(
                "Collie Server reached {}.",
                if forward.lifetime.is_err() { "directly on this machine" } else { "through a Rex forward" }
            );
            Self::print_attention(&attention);
        }
        Ok(())
    }

    fn print_attention(attention: &server_api::Attention) {
        let live = attention
            .agents
            .iter()
            .filter(|agent| agent.archived_at.is_none() && !agent.background_viewer);
        let claude = live
            .clone()
            .filter(|agent| agent.provider == server_api::Provider::Claude)
            .count();
        let codex = live
            .filter(|agent| agent.provider == server_api::Provider::Codex)
            .count();
        println!("Collie Server connected. Tracked conversations: {claude} Claude, {codex} Codex.");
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
        if config.server_port.is_empty() {
            println!("Terminal only. Use --server-token to check Collie Server.");
        } else {
            let forward = crate::ssh::ServerForward::start(profile, identity, config.server_port.parse()?)?;
            let attention = server_api::check_attention(&forward.origin, Path::new(&config.token_file))
                .context("Collie Server connection check failed")?;
            Self::print_attention(&attention);
        }
        Ok(())
    }

    #[cfg(feature = "desktop")]
    fn from_source(path: &OsStr) -> Result<Self> {
        use std::io::Read;
        let mut code = String::new();
        std::fs::File::open(path)
            .context("Cannot open Collie SSH setup file")?
            .take(4097)
            .read_to_string(&mut code)?;
        let server_api = std::env::var_os("COLLIE_SOURCE_SERVER_PORT")
            .map(|port| -> Result<ServerEndpoint> {
                Ok(ServerEndpoint {
                    client: None,
                    token: std::env::var_os("COLLIE_SERVER_TOKEN_FILE")
                        .context("Missing Collie Server token file")?.into(),
                    port: port.to_str().context("Invalid Collie Server port")?.parse()?,
                })
            })
            .transpose()?;
        Self {
            demo: false,
            socket: None,
            collie_ssh: Some(public_profile(&code)?),
            server_api,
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
        let modes = [self.demo, self.socket.is_some(), self.collie_ssh.is_some()];
        ensure!(
            modes.into_iter().filter(|selected| *selected).count() == 1,
            "Choose one connection in the Collie app settings"
        );
        if let Some(config) = &mut self.collie_ssh {
            if let Some(server_api) = &self.server_api {
                ensure!(server_api.client.is_none(), "Collie SSH does not use a Rex CLI");
                config.server_port = server_api.port.to_string();
                config.token_file = server_api.token.to_str().context("Invalid token path")?.into();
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
        let server_api = self
            .server_api
            .as_ref()
            .context("The Collie app has no Collie Server configuration.")?;
        let client = server_api
            .client
            .as_ref()
            .context("The Collie app has no Rex CLI path.")?;
        // Collie Server listens on the Rex host's loopback. When that host is
        // this machine, connect to it directly: a Rex forward would need a
        // session of its own to hold it. Older Rex servers keep the forward.
        if same_machine(socket) {
            let (keep, exit) = mpsc::sync_channel(1);
            return Ok(Forward {
                server_api: (format!("http://127.0.0.1:{}", server_api.port), server_api.token.clone()),
                exit,
                lifetime: Err(keep),
            });
        }
        let mut command = Command::new(self.resources.join("scripts/run-with-rex.sh"));
        command
            .arg("--forward-only")
            .env("COLLIE_CLIENT", client)
            .env("COLLIE_SERVER_TOKEN_FILE", &server_api.token)
            .env("COLLIE_SERVER_PORT", server_api.port.to_string());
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
            "Rex cannot forward Collie Server. Connect to the host in Rex before opening Collie."
        );
        Ok(Forward {
            server_api: (origin.to_owned(), server_api.token.clone()),
            exit,
            lifetime: Ok(lifetime),
        })
    }
}

/// Whether the Rex server behind this socket runs on this machine. Rex reports
/// the peer process it read from the Unix socket, which for a socket forwarded
/// from another host is that host's relay. Rex also keeps its host ID beside
/// its own socket, which a forwarded socket elsewhere does not have.
fn same_machine(socket: &str) -> bool {
    let Some(local) = Path::new(socket)
        .parent()
        .and_then(|dir| std::fs::read_to_string(dir.join("host-id")).ok())
    else {
        return false;
    };
    let replies = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()
        .and_then(|runtime| {
            runtime
                .block_on(async {
                    let mut control = Control::connect(socket).await?;
                    let whoami = control.call("server.whoami", serde_json::json!({})).await?;
                    let status = control.call("server.status", serde_json::json!({})).await?;
                    anyhow::Ok((whoami, status))
                })
                .ok()
        });
    replies.is_some_and(|(whoami, status)| {
        is_this_machine(&whoami, &status, std::process::id(), local.trim())
    })
}

fn is_this_machine(
    whoami: &serde_json::Value,
    status: &serde_json::Value,
    pid: u32,
    host_id: &str,
) -> bool {
    let peer = &whoami["principal"];
    peer["kind"] == "peer"
        && peer["transport"] == "unix"
        && peer["pid"].as_u64() == Some(pid.into())
        && !host_id.is_empty()
        && status["host_id"].as_str() == Some(host_id)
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

#[cfg(test)]
mod tests {
    use super::is_this_machine;
    use serde_json::json;

    #[test]
    fn only_this_process_on_this_host_is_the_same_machine() {
        let me = json!({"principal":{"kind":"peer","transport":"unix","uid":502,"pid":42}});
        let status = json!({"host_id":"host-a","pid":7});
        assert!(is_this_machine(&me, &status, 42, "host-a"));
        // A socket forwarded from another host reports that host's relay and ID.
        assert!(!is_this_machine(&me, &status, 43, "host-a"));
        assert!(!is_this_machine(&me, &status, 42, "host-b"));
        assert!(!is_this_machine(&me, &status, 42, ""));
        let tcp = json!({"principal":{"kind":"peer","transport":"tcp","pid":42}});
        assert!(!is_this_machine(&tcp, &status, 42, "host-a"));
        let paired = json!({"principal":{"kind":"device","transport":"unix","pid":42}});
        assert!(!is_this_machine(&paired, &status, 42, "host-a"));
        // Older Rex servers without these methods keep the forward.
        assert!(!is_this_machine(&json!({}), &json!({}), 42, "host-a"));
    }
}
