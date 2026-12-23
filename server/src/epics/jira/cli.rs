//! acli search omits links, so fetch at most six work item views in
//! parallel and reuse their links until a change query invalidates them.
use super::{LIMIT, Rows, key};
use crate::{
    epics::{cache, evidence},
    provider,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use tokio::sync::Mutex;

pub(super) async fn work(args: &[&str]) -> Result<Value> {
    let mut command = vec!["jira", "workitem"];
    command.extend_from_slice(args);
    command.push("--json");
    let data = provider::read("acli", &command, None, LIMIT, 45, false).await?;
    Ok(serde_json::from_slice(&data)?)
}

pub(super) struct Cli {
    path: PathBuf,
    links: Mutex<Rows>,
}

async fn changed(keys: &[String], age: i64) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    for batch in keys.chunks(45) {
        let query = format!(
            "key in ({}) AND updated >= -{}m",
            batch.join(", "),
            age.max(0) / 60 + 2
        );
        let rows = work(&[
            "search",
            "--jql",
            &query,
            "--fields",
            "key,summary",
            "--paginate",
        ])
        .await?;
        found.extend(
            rows.as_array()
                .context("Invalid changed issues")?
                .iter()
                .filter_map(key),
        );
    }
    Ok(found)
}
impl Cli {
    pub fn new(root: &Path) -> Self {
        let path = root.join("epic-jira-links.json");
        let links = evidence(root, &path, 64 * 1024 * 1024)
            .ok()
            .and_then(|(rows, _)| serde_json::from_value::<Rows>(rows).ok())
            .unwrap_or_default();
        Self {
            path,
            links: Mutex::new(links),
        }
    }
    pub async fn search(&self, jql: &str, summary: bool) -> Result<Rows> {
        let fields = if summary {
            "key,summary"
        } else {
            "key,summary,status,labels"
        };
        let rows = work(&["search", "--jql", jql, "--fields", fields, "--paginate"]).await?;
        let mut result = Rows::new();
        for row in rows.as_array().context("Missing Jira rows")? {
            if let Some(id) = key(row) {
                let mut ranked = row.clone();
                ranked["position"] = result.len().into();
                result.insert(id, ranked);
            }
        }
        ensure!(result.len() <= 500, "Too many issues");
        if summary {
            return Ok(result);
        }
        let mut links = self.links.lock().await;
        let now = jiff::Timestamp::now().as_second();
        let keys = result.keys().cloned().collect::<Vec<_>>();
        let age = |row: &Value| row["at"].as_f64().map(|s| now.saturating_sub(s as i64));
        let oldest = keys.iter().filter_map(|k| age(links.get(k)?)).max();
        let updates = if let Some(oldest) = oldest {
            changed(&keys, oldest).await.ok()
        } else {
            None
        };
        for chunk in keys.chunks(6) {
            let mut tasks = tokio::task::JoinSet::new();
            for id in chunk {
                if let Some(saved) = links.get(id)
                    && saved["links"].is_array()
                    && let Some(age) = age(saved)
                    && updates
                        .as_ref()
                        .map_or(age < 600, |set| age < 7 * 86400 && !set.contains(id))
                {
                    continue;
                }
                let name = id.clone();
                tasks.spawn(async move {
                    let data = work(&["view", &name, "--fields", "key,issuelinks"]).await;
                    (name, data)
                });
            }
            while let Some(task) = tasks.join_next().await {
                let (id, data) = task?;
                if let Ok(row) = data
                    && row["fields"].is_object()
                {
                    let found = row["fields"]["issuelinks"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    links.insert(id, json!({"at":now,"links":found}));
                }
            }
        }
        for (id, row) in &mut result {
            ensure!(row["fields"].is_object(), "Missing fields");
            row["fields"]["issuelinks"] = links
                .get(id)
                .map(|l| l["links"].clone())
                .unwrap_or(json!([]));
        }
        if links.len() > 4000 {
            let mut saved = std::mem::take(&mut *links).into_iter().collect::<Vec<_>>();
            saved.sort_by_key(|(_, row)| age(row));
            links.extend(saved.into_iter().take(4000));
        }
        let rows = serde_json::to_value(&*links)?;
        let path = self.path.clone();
        let _ = tokio::task::spawn_blocking(move || cache::save(&path, &rows)).await;
        Ok(result)
    }
}
