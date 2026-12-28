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
pub(crate) struct Jira {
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

/// A launch needs descriptions and current links for *every* story. The
/// workspace's best-effort cached links are for display only.
impl Jira {
    pub(crate) async fn work_item(&self, id: &str, fields: &str) -> Result<Value> {
        match &self.backend {
            Backend::Cli(_) => cli::work(&["view", id, "--fields", fields]).await,
            Backend::Rest(c) => {
                c.get(&format!("/rest/api/3/issue/{id}"), &[("fields", fields)])
                    .await
            }
        }
    }

    pub(crate) async fn launch_rows(&self, epic: &str) -> Result<(Value, Vec<Value>)> {
        ensure!(
            issue(epic).as_deref() == Some(epic),
            "Invalid Jira epic key"
        );
        let parent = self.work_item(epic, "key,summary,description").await?;
        ensure!(
            key(&parent).as_deref() == Some(epic),
            "Jira returned a different epic"
        );
        let jql = format!("parent = {epic} ORDER BY Rank ASC");
        let fields = "summary,description,status,labels,issuetype,issuelinks";
        let mut stories = match &self.backend {
            Backend::Rest(c) => c
                .search_fields(&jql, fields)
                .await?
                .into_values()
                .collect::<Vec<_>>(),
            Backend::Cli(_) => {
                let result = cli::work(&[
                    "search",
                    "--jql",
                    &jql,
                    "--fields",
                    "key,summary",
                    "--paginate",
                ])
                .await?;
                let rows = result.as_array().context("Missing Jira rows")?;
                ensure!(rows.len() <= 500, "Too many stories");
                let mut stories = Vec::new();
                for batch in rows.chunks(6) {
                    let mut tasks = tokio::task::JoinSet::new();
                    for (pos, row) in batch.iter().enumerate() {
                        let id = key(row).context("Missing Jira story key")?;
                        let rank = stories.len() + pos;
                        tasks.spawn(async move {
                            let mut full =
                                cli::work(&["view", &id, "--fields", &format!("key,{fields}")])
                                    .await?;
                            ensure!(key(&full) == Some(id), "Jira returned a different story");
                            full["position"] = rank.into();
                            Ok::<_, anyhow::Error>(full)
                        });
                    }
                    while let Some(task) = tasks.join_next().await {
                        stories.push(task??)
                    }
                }
                stories
            }
        };
        stories.sort_by_key(|story| story["position"].as_u64());
        for row in &stories {
            ensure!(
                row["fields"]["issuelinks"].is_array(),
                "No dependency evidence for {}. Check Jira access.",
                row["key"]
            );
        }
        Ok((parent, stories))
    }

    /// Read back each external effect before retrying it after a disconnect.
    pub(crate) async fn reconcile(
        &self,
        id: &str,
        status: Option<&str>,
        comment: Option<(&str, &str)>,
    ) -> Result<()> {
        ensure!(issue(id).as_deref() == Some(id), "Invalid Jira issue key");
        let base = format!("/rest/api/3/issue/{id}");
        if let Some(status) = status {
            ensure!(
                matches!(status, "In Progress" | "Done"),
                "Invalid Jira transition"
            );
            let current = self.work_item(id, "key,status").await?;
            let field = &current["fields"]["status"];
            let category = field["statusCategory"]["key"]
                .as_str()
                .context("Missing Jira status")?;
            let transitioned = category == "done"
                || field["name"] == status
                || (category == "indeterminate" && status == "In Progress");
            if !transitioned {
                match &self.backend {
                    Backend::Cli(_) => {
                        provider::read(
                            "acli",
                            &[
                                "jira",
                                "workitem",
                                "transition",
                                "--key",
                                id,
                                "--status",
                                status,
                                "--yes",
                                "--json",
                            ],
                            None,
                            LIMIT,
                            30,
                            false,
                        )
                        .await?;
                    }
                    Backend::Rest(c) => {
                        let path = format!("{base}/transitions");
                        let data = c.get(&path, &[]).await?;
                        let choices = data["transitions"]
                            .as_array()
                            .context("Missing Jira transitions")?
                            .iter()
                            .filter(|row| row["to"]["name"] == status)
                            .collect::<Vec<_>>();
                        ensure!(
                            choices.len() == 1,
                            "No unambiguous Jira transition to {status}"
                        );
                        let transition =
                            choices[0]["id"].as_str().context("Missing transition id")?;
                        c.post(&path, &json!({"transition":{"id":transition}}))
                            .await?;
                    }
                }
            }
        }
        if let Some((marker, body)) = comment {
            let body = format!("{body}\n\n{marker}");
            match &self.backend {
                Backend::Cli(_) => {
                    let comments =
                        cli::work(&["comment", "list", "--key", id, "--paginate"]).await?;
                    ensure!(
                        comments.is_array() || comments["comments"].is_array(),
                        "Unreadable Jira comments"
                    );
                    if comments.to_string().contains(marker) {
                        return Ok(());
                    }
                    provider::read(
                        "acli",
                        &[
                            "jira", "workitem", "comment", "create", "--key", id, "--body", &body,
                            "--json",
                        ],
                        None,
                        LIMIT,
                        30,
                        false,
                    )
                    .await?;
                }
                Backend::Rest(c) => {
                    let path = format!("{base}/comment");
                    let mut offset = 0;
                    loop {
                        let data = c
                            .get(
                                &path,
                                &[("startAt", &offset.to_string()), ("maxResults", "100")],
                            )
                            .await?;
                        let rows = data["comments"]
                            .as_array()
                            .context("Missing Jira comments")?;
                        if data["comments"].to_string().contains(marker) {
                            return Ok(());
                        }
                        offset += rows.len();
                        if offset
                            >= data["total"]
                                .as_u64()
                                .context("Missing Jira comment count")?
                                as usize
                        {
                            break;
                        }
                        ensure!(
                            !rows.is_empty() && offset < 10000,
                            "Jira comment lookup incomplete"
                        );
                    }
                    let lines = body
                        .lines()
                        .map(|line| {
                            if line.is_empty() {
                                json!({"type":"paragraph"})
                            } else {
                                json!({"type":"paragraph","content":[{"type":"text","text":line}]})
                            }
                        })
                        .collect::<Vec<_>>();
                    c.post(
                        &path,
                        &json!({"body":{"type":"doc","version":1,"content":lines}}),
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }
}
