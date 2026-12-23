//! Jira Cloud and Atlassian CLI share the same story and dependency projection.
mod cli;
mod rest;
use super::{issue, label, model::Rows, strings};
use crate::{host, notes, provider};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

pub(super) use rest::HttpError;
pub(super) const LIMIT: u64 = 2 * 1024 * 1024;
enum Backend {
    Rest(Box<rest::Cloud>),
    Cli(cli::Cli),
}
pub(super) struct Jira {
    pub origin: String,
    backend: Backend,
}

fn site(input: &str) -> Result<String> {
    ensure!(
        Regex::new(r"^https://[a-z0-9][a-z0-9-]*\.atlassian\.net/?$")?.is_match(input),
        "Use the HTTPS URL of the Jira Cloud site."
    );
    Ok(input.trim_end_matches('/').to_owned())
}
fn key(row: &Value) -> Option<String> {
    let raw = row["key"].as_str()?;
    issue(raw).filter(|s| s == raw)
}
fn facts(row: &Value) -> Value {
    let fields = &row["fields"];
    json!({"title":fields["summary"],"status":fields["status"]["name"],"category":fields["status"]["statusCategory"]["key"],
    "labels":strings(&fields["labels"]).collect::<Vec<_>>()})
}

impl Jira {
    pub async fn configured(state: &Path) -> Result<Option<Self>> {
        if let (Some(url), Some(email), Some(token)) = (
            host::setting("COLLIE_EPIC_JIRA_URL"),
            host::setting("COLLIE_EPIC_JIRA_EMAIL"),
            host::variable("COLLIE_EPIC_JIRA_TOKEN_FILE"),
        ) {
            let origin = site(&url)?;
            let backend = Backend::Rest(Box::new(rest::Cloud::new(&origin, email, token)?));
            return Ok(Some(Self { origin, backend }));
        }
        let folder = notes::config_directory()?;
        let Ok((data, _)) = super::evidence(&folder, &folder.join("epic.json"), 256 * 1024) else {
            return Ok(None);
        };
        if data["jira"] != "acli" || host::executable("acli").is_none() {
            return Ok(None);
        }
        let Ok(bytes) =
            provider::read("acli", &["jira", "auth", "status"], None, 65536, 15, false).await
        else {
            return Ok(None);
        };
        let text = String::from_utf8_lossy(&bytes);
        let Some(captures) =
            Regex::new(r"Site:\s*([a-z0-9][a-z0-9-]*\.atlassian\.net)(?:\s|$)")?.captures(&text)
        else {
            return Ok(None);
        };
        let origin = site(&format!("https://{}", &captures[1]))?;
        Ok(Some(Self {
            origin,
            backend: Backend::Cli(cli::Cli::new(state)),
        }))
    }

    async fn search(&self, jql: &str, summary: bool) -> Result<Rows> {
        let rows = match &self.backend {
            Backend::Cli(c) => c.search(jql, summary).await?,
            Backend::Rest(c) => c.search(jql, summary).await?,
        };
        ensure!(rows.len() <= 500, "Too many Jira issues");
        Ok(rows)
    }
    async fn read(&self, signature: &Value, titles: bool) -> Result<Value> {
        let keys = if titles { signature } else { &signature[1] };
        let mut rows = Rows::new();
        let mut epic = "";
        if !titles {
            epic = signature[0].as_str().context("Missing epic")?;
            ensure!(issue(epic).as_deref() == Some(epic), "Invalid epic");
            rows = self
                .search(&format!("parent = {epic} ORDER BY Rank ASC"), false)
                .await?;
        }
        let extras = strings(keys)
            .filter(|k| !rows.contains_key(*k) && issue(k).as_deref() == Some(*k))
            .collect::<Vec<_>>();
        let mut names = Rows::new();
        for batch in extras.chunks(45) {
            for (key, row) in self
                .search(&format!("key in ({})", batch.join(", ")), titles)
                .await?
            {
                if titles {
                    let title = label(&row["fields"]["summary"], 512);
                    if !title.is_empty() {
                        names.insert(key, title.into());
                    }
                } else {
                    let mut extra = row;
                    extra["position"] = Value::Null;
                    rows.insert(key, extra);
                }
            }
        }
        if titles {
            return Ok(serde_json::to_value(names)?);
        }
        let mut stories = Rows::new();
        let mut outside = Rows::new();
        for (id, row) in &rows {
            let mut story = facts(row);
            story["rank"] = row["position"].clone();
            let mut blockers = vec![];
            let mut blocks = vec![];
            for link in row["fields"]["issuelinks"].as_array().into_iter().flatten() {
                if !link["type"]["name"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("blocks"))
                {
                    continue;
                }
                for (field, targets) in [
                    ("inwardIssue", &mut blockers),
                    ("outwardIssue", &mut blocks),
                ] {
                    if let Some(k) = key(&link[field]) {
                        if !rows.contains_key(&k) {
                            outside.insert(k.clone(), facts(&link[field]));
                        }
                        targets.push(k);
                    }
                }
            }
            story["blocked_by"] = json!(blockers);
            story["blocks"] = json!(blocks);
            stories.insert(id.clone(), story);
        }
        let summary = match &self.backend {
            Backend::Cli(_) => cli::work(&["view", epic, "--fields", "key,summary"]).await,
            Backend::Rest(c) => {
                c.get(
                    &format!("/rest/api/3/issue/{epic}"),
                    &[("fields", "summary")],
                )
                .await
            }
        }
        .unwrap_or_default();
        Ok(
            json!({"stories":stories,"outside":outside,"title":label(&summary["fields"]["summary"],512),"origin":self.origin}),
        )
    }
    async fn bounded(&self, signature: &Value, titles: bool) -> Result<Value> {
        if matches!(self.backend, Backend::Rest(_)) {
            tokio::time::timeout(Duration::from_secs(20), self.read(signature, titles)).await?
        } else {
            self.read(signature, titles).await
        }
    }
    pub async fn tracker(&self, signature: &Value) -> Result<Value> {
        self.bounded(signature, false).await
    }
    pub async fn titles(&self, signature: &Value) -> Result<Value> {
        self.bounded(signature, true).await
    }
}
