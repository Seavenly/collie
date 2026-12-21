//! Batch direct pull lookups with title searches. An explicit number wins,
//! and an authoritative empty search displaces an obsolete open PR.
use super::{model::prefix, repository};
use crate::provider;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

const FIELDS: &str = r#"
fragment EpicPull on PullRequest {
  number title state mergedAt updatedAt isDraft reviewDecision mergeable mergeStateStatus baseRefName
  additions deletions changedFiles
  commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
  reviewThreads(last: 50) { pageInfo { hasPreviousPage } nodes { isResolved } }
  files(first: 3) { nodes { path additions deletions } }
}"#;

fn choose<'a>(
    nodes: impl Iterator<Item = &'a Value>,
    key: &str,
    explicit: &Value,
) -> Option<&'a Value> {
    nodes
        .filter(|n| {
            n["number"].as_u64().is_some_and(|v| v > 0)
                && matches!(n["state"].as_str(), Some("OPEN" | "MERGED"))
                && n["title"]
                    .as_str()
                    .is_some_and(|title| n["number"] == *explicit || prefix(title, key).is_some())
        })
        .max_by_key(|n| {
            (
                n["number"] == *explicit,
                n["state"] == "OPEN",
                n["mergedAt"].as_str().or_else(|| n["updatedAt"].as_str()),
                n["number"].as_u64(),
            )
        })
}

fn brief(node: &Value, repo: &str) -> Value {
    let number = &node["number"];
    let commit = node["commits"]["nodes"]
        .as_array()
        .and_then(|list| list.last())
        .unwrap_or(&Value::Null);
    let discussion = &node["reviewThreads"];
    let threads = discussion["nodes"].as_array();
    let unresolved = threads.map(|rows| rows.iter().filter(|r| r["isResolved"] == false).count());
    let partial = threads.is_none_or(|rows| rows.iter().any(|r| !r["isResolved"].is_boolean()))
        || discussion["pageInfo"]["hasPreviousPage"] != false;
    let changed=node["files"]["nodes"].as_array().into_iter().flatten().take(3).filter_map(|file|{
        Some(json!({"path":file["path"].as_str()?.chars().take(512).collect::<String>(),"added":file["additions"].as_i64()?,"removed":file["deletions"].as_i64()?}))
    }).collect::<Vec<_>>();
    json!({"key":format!("{}#{number}",repo.to_ascii_lowercase()),"number":number,
        "title":node["title"].as_str().unwrap_or_default().chars().take(512).collect::<String>(),
        "state":node["state"],"draft":node["isDraft"]==true,"decision":node["reviewDecision"].as_str().unwrap_or_default(),
        "mergeable":node["mergeable"],"merge_state":node["mergeStateStatus"],"checks":commit["commit"]["statusCheckRollup"]["state"],
        "base":node["baseRefName"],"added":node["additions"],"removed":node["deletions"],"file_count":node["changedFiles"],
        "unresolved":unresolved,"unresolved_partial":partial,"changed":changed})
}

async fn query(repo: &str, batch: &[Value]) -> Result<Value> {
    let (owner, name) = repo.split_once('/').context("Missing repository")?;
    let mut fields = Vec::new();
    let mut exact = Vec::new();
    for (i, pair) in batch.iter().enumerate() {
        let key = pair[0].as_str().context("Missing story")?;
        ensure!(super::issue(key).as_deref() == Some(key), "Invalid key");
        fields.push(format!(r#"s{i}: search(query:"repo:{repo} is:pr in:title {key} sort:updated-desc", type:ISSUE, first:5) {{ nodes {{ ...EpicPull }} }}"#));
        if let Some(n) = pair[1].as_u64() {
            exact.push(format!("p{i}: pullRequest(number:{n}) {{ ...EpicPull }}"));
        }
    }
    if !exact.is_empty() {
        fields.push(format!(
            r#"exact: repository(owner:"{owner}", name:"{name}") {{ {} }}"#,
            exact.join(" ")
        ));
    }
    let query = format!(
        "query=query CollieEpicPulls {{ {} }} {FIELDS}",
        fields.join(" ")
    );
    let bytes = provider::read(
        "gh",
        &["api", "graphql", "--hostname", "github.com", "-f", &query],
        None,
        2 * 1024 * 1024,
        8,
        true,
    )
    .await?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub(super) async fn read(signature: &Value, prior: &Value) -> Result<(Value, Option<String>)> {
    let repo = signature[0]
        .as_str()
        .filter(|s| repository(s))
        .context("Invalid repository")?;
    let stories = signature[1].as_array().context("Missing stories")?;
    let mut found = json!({});
    for pair in stories {
        let key = pair[0].as_str().context("Missing key")?;
        if prior[key].get("requested") == Some(&pair[1]) {
            found[key] = prior[key].clone();
        }
    }
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut partial = false;
    for batch in stories.chunks(20) {
        let Ok(Ok(payload)) = timeout_at(deadline, query(repo, batch)).await else {
            partial = true;
            continue;
        };
        let data = &payload["data"];
        let errors = payload["errors"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        partial |= !errors.is_empty();
        for (i, pair) in batch.iter().enumerate() {
            let key = pair[0].as_str().unwrap();
            let number = &pair[1];
            let search = format!("s{i}");
            let direct = format!("p{i}");
            let Some(matches) = data[&search]["nodes"].as_array() else {
                partial = true;
                continue;
            };
            if errors.iter().any(|e| e["path"][0] == search) {
                continue;
            }
            let exact = number.as_u64().map(|_| &data["exact"][&direct]);
            let node = choose(matches.iter().chain(exact), key, number);
            if !number.is_null()
                && node.is_none_or(|n| n["number"] != *number)
                && errors.iter().any(|e| {
                    e["path"][0] == "exact" && (e["path"][1].is_null() || e["path"][1] == direct)
                })
            {
                continue;
            }
            found[key] = json!({"requested":number,"pull":node.map(|n|brief(n,repo))});
        }
    }
    Ok((
        found,
        partial.then(|| "Some GitHub PR evidence could not be refreshed".into()),
    ))
}
