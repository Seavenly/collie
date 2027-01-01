use super::{Worker, decode};
use anyhow::{Context, Result};
use collie_protocol::health::Snapshot;
use std::{sync::mpsc, time::Duration};

pub enum Failure {
    Unsupported,
    Unavailable,
}
pub type Response = mpsc::Receiver<Result<Snapshot, Failure>>;
impl Worker {
    pub fn health(&self, server: &str, range: Option<u32>, processes: bool) -> Result<Response> {
        let client = self.client_for(server)?;
        let (send, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("server-health".into())
            .spawn(move || {
                let fetch = || {
                    let mut query = Vec::new();
                    if let Some(seconds) = range {
                        query.push(format!("range={seconds}"));
                    }
                    if processes {
                        query.push("processes=1".into());
                    }
                    let response = client
                        .agent
                        .get(format!("{}/v1/health?{}", client.origin, query.join("&")))
                        .config()
                        .timeout_global(Some(Duration::from_secs(6)))
                        .http_status_as_error(false)
                        .build()
                        .header("Authorization", &client.authorization)
                        .call()
                        .map_err(|_| Failure::Unavailable)?;
                    if response.status() == 404 {
                        return Err(Failure::Unsupported);
                    }
                    decode(response, 512 * 1024).map_err(|_| Failure::Unavailable)
                };
                let _ = send.send(fetch());
            })
            .context("Starting health request")?;
        Ok(rx)
    }
}
