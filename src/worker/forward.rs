//! One listener per preview. The receiver lives on the same worker as the
//! authenticated Rex connection. Losing the connection aborts every stream.
use super::*;
#[cfg(feature = "embedded-ssh")]
use anyhow::ensure;
#[cfg(feature = "embedded-ssh")]
use tokio::net::TcpListener;

#[derive(Debug)]
pub struct Request {
    pub port: u16,
}

#[derive(Debug)]
pub struct Lease {
    pub port: u16,
    _close: oneshot::Sender<()>,
}

impl Lease {
    pub fn channel(port: u16) -> (Self, oneshot::Receiver<()>) {
        let (stop, closed) = oneshot::channel();
        (Self { port, _close: stop }, closed)
    }

    pub fn active(&self) -> bool {
        !self._close.is_closed()
    }
}

#[cfg(feature = "embedded-ssh")]
async fn prepare(
    endpoint: &Endpoint,
    target: &Target,
    req: Request,
) -> Result<(TcpListener, crate::ssh::SshConnection)> {
    let mut backend = Backend::connect_reader(endpoint).await?;
    backend.attach(&target.session).await?;
    let value = backend.terminal_call(target, "ports", json!({})).await?;
    ensure!(
        inspect::listeners(&value).is_some_and(|ports| ports.iter().any(|p| p.port == req.port)),
        "Server is no longer listening in this terminal."
    );
    let Endpoint::Ssh(ssh) = endpoint else {
        anyhow::bail!("Missing SSH connection.");
    };
    Ok((TcpListener::bind(("127.0.0.1", 0)).await?, ssh.clone()))
}

#[cfg(not(feature = "embedded-ssh"))]
pub(super) async fn run(
    _: Endpoint, _: Target, _: Request, reply: oneshot::Sender<Result<Lease, String>>, wake: Wake,
) {
    let _ = reply.send(Err("SSH forwarding is unavailable.".into()));
    wake();
}

#[cfg(feature = "embedded-ssh")]
pub(super) async fn run(
    endpoint: Endpoint,
    target: Target,
    request: Request,
    mut reply: oneshot::Sender<Result<Lease, String>>,
    wake: Wake,
) {
    let port = request.port;
    let prepared = tokio::select! {
        _=reply.closed()=>return,
        result=prepare(&endpoint,&target,request)=>result,
    };
    let Ok((listener, destination)) = prepared else {
        let _=reply.send(Err("Cannot forward this port. Check that the server is still running and SSH forwarding is allowed.".into()));
        wake();
        return;
    };
    let Ok(addr) = listener.local_addr() else {
        return;
    };
    let (lease, mut closed) = Lease::channel(addr.port());
    if reply.send(Ok(lease)).is_err() {
        return;
    }
    wake();
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _=&mut closed=>break,
            _=tasks.join_next(), if !tasks.is_empty()=>{},
            stream=listener.accept(), if tasks.len()<32=>{
                let Ok((mut local, peer)) = stream else { break };
                let ssh = destination.clone();
                tasks.spawn_local(async move {
                    if let Ok(mut remote) = ssh.preview(port, peer).await {
                        let _ = tokio::io::copy_bidirectional(&mut local, &mut remote).await;
                    }
                });
            }
        }
    }
}
