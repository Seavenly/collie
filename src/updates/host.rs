use crate::{State, servers, ssh};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
#[cfg(not(target_os = "android"))]
use std::io::Write;
#[cfg(not(target_os = "android"))]
use std::process::{Command, Stdio};

const SOURCE: &str = include_str!("../../scripts/client-update.py");
#[cfg(not(target_os = "android"))]
const BOOT: &str = "import sys;SOURCE=sys.stdin.readline();import json;SOURCE=json.loads(SOURCE);exec(compile(SOURCE,\"collie-update\",\"exec\"))";
pub(crate) const SSH_COMMAND: &str = "python3 -I -c 'import sys,json;SOURCE=json.loads(sys.stdin.readline());exec(compile(SOURCE,\"collie-update\",\"exec\"))'";

#[derive(Deserialize, Clone, Default)]
pub(super) struct Entry {
    pub previous: Option<String>,
    pub version: String,
    pub rollback: bool,
}

#[derive(Deserialize, Clone, Default)]
pub(super) struct Status {
    #[serde(default)]
    pub history: Vec<Entry>,
    #[serde(default)]
    pub verified: bool,
    pub operation: Option<String>,
    pub target: String,
    pub running: Option<String>,
    pub message: String,
    pub recovery: Option<String>,
    pub busy: bool,
    /// The running server's build revision. Older servers and helpers omit it.
    #[serde(default)]
    pub build: Option<String>,
}

pub(super) enum Host {
    Remote(ssh::SshProfile, ssh::Identity),
    #[cfg(not(target_os = "android"))]
    Local,
}

impl Host {
    pub fn from_config(s: &State, cfg: &servers::Config) -> Result<Self> {
        ensure!(!s.demo, "Demo mode");
        ensure!(
            cfg.hq_port.is_empty() || cfg.hq_port == "8765",
            "Custom server port. Update manually."
        );
        #[cfg(not(target_os = "android"))]
        if cfg.host.is_empty() {
            ensure!(
                !cfg.socket.is_empty()
                    && (cfg.hq_url == "http://127.0.0.1:8765"
                        || cfg.hq_url == "http://localhost:8765"),
                "Use Collie SSH or local Collie Server for updates"
            );
            return Ok(Self::Local);
        }
        let profile = cfg.ssh_profile()?;
        #[cfg(target_os = "android")]
        let identity = s.android.identity.clone().context("SSH key unavailable")?;
        #[cfg(not(target_os = "android"))]
        let identity = servers::desktop::identity()?;
        Ok(Self::Remote(profile, identity))
    }

    pub fn send(&self, request: &serde_json::Value) -> Result<Status> {
        let data = format!("{}\n{request}\n", serde_json::to_string(SOURCE)?).into_bytes();
        let bytes = match self {
            Self::Remote(profile, identity) => tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(ssh::server_update(profile, identity, data))?,
            #[cfg(not(target_os = "android"))]
            Self::Local => {
                let mut p = Command::new("python3")
                    .args(["-I", "-c", BOOT])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()?;
                p.stdin.take().unwrap().write_all(&data)?;
                let out = p.wait_with_output()?;
                ensure!(
                    out.status.success(),
                    "Check local update permissions and Python 3.10+"
                );
                out.stdout
            }
        };
        serde_json::from_slice(&bytes).context("Unexpected host update response")
    }
}
