//! Bound fan-out over the Rex catalog. An unreadable terminal blocks removal,
//! whereas incomplete local process or Claude checks need explicit confirmation.
use super::process::{self, Tree};
use crate::{host, rex, runtime::background};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};
use tokio::task::JoinSet;

pub const MAX: usize = 48;
pub type Address = [String; 2];

pub async fn sessions() -> Result<Vec<Value>> {
    let mut result = rex::call("session.list", json!({})).await?;
    let list = result["sessions"]
        .as_array_mut()
        .context("Missing Rex sessions.")?;
    for row in list.iter() {
        rex::target("session", row["session_id"].as_str())?;
    }
    Ok(std::mem::take(list))
}

pub async fn terminals(session: &str) -> Result<Vec<Value>> {
    let reply = rex::call("session.list_blocks", json!({"session_id":session})).await?;
    let mut panes = vec![];
    for block in reply["blocks"].as_array().context("Missing Rex blocks.")? {
        if block["creator_name"] == "com.superlogical.terminal" {
            rex::target("block", block["block_id"].as_str())?;
            panes.push(block.clone());
        }
    }
    Ok(panes)
}

#[derive(Default)]
pub struct Terminal {
    pub ended: bool,
    pub paths: Vec<PathBuf>,
    pub pids: Vec<i32>,
}

async fn terminal([session, block]: &Address) -> Result<Terminal> {
    let info = rex::call(
        "com.superlogical.terminal.process",
        json!({"session_id":session,"block_id":block,"args":{}}),
    )
    .await?;
    let mut result = Terminal {
        ended: !info["last_exit"].is_null(),
        ..Default::default()
    };
    if !result.ended {
        for key in ["foreground", "child"] {
            let value = &info[key];
            if let Some(path) = value["cwd"]
                .as_str()
                .map(Path::new)
                .filter(|p| p.is_absolute())
            {
                result
                    .paths
                    .push(path.canonicalize().unwrap_or_else(|_| path.into()));
            }
            if let Some(pid) = value["pid"]
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .filter(|n| *n > 1)
            {
                result.pids.push(pid);
            }
        }
    }
    Ok(result)
}

pub async fn processes(addresses: Vec<Address>) -> Result<HashMap<Address, Terminal>> {
    ensure!(
        addresses.len() <= MAX,
        "This task has too many terminals to inspect together."
    );
    let mut tasks = JoinSet::new();
    let mut result = HashMap::new();
    for address in addresses {
        if tasks.len() >= 6
            && let Some(task) = tasks.join_next().await
        {
            let (key, term) = task?;
            result.insert(key, term);
        }
        tasks.spawn(async move {
            let term = terminal(&address).await.unwrap_or_default();
            (address, term)
        });
    }
    while let Some(task) = tasks.join_next().await {
        let (key, term) = task?;
        result.insert(key, term);
    }
    Ok(result)
}

async fn tabs(sessions: &[Value], excluded: &[Address]) -> Result<Vec<(Address, Terminal)>> {
    ensure!(sessions.len() <= MAX, "Too many Rex sessions");
    let mut panes = HashMap::new();
    for chunk in sessions.chunks(6) {
        let mut tasks = JoinSet::new();
        for entry in chunk {
            let session = rex::target("session", entry["session_id"].as_str())?;
            tasks.spawn(async move {
                let blocks = terminals(&session).await?;
                Ok::<_, anyhow::Error>((session, blocks))
            });
        }
        while let Some(task) = tasks.join_next().await {
            let (session, blocks) = task??;
            for block in blocks {
                let id = rex::target("block", block["block_id"].as_str())?;
                let address = [session.clone(), id.clone()];
                if !excluded.contains(&address) {
                    panes.insert(
                        address,
                        [
                            session.clone(),
                            block["window_id"].as_str().unwrap_or(&id).to_owned(),
                        ],
                    );
                }
            }
        }
    }
    let terms = processes(panes.keys().cloned().collect()).await?;
    Ok(terms
        .into_iter()
        .map(|(address, process)| (panes[&address].clone(), process))
        .collect())
}

async fn jobs() -> Result<(Vec<PathBuf>, bool)> {
    if host::executable("claude").is_none() {
        return Ok((vec![], true));
    }
    let config = host::variable("CLAUDE_CONFIG_DIR").unwrap_or(host::home()?.join(".claude"));
    let mut dirs = vec![];
    let mut complete = true;
    for job in background::list(&config).await? {
        if job["kind"] != "background" {
            continue;
        }
        if let Some(path) = job["cwd"]
            .as_str()
            .filter(|s| !s.contains('\0'))
            .map(Path::new)
            .filter(|p| p.is_absolute())
        {
            dirs.push(path.canonicalize().unwrap_or_else(|_| path.into()));
        } else {
            complete = false;
        }
    }
    Ok((dirs, complete))
}

pub struct Usage {
    tabs: Vec<(Address, Terminal)>,
    rex_complete: bool,
    jobs: Vec<PathBuf>,
    jobs_complete: bool,
}

impl Usage {
    pub async fn inspect(sessions: &[Value], excluded: &[Address]) -> Self {
        let (tabs, jobs) = tokio::join!(tabs(sessions, excluded), jobs());
        let rex_complete = tabs
            .as_ref()
            .is_ok_and(|list| list.iter().all(|(_, t)| t.ended || !t.paths.is_empty()));
        let (jobs, jobs_complete) = jobs.unwrap_or_default();
        Self {
            tabs: tabs.unwrap_or_default(),
            rex_complete,
            jobs,
            jobs_complete,
        }
    }
    fn tabs(&self, root: &Path) -> usize {
        self.tabs
            .iter()
            .filter(|(_, t)| t.paths.iter().any(|p| p.starts_with(root)))
            .map(|(tab, _)| tab)
            .collect::<HashSet<_>>()
            .len()
    }
    fn jobs(&self, root: &Path) -> usize {
        self.jobs.iter().filter(|p| p.starts_with(root)).count()
    }
    pub fn reasons(&self, root: &Path, tree: &Tree, hard: &mut Vec<String>) -> Result<Vec<String>> {
        let tabs = self.tabs(root);
        if tabs > 0 {
            hard.push(format!(
                "Also open in {tabs} other Rex {}.",
                if tabs == 1 { "tab" } else { "tabs" }
            ));
        }
        let (count, complete) = process::users(root, tree)?;
        if count > 0 {
            hard.push(format!(
                "Still in use by {count} other {}.",
                if count == 1 { "process" } else { "processes" }
            ));
        }
        let jobs = self.jobs(root);
        if jobs > 0 {
            hard.push(format!(
                "Also in use by {jobs} Claude background {}.",
                if jobs == 1 { "job" } else { "jobs" }
            ));
        }
        if !self.rex_complete {
            hard.push(
                "Collie Server could not verify the working folders of other Rex terminals.".into(),
            );
        }
        let mut unknown = vec![];
        if !complete {
            unknown.push("Some local process folders could not be checked.".into());
        }
        if !self.jobs_complete {
            unknown.push("The Claude background jobs could not be checked.".into());
        }
        Ok(unknown)
    }

    pub async fn require_unused(roots: &[&Path], confirmed: bool) -> Result<()> {
        let current = Self::inspect(&sessions().await?, &[]).await;
        ensure!(
            current.rex_complete && roots.iter().all(|root| current.tabs(root) == 0),
            "Rex could not verify that the worktree is free. Git kept it."
        );
        ensure!(
            roots.iter().all(|root| current.jobs(root) == 0),
            "A Claude background job still uses the worktree. Git kept it."
        );
        ensure!(
            current.jobs_complete || confirmed,
            "The Claude background jobs could not be checked. Git kept the worktree."
        );
        Ok(())
    }
}
