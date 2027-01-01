use super::{Worker, decode};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{
    sync::{Arc, Mutex, Weak, mpsc},
    time::Duration,
};

// A server ID can be reused after editing a profile. Track its actual Collie Server
// reader without keeping that worker or any account data alive.
pub(crate) struct Source(Weak<Mutex<super::servers::Latest>>);

impl Source {
    pub(crate) fn current(&self, worker: &Worker, server: &str) -> bool {
        worker
            .member(server)
            .is_ok_and(|member| self.0.ptr_eq(&Arc::downgrade(&member.update)))
    }
}

#[derive(Deserialize, Default)]
pub struct Snapshot {
    pub accounts: Vec<Account>,
    pub message: Option<String>,
    /// Older servers keep no history.
    #[serde(default)]
    pub history: Option<History>,
}

#[derive(Deserialize, Clone)]
pub struct Account {
    pub provider: Provider,
    pub label: String,
    pub captured_at: Option<u64>,
    pub windows: Vec<Window>,
    /// The account's hashed identity, so an account seen from several hosts
    /// counts once. Empty when the host can't tell.
    #[serde(default)]
    pub account: String,
}

/// A month of usage on one host: spend from each account, and tokens, models
/// and tasks from the sessions Collie started there.
#[derive(Deserialize, Default, Clone)]
pub struct History {
    pub month: String,
    #[serde(default)]
    pub months: Vec<String>,
    #[serde(default)]
    pub providers: Vec<ProviderHistory>,
}

#[derive(Deserialize, Clone)]
pub struct ProviderHistory {
    pub provider: Provider,
    /// When this host began counting its sessions.
    pub since: Option<u64>,
    pub collected_at: Option<u64>,
    /// Why the latest collection failed, if it did.
    pub problem: Option<String>,
    #[serde(default)]
    pub accounts: Vec<AccountHistory>,
    #[serde(default)]
    pub days: Vec<Day>,
    #[serde(default)]
    pub models: Vec<ModelUse>,
    #[serde(default)]
    pub tasks: Vec<TaskUse>,
}

#[derive(Deserialize, Clone)]
pub struct AccountHistory {
    pub account: String,
    #[serde(default)]
    pub spend: Vec<MonthSpend>,
    /// The account's own token total for the month, where the provider
    /// reports one.
    pub tokens: Option<u64>,
    #[serde(default)]
    pub days: std::collections::BTreeMap<String, u64>,
    pub updated: Option<u64>,
}

#[derive(Deserialize, Clone)]
pub struct MonthSpend {
    pub month: String,
    pub used: f64,
    pub limit: f64,
    pub unit: String,
    pub usd: Option<f64>,
    pub captured_at: u64,
}

/// Token counts by kind. Input is uncached input.
#[derive(Deserialize, Default, Clone, Copy, PartialEq, Debug)]
pub struct Kinds {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub cached: u64,
    #[serde(default)]
    pub cache_write: u64,
    #[serde(default)]
    pub output: u64,
}

impl Kinds {
    pub fn total(&self) -> u64 {
        self.input + self.cached + self.cache_write + self.output
    }
    pub fn add(&mut self, other: &Kinds) {
        self.input += other.input;
        self.cached += other.cached;
        self.cache_write += other.cache_write;
        self.output += other.output;
    }
}

#[derive(Deserialize, Clone)]
pub struct Day {
    pub day: String,
    #[serde(flatten)]
    pub tokens: Kinds,
}

#[derive(Deserialize, Clone)]
pub struct ModelUse {
    pub model: String,
    pub label: String,
    #[serde(default)]
    pub effort: String,
    #[serde(default)]
    pub fast: bool,
    #[serde(flatten)]
    pub tokens: Kinds,
    /// Credits (Codex) or list-price dollars (Claude), in millionths.
    #[serde(default)]
    pub cost: u64,
    pub usd: Option<f64>,
}

#[derive(Deserialize, Clone)]
pub struct TaskUse {
    pub title: String,
    pub repo: String,
    pub sessions: u64,
    #[serde(default)]
    pub unpriced: bool,
    pub tokens: u64,
    #[serde(default)]
    pub cost: u64,
    pub usd: Option<f64>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Codex,
    Claude,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
        }
    }
}

#[derive(Deserialize, Clone)]
pub struct Window {
    pub label: String,
    pub used: f32,
    pub resets_at: Option<u64>,
    pub duration_seconds: Option<u64>,
    /// What a spend allowance has used of what it allows, in each unit the
    /// provider reports. Rolling windows have none.
    #[serde(default)]
    pub amounts: Vec<Amount>,
}

/// An amount spent of an allowance. `unit` is a currency code such as `USD`,
/// or `credits`.
#[derive(Deserialize, Clone)]
pub struct Amount {
    pub used: f64,
    pub limit: f64,
    pub unit: String,
}

#[derive(Deserialize)]
struct Status {
    #[serde(default)]
    problems: Vec<serde_json::Value>,
}

impl Worker {
    /// Whether `server` could not collect some usage lately. Reads only what
    /// the server already holds, never the provider accounts. Servers without
    /// history report none.
    pub fn usage_problems(&self, server: &str) -> Result<mpsc::Receiver<bool>> {
        let client = self.client_for(server)?;
        let (send, reply) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("collie-usage-status".into())
            .spawn(move || {
                let fetch = || -> Result<bool> {
                    let response = client
                        .agent
                        .get(format!("{}/v1/usage?status=1", client.origin))
                        .config()
                        .http_status_as_error(false)
                        .timeout_global(Some(Duration::from_secs(12)))
                        .build()
                        .header("Authorization", &client.authorization)
                        .call()?;
                    if response.status() != 200 {
                        return Ok(false);
                    }
                    let status: Status = decode(response, 64 * 1024)?;
                    Ok(!status.problems.is_empty())
                };
                let _ = send.send(fetch().unwrap_or(false));
            })?;
        Ok(reply)
    }

    pub(crate) fn usage_source(&self, server: &str) -> Option<Source> {
        self.member(server)
            .ok()
            .map(|m| Source(Arc::downgrade(&m.update)))
    }

    pub fn read_usage(&self) -> Result<mpsc::Receiver<Result<Snapshot, String>>> {
        self.read_usage_for(&self.primary)
    }

    pub fn read_usage_for(&self, server: &str) -> Result<mpsc::Receiver<Result<Snapshot, String>>> {
        self.request_usage(server, false, None)
    }

    /// Account usage on `server`, with its history for `month` ("2026-12"),
    /// or this month.
    pub fn request_usage(
        &self,
        server: &str,
        refresh: bool,
        month: Option<&str>,
    ) -> Result<mpsc::Receiver<Result<Snapshot, String>>> {
        let query = month
            .filter(|m| m.len() == 7 && m.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
            .map(|m| format!("?month={m}"))
            .unwrap_or_default();
        let client = self.client_for(server)?;
        let (send, reply) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("collie-usage".into())
            .spawn(move || {
                let fetch = || {
                    let request = client
                        .agent
                        .get(format!("{}/v1/usage{query}", client.origin))
                        .config()
                        .http_status_as_error(false)
                        .timeout_global(Some(Duration::from_secs(12)))
                        .build()
                        .header("Authorization", &client.authorization);
                    let request = if refresh {
                        request.header("Cache-Control", "no-cache")
                    } else {
                        request
                    };
                    let response = request
                        .call()
                        .context("Could not load usage from this Rex host.")?;
                    if response.status() == 404 {
                        bail!("Update Collie Server on this host to see account usage.");
                    }
                    decode(response, 1024 * 1024)
                };
                let _ = send.send(fetch().map_err(|error| error.to_string()));
            })?;
        Ok(reply)
    }
}
