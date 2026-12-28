use crate::{
    backend::{Backend, Target},
    protocol::{Endpoint, Socket, data},
};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Bytes;

const PROTOCOL: &str = "rex.data.terminal.v1";
const SNAPSHOT_HEADER: &[u8] = b"GHOSTSNP\x01\x00";
const RECORD_HEADER_LEN: usize = 10;
const FINISH_RECORD: u16 = 6;
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;

pub struct TerminalStream {
    socket: Socket,
    pub nonce: u64,
}

pub struct InitialSnapshot {
    pub snapshot: Vec<u8>,
    pub trailing_output: Vec<u8>,
}

impl TerminalStream {
    /// Opens a read-only stream. Input and ownership stay on the control connection.
    pub async fn connect(path: &str, backend: &mut Backend, target: &Target) -> Result<Self> {
        Self::connect_endpoint(&Endpoint::Unix(path.to_owned()), backend, target).await
    }

    pub(crate) async fn connect_endpoint(
        endpoint: &Endpoint,
        backend: &mut Backend,
        target: &Target,
    ) -> Result<Self> {
        let authorize = async {
            backend.attach(&target.session).await?;
            let response = backend
                .control
                .call(
                    "data.connect",
                    json!({
                        "session_id": target.session,
                        "block_id": target.block,
                        "data_ref_id": "terminal",
                        "subprotocol": PROTOCOL,
                    }),
                )
                .await?;
            response["ticket"]
                .as_str()
                .map(str::to_owned)
                .context("Rex omitted the data ticket")
        };
        let (socket, nonce) = tokio::time::timeout(
            Duration::from_secs(10),
            data::open_data(endpoint, PROTOCOL, authorize),
        )
        .await
        .context("Rex terminal data handshake timed out")??;
        ensure!(nonce != 0, "Missing Rex terminal stream nonce");
        Ok(Self { socket, nonce })
    }

    pub async fn initial_snapshot(&mut self) -> Result<InitialSnapshot> {
        tokio::time::timeout(Duration::from_secs(30), async {
            let mut bytes = Vec::new();
            self.read_until(&mut bytes, SNAPSHOT_HEADER.len()).await?;
            ensure!(
                bytes.starts_with(SNAPSHOT_HEADER),
                "Unsupported Ghostty snapshot header"
            );
            let mut offset = SNAPSHOT_HEADER.len();
            loop {
                let header_end = offset + RECORD_HEADER_LEN;
                self.read_until(&mut bytes, header_end).await?;
                let tag = u16::from_le_bytes(bytes[offset..offset + 2].try_into()?);
                let body_len = u32::from_le_bytes(bytes[offset + 2..offset + 6].try_into()?);
                offset = header_end + body_len as usize;
                self.read_until(&mut bytes, offset).await?;
                if tag == FINISH_RECORD {
                    let trailing_output = bytes.split_off(offset);
                    return Ok(InitialSnapshot {
                        snapshot: bytes,
                        trailing_output,
                    });
                }
            }
        })
        .await
        .context("Rex terminal snapshot timed out")?
    }

    async fn read_until(&mut self, bytes: &mut Vec<u8>, len: usize) -> Result<()> {
        ensure!(
            len <= MAX_SNAPSHOT_BYTES,
            "Rex terminal snapshot exceeds 64 MiB"
        );
        while bytes.len() < len {
            let next = self.read().await?;
            ensure!(
                next.len() <= MAX_SNAPSHOT_BYTES - bytes.len(),
                "Rex terminal snapshot buffer exceeds 64 MiB"
            );
            bytes.extend_from_slice(&next);
        }
        Ok(())
    }

    pub async fn read(&mut self) -> Result<Bytes> {
        data::read_data(&mut self.socket).await
    }
}
