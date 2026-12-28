//! Rex data streams use a single-use ticket followed by a binary welcome.
//! Terminal and file transfer protocols diverge after this exchange.
use super::{Endpoint, Socket, connect_socket};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::{Bytes, Message};

#[cfg(feature = "client")]
pub(crate) async fn open_bytes(endpoint: &Endpoint, ticket: &str) -> Result<Socket> {
    let (socket, _) = open_data(endpoint, "rex.data.bytes.v1", async { Ok(ticket) }).await?;
    Ok(socket)
}

/// Overlap the WebSocket upgrade with terminal authorization. Never present
/// a ticket until both succeed. The caller owns the overall timeout.
pub(crate) async fn open_data<T: AsRef<str>>(
    endpoint: &Endpoint,
    protocol: &str,
    authorize: impl Future<Output = Result<T>>,
) -> Result<(Socket, u64)> {
    let (ticket, mut socket) = tokio::try_join!(
        async { parse_ticket(authorize.await?.as_ref()) },
        connect_socket(endpoint, "/api/data", protocol)
    )?;
    let nonce = handshake(&mut socket, ticket).await?;
    Ok((socket, nonce))
}

fn parse_ticket(encoded: &str) -> Result<[u8; 16]> {
    let mut ticket = [0; 16];
    let n = URL_SAFE_NO_PAD
        .decode_slice(encoded, &mut ticket)
        .context("Invalid Rex data ticket")?;
    ensure!(n == ticket.len(), "Invalid Rex data ticket length");
    Ok(ticket)
}

async fn handshake(socket: &mut Socket, ticket: [u8; 16]) -> Result<u64> {
    let mut hello = Vec::with_capacity(17);
    hello.push(1);
    hello.extend(ticket);
    socket.send(Message::Binary(hello.into())).await?;
    let welcome = read_data(socket).await?;
    if welcome.first() == Some(&0x82) {
        bail!("Rex rejected the data connection: {:?}", welcome.get(1));
    }
    ensure!(
        welcome.len() == 32 && welcome[0] == 0x81,
        "Invalid Rex data welcome"
    );
    // Only terminal streams require a nonzero nonce.
    Ok(u64::from_le_bytes(welcome[24..32].try_into()?))
}

pub(crate) async fn read_data(socket: &mut Socket) -> Result<Bytes> {
    loop {
        match socket.next().await.transpose()? {
            Some(Message::Binary(bytes)) => return Ok(bytes),
            Some(Message::Ping(_)) => socket.flush().await?,
            Some(Message::Pong(_)) => {}
            Some(Message::Close(_)) | None => bail!("Rex data stream closed"),
            _ => bail!("Unexpected message on Rex data stream"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixStream;
    use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};

    #[test]
    fn tickets_are_exactly_sixteen_bytes() {
        for len in [0, 15, 17] {
            assert!(parse_ticket(&URL_SAFE_NO_PAD.encode(vec![255; len])).is_err());
        }
        assert!(parse_ticket("!").is_err());
        assert_eq!(
            parse_ticket(&URL_SAFE_NO_PAD.encode([255; 16])).unwrap(),
            [255; 16]
        );
    }

    async fn exchange(reply: Message) -> Result<u64> {
        let (client, server) = UnixStream::pair()?;
        #[cfg(feature = "embedded-ssh")]
        let client: super::super::Transport = Box::new(client);
        let mut client = Socket::from_raw_socket(client, Role::Client, None).await;
        let mut server = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        let rex = async {
            let hello = server.next().await.unwrap().unwrap();
            assert_eq!(hello, Message::Binary([&[1][..], &[7; 16]].concat().into()));
            server.send(Message::Pong(vec![2].into())).await.unwrap();
            server.send(Message::Ping(vec![3].into())).await.unwrap();
            assert_eq!(
                server.next().await.unwrap().unwrap(),
                Message::Pong(vec![3].into())
            );
            server.send(reply).await.unwrap();
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(handshake(&mut client, [7; 16]), rex)
        })
        .await?;
        result
    }

    #[tokio::test]
    async fn negotiation_handles_control_frames_and_preserves_nonce() {
        for nonce in [0_u64, 0x0123456789abcdef] {
            let mut welcome = vec![0; 32];
            welcome[0] = 0x81;
            welcome[24..].copy_from_slice(&nonce.to_le_bytes());
            assert_eq!(
                exchange(Message::Binary(welcome.into())).await.unwrap(),
                nonce
            );
        }
    }

    #[tokio::test]
    async fn declined_malformed_and_closed_streams_fail_before_payload() {
        for (frame, expected) in [
            (Message::Binary(vec![0x82, 1].into()), "rejected"),
            (Message::Binary(vec![0x81; 31].into()), "Invalid"),
            (Message::Binary(vec![0; 32].into()), "Invalid"),
            (Message::Close(None), "closed"),
        ] {
            assert!(
                exchange(frame)
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains(expected)
            );
        }
    }
}
