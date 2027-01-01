//! Embedded SSH channels shared by desktop and mobile.
#[cfg(target_os = "android")]
#[allow(unsafe_code)]
mod android;
#[cfg(target_os = "android")]
pub(crate) use android::private_directory;
pub(crate) mod traffic;
pub(crate) mod handoff;
#[cfg(all(feature = "client", not(target_os = "android")))]
mod desktop;
#[cfg(all(test, not(target_os = "android")))]
pub(crate) mod benchmark;
#[cfg(all(test, feature = "client", not(target_os = "android")))]
mod recovery;
use crate::protocol::Endpoint;
use anyhow::{Context, Result, bail, ensure};
use russh::{
    Preferred, client,
    keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
};
use std::sync::LazyLock;
use tokio::sync::watch;
use std::{borrow::Cow, sync::Arc, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite};
use traffic::Counter;

#[derive(Clone, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
pub(crate) struct SshProfile {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub socket: String,
    pub fingerprint: String,
}

#[derive(Clone)]
pub(crate) struct Identity(Arc<PrivateKey>);

impl Identity {
    #[cfg(any(test, target_os = "android"))]
    pub fn generate() -> Result<Self> {
        #[cfg(target_os = "android")]
        let key = android::load_android_key()?;
        #[cfg(not(target_os = "android"))]
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
        Ok(Self(Arc::new(key)))
    }

    pub fn public_key(&self) -> Result<String> {
        Ok(format!(
            "{} collie-{}",
            self.0.public_key().to_openssh()?, std::env::consts::OS
        ))
    }
}

struct HostKey(String);

impl client::Handler for HostKey {
    type Error = anyhow::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
        ensure!(
            key.certificate().is_none()
                && key.public_key().fingerprint(HashAlg::Sha256).to_string() == self.0,
            "SSH server fingerprint differs from the configured fingerprint"
        );
        Ok(true)
    }
}

#[derive(Clone)]
pub(crate) struct SshConnection {
    handle: Arc<client::Handle<HostKey>>,
    peer: Option<std::net::SocketAddr>,
    socket: String,
}

impl SshConnection {
    pub(crate) async fn preview(
        &self,
        port: u16,
        peer: std::net::SocketAddr,
    ) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
        let channel = tokio::time::timeout(
            Duration::from_secs(6),
            self.handle.channel_open_direct_tcpip(
                "127.0.0.1",
                u32::from(port),
                peer.ip().to_string(),
                u32::from(peer.port()),
            ),
        )
        .await??;
        Ok(channel.into_stream())
    }

    pub async fn open(&self) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
        let channel = self
            .handle
            .channel_open_direct_streamlocal(self.socket.clone())
            .await
            .context("Open Rex Unix socket through SSH")?;
        Ok(channel.into_stream())
    }
}

pub(crate) async fn connect(profile: &SshProfile, identity: &Identity) -> Result<Endpoint> {
    authenticated(profile, identity, &traffic::REX)
        .await
        .map(Endpoint::Ssh)
}

async fn authenticated(
    profile: &SshProfile,
    identity: &Identity,
    bytes: &'static Counter,
) -> Result<SshConnection> {
    let host = profile.host.trim();
    let user = profile.user.trim();
    let socket = profile.socket.trim();
    let fingerprint = profile.fingerprint.trim();
    ensure!(
        !host.is_empty() && profile.port != 0,
        "Enter the NetBird address and SSH port"
    );
    ensure!(!user.is_empty(), "Enter the SSH user");
    ensure!(
        socket.starts_with('/'),
        "Enter the absolute Rex Unix socket path"
    );
    let sha256 = fingerprint
        .parse::<russh::keys::ssh_key::Fingerprint>()
        .context("Enter the server's Ed25519 SHA256 fingerprint")?;
    ensure!(
        sha256.algorithm() == HashAlg::Sha256,
        "Use a SHA256 host fingerprint"
    );

    let config = Arc::new(client::Config {
        preferred: Preferred {
            key: Cow::Borrowed(&[Algorithm::Ed25519]),
            // russh calls delayed zlib@openssh.com ZLIB_LEGACY. Do not
            // negotiate classic zlib, which starts before authentication.
            compression: Cow::Borrowed(&[
                russh::compression::ZLIB_LEGACY,
                russh::compression::NONE,
            ]),
            ..Preferred::default()
        },
        keepalive_interval: Some(Duration::from_secs(10)),
        keepalive_max: 2,
        nodelay: true,
        ..client::Config::default()
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        let socket_stream = tokio::net::TcpStream::connect((host, profile.port))
            .await
            .context("Connect to the SSH server over NetBird")?;
        // Match russh's TCP setup before handing it the measured stream.
        let _ = socket_stream.set_nodelay(config.nodelay);
        let peer = socket_stream.peer_addr().ok().filter(|_| std::ptr::eq(bytes, &traffic::REX));
        let (stream, probe) = traffic::Measured::new(socket_stream, bytes);
        let mut handle = client::connect_stream(
            config,
            stream,
            HostKey(sha256.to_string()),
        )
        .await
        .context("Connect to the SSH server over NetBird")?;
        let reply = handle
            .authenticate_publickey(user, PrivateKeyWithHashAlg::new(identity.0.clone(), None))
            .await
            .context("Authenticate to the SSH server")?;
        if !reply.success() {
            bail!("SSH rejected the Collie key. Add the public key shown in Collie to this SSH account.");
        }
        let handle = Arc::new(handle);
        probe.monitor(
            Arc::downgrade(&handle),
            RESUME_GENERATION.subscribe(),
            peer.map(|addr| handoff::Target::connected(profile, addr)),
        );
        Ok(SshConnection {
            handle,
            peer,
            socket: socket.to_owned(),
        })
    })
    .await
    .context("SSH timed out. Check NetBird and the server address.")?
}

// Only an explicit connection check may request the current SSH user's Collie Server token.
// Neither the command nor its path can be supplied by a setup code.
async fn read_server_token(ssh: &SshConnection) -> Result<String> {
    use russh::ChannelMsg;
    let mut channel = ssh.handle.channel_open_session().await?;
    channel
        .exec(true, r#"cat "$HOME/.local/state/collie/server/token""#)
        .await?;
    channel.eof().await?;
    let mut output = Vec::new();
    let mut success = false;
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { data } => {
                ensure!(
                    output.len() + data.len() <= 66,
                    "Unexpected Collie Server credential response"
                );
                output.extend_from_slice(&data);
            }
            ChannelMsg::ExitStatus { exit_status } => success = exit_status == 0,
            ChannelMsg::Failure | ChannelMsg::ExitSignal { .. } => {
                bail!("SSH refused the Collie Server credential check")
            }
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    let token = std::str::from_utf8(&output).unwrap_or("").trim_end();
    ensure!(
        success && token.len() == 64 && token.bytes().all(|c| c.is_ascii_hexdigit()),
        "Missing or invalid Collie Server credential"
    );
    Ok(token.to_owned())
}

pub(crate) type CheckReply = std::sync::mpsc::Receiver<Result<Option<(ServerForward, String)>>>;

pub(crate) fn check_async(
    profile: SshProfile,
    identity: Identity,
    server_api: Option<(u16, String)>,
    wake: impl FnOnce() + Send + 'static,
) -> Result<CheckReply> {
    let (send, reply) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("collie-connection-check".into())
        .spawn(move || {
            let server_api = server_api.as_ref().map(|(port, token)| (*port, token.as_str()));
            let result = verify_connection(&profile, &identity, server_api);
            if send.send(result).is_ok() {
                wake();
            }
        })?;
    Ok(reply)
}

pub(crate) fn verify_connection(
    profile: &SshProfile,
    identity: &Identity,
    server_api: Option<(u16, &str)>,
) -> Result<Option<(ServerForward, String)>> {
    let credentials = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let ssh = authenticated(profile, identity, &traffic::REX)
                .await
                .context("Check the SSH connection")?;
            crate::backend::Backend::connect_endpoint(&Endpoint::Ssh(ssh.clone()))
                .await
                .context("Check the Rex socket")?;
            let Some((port, token)) = server_api else {
                return Ok::<_, anyhow::Error>(None)
            };
            let token = if token.is_empty() {
                tokio::time::timeout(Duration::from_secs(6), read_server_token(&ssh))
                    .await
                    .context("Collie Server credential check timed out")?
                    .context("Couldn’t read the Collie Server token over SSH. Run collie-setup.py on the host or enter the token manually.")?
            } else {
                token.to_owned()
            };
            Ok(Some((port, token)))
        })?;
    let Some((port, token)) = credentials else {
        return Ok(None);
    };
    let forward = ServerForward::start(profile.clone(), identity.clone(), port)
        .context("Open the Collie Server forward")?;
    crate::server_api::check_forwarded_attention(&forward.origin, &token).context(
        "Collie Server did not respond with valid credentials. Check the service and port on this server.",
    )?;
    Ok(Some((forward, token)))
}

pub(crate) struct ServerForward {
    pub origin: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl ServerForward {
    pub fn start(profile: SshProfile, identity: Identity, port: u16) -> Result<Self> {
        Self::start_with_idle(
            profile,
            identity,
            port,
            Duration::from_secs(45),
            &traffic::SERVER,
        )
    }

    fn start_with_idle(
        profile: SshProfile,
        identity: Identity,
        port: u16,
        idle: Duration,
        bytes: &'static Counter,
    ) -> Result<Self> {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let origin = format!("http://{}", listener.local_addr()?);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (stop, stopped) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("collie-ssh".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                        return;
                    };
                    tokio::select! {
                        _ = stopped => {}
                        _ = forward_server(listener, profile, identity, port, idle, bytes) => {}
                    }
                });
            })?;
        Ok(Self {
            origin,
            stop: Some(stop),
        })
    }
}

impl Drop for ServerForward {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

async fn forward_server(
    listener: tokio::net::TcpListener,
    profile: SshProfile,
    identity: Identity,
    port: u16,
    idle: Duration,
    bytes: &'static Counter,
) {
    let mut channels = tokio::task::JoinSet::new();
    let tunnel = Arc::new(ServerTunnel {
        profile,
        identity,
        port,
        bytes,
        connection: Default::default(),
    });
    // The listener must survive to keep the same local URL. Release only
    // the SSH transport once all forwarding tasks (including downloads)
    // have finished. A completely unused listener has no periodic timer.
    let mut armed = false;
    let diagnostic = async {
        if std::ptr::eq(bytes, &traffic::SERVER) && let Ok(local) = listener.local_addr() {
            handoff::observe_server(&tunnel.profile, local).await;
        }
        std::future::pending::<()>().await;
    };
    tokio::pin!(diagnostic);
    loop {
        tokio::select! {
            _ = &mut diagnostic => unreachable!(),
            _ = channels.join_next(), if !channels.is_empty() => {
                armed = channels.is_empty();
            }
            _ = tokio::time::sleep(idle), if armed && channels.is_empty() => {
                tunnel.connection.lock().await.ssh = None;
                armed = false;
            }
            next = listener.accept(), if channels.len() < 16 => {
                let Ok((mut local, peer)) = next else {
                    break;
                };
                let tunnel = Arc::clone(&tunnel);
                channels.spawn(async move {
                    if let Some(channel) = tunnel.open(peer).await {
                        let _ = tokio::io::copy_bidirectional(&mut local, &mut channel.into_stream()).await;
                    }
                });
            }
        }
    }
}

struct ServerTunnel {
    profile: SshProfile,
    identity: Identity,
    port: u16,
    bytes: &'static Counter,
    connection: tokio::sync::Mutex<ServerConnection>,
}

// Probe authenticated transports on resume and invalidate failed
// handshakes. An idle listener never opens an SSH connection for a probe.
static RESUME_GENERATION: LazyLock<watch::Sender<u64>> =
    LazyLock::new(|| watch::Sender::new(0));

#[cfg(any(feature = "client", test))]
pub(crate) fn resume_transports() {
    RESUME_GENERATION.send_modify(|generation| *generation = generation.wrapping_add(1));
}

#[derive(Default)]
struct ServerConnection {
    ssh: Option<SshConnection>,
    retry_after: Option<(u64, tokio::time::Instant)>,
}

impl ServerTunnel {
    async fn connection(&self) -> Option<SshConnection> {
        let mut connection = self.connection.lock().await;
        if let Some(ssh) = &connection.ssh
            && !ssh.handle.is_closed()
        {
            return Some(ssh.clone());
        }
        // Snapshot before connecting so a failure from the previous network
        // cannot suppress a queued request from the new one.
        let generation = *RESUME_GENERATION.borrow();
        if let Some((failed, deadline)) = connection.retry_after
            && failed == generation
            && tokio::time::Instant::now() < deadline
        {
            return None;
        }
        connection.ssh = authenticated(&self.profile, &self.identity, self.bytes)
            .await
            .ok();
        connection.retry_after = connection.ssh.is_none().then(|| {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            (generation, deadline)
        });
        connection.ssh.clone()
    }

    async fn open(&self, peer: std::net::SocketAddr) -> Option<russh::Channel<client::Msg>> {
        // Only retry establishing the channel, before any request bytes are forwarded.
        for _ in 0..2 {
            let ssh = self.connection().await?;
            let open = ssh.handle.channel_open_direct_tcpip(
                "127.0.0.1",
                u32::from(self.port),
                peer.ip().to_string(),
                u32::from(peer.port()),
            );
            match tokio::time::timeout(Duration::from_secs(5), open).await {
                Ok(Ok(channel)) => return Some(channel),
                Ok(Err(russh::Error::ChannelOpenFailure(_))) => return None,
                _ => {
                    let mut connection = self.connection.lock().await;
                    if connection
                        .ssh
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(&current.handle, &ssh.handle))
                    {
                        connection.ssh = None;
                    }
                }
            }
        }
        None
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use russh::server::{self, Server as _};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct TestSshServer {
        authenticated: Arc<AtomicUsize>,
        first: bool,
        forwarded: usize,
    }

    impl server::Server for TestSshServer {
        type Handler = Self;

        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
            Self {
                authenticated: Arc::clone(&self.authenticated),
                first: false,
                forwarded: 0,
            }
        }
    }

    impl server::Handler for TestSshServer {
        type Error = russh::Error;

        async fn auth_publickey(
            &mut self,
            _: &str,
            _: server::VerifiedPublicKey<'_>,
        ) -> Result<server::Auth, Self::Error> {
            Ok(server::Auth::Accept)
        }

        async fn auth_succeeded(&mut self, _: &mut server::Session) -> Result<(), Self::Error> {
            self.first = self.authenticated.fetch_add(1, Ordering::Relaxed) == 0;
            Ok(())
        }

        async fn channel_open_direct_tcpip(
            &mut self,
            channel: russh::Channel<server::Msg>,
            _: &str,
            _: u32,
            _: &str,
            _: u32,
            reply: server::ChannelOpenHandle,
            _: &mut server::Session,
        ) -> Result<(), Self::Error> {
            self.forwarded += 1;
            if self.first && self.forwarded > 1 {
                // Leave the connection open but stop answering after its first channel.
                std::future::pending::<()>().await;
            }
            reply.accept().await;
            tokio::spawn(async move {
                let (mut reader, mut writer) = tokio::io::split(channel.into_stream());
                let _ = tokio::io::copy(&mut reader, &mut writer).await;
            });
            Ok(())
        }
    }

    #[test]
    fn shutting_down_a_worker_drops_live_ssh_channels_inside_tokio() -> Result<()> {
        use std::{cell::Cell, rc::Rc};

        // A task panic can be swallowed on cancellation. Record the actual
        // context available to russh's channel close even if that happens.
        struct CheckClose(Rc<Cell<Option<bool>>>);
        impl Drop for CheckClose {
            fn drop(&mut self) {
                self.0
                    .set(Some(tokio::runtime::Handle::try_current().is_ok()));
            }
        }

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let closed = Rc::new(Cell::new(None));
        crate::worker::run_local(&runtime, async {
            let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let profile = SshProfile {
                host: "127.0.0.1".into(),
                port: listener.local_addr()?.port(),
                user: "fixture".into(),
                socket: "/unused.sock".into(),
                fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
            };
            let config = Arc::new(server::Config {
                keys: vec![key],
                ..Default::default()
            });
            let mut server = TestSshServer {
                authenticated: Arc::new(AtomicUsize::new(1)),
                first: false,
                forwarded: 0,
            };
            tokio::spawn(async move { server.run_on_socket(config, &listener).await });
            let ssh = authenticated(&profile, &Identity::generate()?, &traffic::REX).await?;
            let channel = ssh
                .handle
                .channel_open_direct_tcpip("127.0.0.1", 8765, "127.0.0.1", 1234)
                .await?;
            let stream = channel.into_stream();
            let probe = CheckClose(closed.clone());
            let (started, ready) = tokio::sync::oneshot::channel();
            let reader = tokio::task::spawn_local(async move {
                let _stream = stream;
                let _probe = probe;
                let _ = started.send(());
                std::future::pending::<()>().await;
            });
            ready.await?;
            // PreviewReader::drop aborts its task on Activity teardown. No
            // extra poll is guaranteed between this call and worker exit.
            reader.abort();
            Ok::<_, anyhow::Error>(())
        })?;
        assert_eq!(closed.get(), Some(true));
        Ok(())
    }

    // Count encrypted bytes on a real socket, not the length of pre-SSH JSON.
    // The same message is also echoed with a peer that only supports "none".
    async fn traffic(compression: russh::compression::Name) -> Result<(usize, u64)> {
        use tokio::net::{TcpListener, TcpStream};
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream = listener.local_addr()?;
        let relay = TcpListener::bind("127.0.0.1:0").await?;
        let profile = SshProfile {
            host: "127.0.0.1".into(),
            port: relay.local_addr()?.port(),
            user: "fixture".into(),
            socket: "/unused.sock".into(),
            fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
        };
        let config = Arc::new(server::Config {
            keys: vec![key],
            preferred: Preferred {
                compression: Cow::Owned(vec![compression, russh::compression::NONE]),
                ..Preferred::default()
            },
            ..server::Config::default()
        });
        let mut server = TestSshServer {
            authenticated: Arc::new(AtomicUsize::new(1)),
            first: false,
            forwarded: 0,
        };
        let service = tokio::spawn(async move { server.run_on_socket(config, &listener).await });
        let bytes = Arc::new(AtomicUsize::new(0));
        let counter = bytes.clone();
        let proxy = tokio::spawn(async move {
            let (mut peer, _) = relay.accept().await?;
            let mut remote = TcpStream::connect(upstream).await?;
            let (mut phone_rx, mut phone_tx) = peer.split();
            let (mut host_rx, mut host_tx) = remote.split();
            tokio::select! {
                result = tokio::io::copy(&mut phone_rx, &mut host_tx) => result.map(|_| ()),
                result = async {
                    let mut buf = [0; 16384];
                    loop {
                        let n = host_rx.read(&mut buf).await?;
                        if n == 0 { return Ok(()); }
                        counter.fetch_add(n, Ordering::Relaxed);
                        phone_tx.write_all(&buf[..n]).await?;
                    }
                } => result,
            }
        });
        // A private meter keeps concurrent integration tests out of the sample.
        static METER: Counter = Counter::new();
        let forward = ServerForward::start_with_idle(
            profile,
            Identity::generate()?,
            8765,
            Duration::from_secs(45),
            &METER,
        )?;
        let mut stream = TcpStream::connect(forward.origin.trim_start_matches("http://")).await?;
        let records = (0..100)
            .map(|n| format!(r#"{{"id":{n},"state":"running","name":"Terminal {n}","status":"waiting for input"}}"#))
            .collect::<Vec<_>>().join(",");
        let mut echo = vec![0; records.len() + 4];
        let mut start = 0;
        for i in 0..=10 {
            let message = format!("[{},{}]", i % 2, records);
            stream.write_all(message.as_bytes()).await?;
            stream.read_exact(&mut echo).await?;
            assert_eq!(echo, message.as_bytes());
            if i == 0 {
                bytes.store(0, Ordering::Relaxed);
                start = METER.total();
            }
        }
        let received = bytes.load(Ordering::Relaxed);
        let measured = METER.total() - start;
        proxy.abort();
        service.abort();
        Ok((received, measured))
    }

    #[tokio::test]
    async fn repeated_feed_uses_less_mobile_data_and_round_trips() -> Result<()> {
        let ((plain, sent_received), (compressed, saved)) =
            tokio::time::timeout(Duration::from_secs(10), async {
                let plain = traffic(russh::compression::NONE).await?;
                let compressed = traffic(russh::compression::ZLIB_LEGACY).await?;
                Ok::<_, anyhow::Error>((plain, compressed))
            })
            .await??;
        println!(
            "Encrypted downstream bytes, 10 synthetic snapshots: {plain} plain, {compressed} delayed zlib"
        );
        assert!(compressed < plain / 2);
        assert!(sent_received > plain as u64 && saved > compressed as u64);
        assert!(saved < sent_received / 2);
        println!("Measured SSH bytes both directions: {sent_received} plain, {saved} delayed zlib");
        Ok(())
    }

    #[tokio::test]
    async fn idle_forward_releases_ssh_and_preserves_open_downloads() -> Result<()> {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let profile = SshProfile {
            host: "127.0.0.1".into(),
            port: listener.local_addr()?.port(),
            user: "fixture".into(),
            socket: "/unused.sock".into(),
            fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
        };
        // Skip the fixture's deliberately stalled first connection.
        let authenticated = Arc::new(AtomicUsize::new(1));
        let mut server = TestSshServer {
            authenticated: authenticated.clone(),
            first: false,
            forwarded: 0,
        };
        let config = Arc::new(server::Config {
            keys: vec![key],
            ..Default::default()
        });
        let task = tokio::spawn(async move { server.run_on_socket(config, &listener).await });
        let idle = Duration::from_millis(100);
        let forward = ServerForward::start_with_idle(
            profile,
            Identity::generate()?,
            18766,
            idle,
            &traffic::UPDATES,
        )?;
        let origin = forward.origin.trim_start_matches("http://");
        tokio::time::timeout(Duration::from_secs(8), async {
            for expected in 2..=3 {
                let mut stream = tokio::net::TcpStream::connect(origin).await?;
                for part in [b"part", b"done"] {
                    stream.write_all(part).await?;
                    let mut response = [0; 4];
                    stream.read_exact(&mut response).await?;
                    assert_eq!(&response, part);
                    if part == b"part" {
                        tokio::time::sleep(idle * 2).await;
                    }
                }
                assert_eq!(authenticated.load(Ordering::Relaxed), expected);
                drop(stream);
                // Only the listener and the test should retain the counter.
                tokio::time::timeout(Duration::from_secs(2), async {
                    while Arc::strong_count(&authenticated) > 2 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .context("idle SSH client stayed connected")?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn server_reopens_stalled_channels_on_one_replacement_connection() -> Result<()> {
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
        let fingerprint = host_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let server_address = listener.local_addr()?;
        let profile = SshProfile {
            host: "127.0.0.1".into(),
            port: server_address.port(),
            user: "fixture".into(),
            socket: "/unused.sock".into(),
            fingerprint,
        };
        let authenticated = Arc::new(AtomicUsize::new(0));
        let mut server = TestSshServer {
            authenticated: Arc::clone(&authenticated),
            first: false,
            forwarded: 0,
        };
        let config = Arc::new(server::Config {
            keys: vec![host_key],
            ..server::Config::default()
        });
        let task = tokio::spawn(async move { server.run_on_socket(config, &listener).await });
        let forward = ServerForward::start(profile, Identity::generate()?, 8765)?;
        let origin = forward.origin.trim_start_matches("http://");
        let exchange = |message: [u8; 4]| async move {
            let mut stream = tokio::net::TcpStream::connect(origin).await?;
            stream.write_all(&message).await?;
            let mut response = [0; 4];
            stream.read_exact(&mut response).await?;
            assert_eq!(message, response);
            Ok::<_, std::io::Error>(())
        };
        let timeout = Duration::from_secs(9);
        tokio::time::timeout(timeout, exchange(*b"warm")).await??;
        // A local readiness probe can read the SSH greeting without authenticating.
        let mut probe = tokio::net::TcpStream::connect(server_address).await?;
        let mut greeting = [0; 4];
        tokio::time::timeout(timeout, probe.read_exact(&mut greeting)).await??;
        assert_eq!(&greeting, b"SSH-");
        drop(probe);
        let (first, second) = tokio::time::timeout(timeout, async {
            tokio::join!(exchange(*b"one!"), exchange(*b"two!"))
        })
        .await?;
        first.context("first request after the connection stalled")?;
        second.context("second request after the connection stalled")?;
        assert_eq!(authenticated.load(Ordering::Relaxed), 2);
        drop(forward);
        task.abort();
        Ok(())
    }

    #[test]
    #[ignore = "requires the disposable OpenSSH, Rex and Collie Server fixture"]
    fn settings_preflight_checks_pin_socket_and_server_before_accepting_a_profile() -> Result<()> {
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(std::env::var("COLLIE_PHONE_PROFILE")?)?)?;
        let profile: SshProfile = serde_json::from_value(settings.clone())?;
        let encoded = std::fs::read_to_string(std::env::var("COLLIE_SSH_PROOF_KEY")?)?;
        let identity = Identity(Arc::new(russh::keys::decode_secret_key(&encoded, None)?));
        let port = settings["hq"]["port"].as_u64().context("Fixture Collie Server port")? as u16;
        let token = settings["hq"]["token"]
            .as_str()
            .context("Fixture Collie Server token")?;

        let mut candidate = profile.clone();
        candidate.fingerprint = std::env::var("COLLIE_SSH_PROOF_WRONG_PIN")?;
        assert!(verify_connection(&candidate, &identity, None).is_err());

        candidate = profile.clone();
        candidate.socket.push_str(".missing");
        let failure = verify_connection(&candidate, &identity, None)
            .err()
            .context("Accepted a missing Rex socket")?;
        assert!(format!("{failure:#}").contains("Check the Rex socket"));

        let failure = verify_connection(&profile, &identity, Some((port, &"0".repeat(64))))
            .err()
            .context("Accepted a rejected Collie Server token")?;
        // Collie Server hides protected routes when the bearer token is rejected.
        assert!(
            failure.chain().any(|cause| {
                matches!(
                    cause.downcast_ref::<ureq::Error>(),
                    Some(ureq::Error::StatusCode(404))
                )
            }),
            "{failure:#}"
        );

        assert!(verify_connection(&profile, &identity, None)?.is_none());
        let (forward, _) = verify_connection(&profile, &identity, Some((port, token)))?
            .context("Missing checked Collie Server forward")?;
        crate::server_api::check_forwarded_attention(&forward.origin, token)?;
        let (automatic, fetched) = verify_connection(&profile, &identity, Some((port, "")))?
            .context("Missing automatic Collie Server")?;
        ensure!(fetched == token);
        crate::server_api::check_forwarded_attention(&automatic.origin, &fetched)?;
        let path = std::env::var("COLLIE_TEST_HQ_CREDENTIAL")?;
        for bad in ["", "unexpected", &"a".repeat(200), &"b".repeat(64)] {
            std::fs::write(&path, bad)?;
            let error = verify_connection(&profile, &identity, Some((port, "")))
                .err()
                .context("Accepted invalid automatic Collie Server")?;
            ensure!(bad.is_empty() || !format!("{error:#}").contains(bad));
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_os = "android")))]
pub(crate) fn preview_fixture(socket: &str) -> Result<(SshProfile, Identity)> {
    let mut profile: SshProfile = serde_json::from_str(&std::env::var("COLLIE_PREVIEW_PROFILE")?)?;
    profile.socket = socket.to_owned();
    let encoded = std::fs::read_to_string(std::env::var("COLLIE_PREVIEW_KEY")?)?;
    let identity = Identity(Arc::new(russh::keys::decode_secret_key(&encoded, None)?));
    Ok((profile, identity))
}

/// Only the embedded updater is executed. Request data goes to stdin, never
/// into the remote shell command or a user-selected executable.
#[cfg(feature = "client")]
pub(crate) async fn server_update(
    profile: &SshProfile,
    identity: &Identity,
    data: Vec<u8>,
) -> Result<Vec<u8>> {
    use russh::ChannelMsg;
    tokio::time::timeout(Duration::from_secs(25), async {
        let ssh = authenticated(profile, identity, &traffic::UPDATES).await?;
        let mut channel = ssh.handle.channel_open_session().await?;
        channel.exec(true, crate::updates::SSH_COMMAND).await?;
        channel.data_bytes(data).await?;
        channel.eof().await?;
        let mut output = vec![];
        let mut success = false;
        while let Some(m) = channel.wait().await {
            match m {
                ChannelMsg::Data { data } => {
                    ensure!(
                        output.len() + data.len() <= 8192,
                        "Oversized update response"
                    );
                    output.extend_from_slice(&data);
                }
                ChannelMsg::ExitStatus { exit_status } => success = exit_status == 0,
                ChannelMsg::Failure | ChannelMsg::ExitSignal { .. } => {
                    bail!("SSH refused update operation")
                }
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        ensure!(
            success,
            "Update service unavailable. Check Python 3.10+ and SSH permissions."
        );
        Ok(output)
    })
    .await
    .context("SSH update check timed out")?
}
