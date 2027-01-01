//! Loopback transport experiment. The echo channel stands in for keystrokes,
//! the TCP channel for a busy download. Neither endpoint touches real hosts.
use super::*;
use russh::server::{self, Server as _};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::Instant;

#[derive(Clone, Default)]
struct Host(Arc<AtomicUsize>, Option<(String, Identity)>);

impl server::Server for Host {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for Host {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        _: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        if let Some((_, identity)) = &self.1 && key.public_key != identity.0.public_key() {
            return Ok(server::Auth::reject());
        }
        Ok(server::Auth::Accept)
    }

    async fn auth_succeeded(&mut self, _: &mut server::Session) -> Result<(), Self::Error> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn channel_open_direct_streamlocal(
        &mut self,
        channel: russh::Channel<server::Msg>,
        path: &str,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if let Some((socket, _)) = &self.1 {
            assert_eq!(path, socket);
            let mut upstream = tokio::net::UnixStream::connect(socket).await?;
            reply.accept().await;
            tokio::spawn(async move {
                let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut upstream).await;
            });
            return Ok(());
        }
        assert_eq!(path, "/fixture.sock");
        reply.accept().await;
        tokio::spawn(async move {
            let (mut rx, mut tx) = tokio::io::split(channel.into_stream());
            let _ = tokio::io::copy(&mut rx, &mut tx).await;
        });
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: russh::Channel<server::Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        assert_eq!((host, port), ("127.0.0.1", 8765));
        reply.accept().await;
        tokio::spawn(async move {
            let mut stream = channel.into_stream();
            if !matches!(stream.read_u8().await, Ok(1)) {
                return;
            }
            let chunk = [42; 16384];
            while stream.write_all(&chunk).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        });
        Ok(())
    }
}

#[cfg(feature = "client")]
pub(crate) async fn measured_rex(socket: &str) -> Result<(Endpoint, impl Fn() -> u64)> {
    static METER: Counter = Counter::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
    let profile = SshProfile {
        host: "127.0.0.1".into(),
        port: listener.local_addr()?.port(),
        user: "fixture".into(),
        socket: socket.into(),
        fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
    };
    let config = Arc::new(server::Config {
        keys: vec![key],
        preferred: Preferred {
            compression: Cow::Borrowed(&[russh::compression::ZLIB_LEGACY]),
            ..Preferred::default()
        },
        nodelay: true,
        ..Default::default()
    });
    let identity = Identity::generate()?;
    let mut server = Host(Default::default(), Some((socket.into(), identity.clone())));
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(async move { server.run_on_socket(config, &listener).await });
    let connection = authenticated(&profile, &identity, &METER).await?;
    Ok((Endpoint::Ssh(connection), move || {
        let _keep_alive = &tasks;
        METER.total()
    }))
}

async fn trial(shared: bool, nodelay: bool) -> Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
    let profile = SshProfile {
        host: "127.0.0.1".into(),
        port: listener.local_addr()?.port(),
        user: "fixture".into(),
        socket: "/fixture.sock".into(),
        fingerprint: key.public_key().fingerprint(HashAlg::Sha256).to_string(),
    };
    let config = Arc::new(server::Config {
        keys: vec![key],
        nodelay,
        ..Default::default()
    });
    let mut server = Host::default();
    let count = server.0.clone();
    let task = tokio::spawn(async move { server.run_on_socket(config, &listener).await });
    let identity = Identity::generate()?;
    static METER: Counter = Counter::new();
    let before = METER.total();
    let started = Instant::now();
    let rex = authenticated(&profile, &identity, &METER).await?;
    let mut terminal = rex.open().await?;
    let connected = started.elapsed();
    let server_api = if shared {
        rex.clone()
    } else {
        authenticated(&profile, &identity, &METER).await?
    };
    let mut download = server_api.preview(8765, "127.0.0.1:1234".parse()?).await?;
    let setup_bytes = METER.total() - before;
    download.write_u8(1).await?;
    let mut buffer = [0; 16384];
    download.read_exact(&mut buffer).await?;
    let bytes = Arc::new(AtomicUsize::new(0));
    let progress = bytes.clone();
    let reader = tokio::spawn(async move {
        while let Ok(n @ 1..) = download.read(&mut buffer).await {
            progress.fetch_add(n, Ordering::Relaxed);
        }
    });
    let mut samples = Vec::new();
    for key in 0..100u8 {
        tokio::time::sleep(Duration::from_millis(8)).await;
        let start = Instant::now();
        terminal.write_u8(key).await?;
        assert_eq!(terminal.read_u8().await?, key);
        samples.push(start.elapsed().as_micros());
    }
    samples.sort_unstable();
    let received = bytes.load(Ordering::Relaxed);
    ensure!(
        received > 0 && !reader.is_finished(),
        "no concurrent download"
    );
    let connections = count.load(Ordering::Relaxed);
    assert_eq!(connections, if shared { 1 } else { 2 });
    println!(
        "ssh server_nodelay={nodelay} connections={connections} rex_ready_us={} setup_bytes={setup_bytes} download_bytes={received} echo_p50_us={} echo_p95_us={}",
        connected.as_micros(),
        samples[49],
        samples[94]
    );
    reader.abort();
    task.abort();
    Ok(())
}

#[tokio::test]
#[ignore = "opt-in SSH latency measurement"]
async fn compare_transports() -> Result<()> {
    for nodelay in [true, false] {
        for shared in [false, true, true, false] {
            tokio::time::timeout(Duration::from_secs(20), trial(shared, nodelay)).await??;
        }
    }
    Ok(())
}
