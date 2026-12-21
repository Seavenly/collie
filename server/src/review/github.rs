//! Repository searches, activity and linked PRs share the same evidence rules.
mod activity;
mod bot;
mod search;

use super::{config::Settings, overview::labels};
use crate::{commands, provider};
use anyhow::{Context, Result};
pub(super) use search::read;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub(super) type Approvals = HashMap<(u64, String), Vec<String>>;

#[derive(Default)]
pub(super) struct Group {
    pub rows: Vec<Value>,
    pub warnings: Vec<String>,
    pub approvals: Approvals,
    pub coverage: Vec<String>,
}

async fn gh(args: &[&str], partial: bool) -> Result<Value> {
    let bytes = provider::read("gh", args, None, 2 * 1024 * 1024, 15, partial).await?;
    serde_json::from_slice(&bytes).context("GitHub returned invalid JSON.")
}

pub(super) async fn login() -> Result<String> {
    let raw = gh(&["api", "--hostname", "github.com", "user"], false)
        .await
        .context("Could not read the configured GitHub account. Check gh auth on the Rex host.")?;
    let name = text(&raw, "login").to_ascii_lowercase();
    let base = name.strip_suffix("[bot]").unwrap_or(&name);
    anyhow::ensure!(
        (1..=100).contains(&base.len())
            && base.as_bytes()[0].is_ascii_alphanumeric()
            && base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "GitHub returned an invalid login."
    );
    Ok(name)
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn nodes<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k]["nodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn human(person: &Value, settings: &Settings) -> bool {
    let name = text(person, "login").to_lowercase();
    !name.is_empty()
        && person["__typename"] != "Bot"
        && !name.ends_with("[bot]")
        && !settings.ignored.contains(&name)
}

fn signals(entry: &Value, settings: &Settings) -> Value {
    let check = nodes(entry, "head")
        .last()
        .and_then(|v| v["commit"]["statusCheckRollup"]["state"].as_str());
    let checks = match check {
        Some("ERROR" | "FAILURE") => Some("failing"),
        Some("PENDING" | "EXPECTED") => Some("running"),
        _ => None,
    };
    let reviews = &entry["latestOpinionatedReviews"];
    let approved = nodes(entry, "latestOpinionatedReviews")
        .iter()
        .any(|review| review["state"] == "APPROVED" && human(&review["author"], settings));
    let approval = (reviews.is_object()
        && (approved || reviews["pageInfo"]["hasPreviousPage"] != true))
        .then_some(approved);
    json!({"conflicts":entry["mergeable"]=="CONFLICTING","checks":checks,"human_approval":approval})
}

// GraphQL can return usable data for some aliases alongside a nonzero exit.
async fn batch(
    repo: &str,
    numbers: &[u64],
    operation: &str,
    fields: &str,
    since: Option<&str>,
) -> HashMap<u64, Value> {
    let mut result = HashMap::new();
    let Some((owner, name)) = repo.split_once('/') else {
        return result;
    };
    let owner = format!("owner={owner}");
    let name = format!("name={name}");
    let param = if since.is_some() {
        ", $since: DateTime!"
    } else {
        ""
    };
    let variable = since.map(|s| format!("since={s}"));
    for chunk in numbers.chunks(20) {
        let aliases = chunk
            .iter()
            .map(|n| format!("p{n}: pullRequest(number: {n}) {{ number updatedAt {fields} }}"))
            .collect::<Vec<_>>()
            .join(" ");
        let query = format!(
            "query=query {operation}($owner: String!, $name: String!{param}) {{
            repository(owner: $owner, name: $name) {{ nameWithOwner {aliases} }}
        }}"
        );
        let mut args = vec![
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "-f",
            &query,
            "-f",
            &owner,
            "-f",
            &name,
        ];
        if let Some(v) = variable.as_deref() {
            args.extend(["-f", v]);
        }
        let Ok(raw) = gh(&args, true).await else {
            continue;
        };
        if !text(&raw["data"]["repository"], "nameWithOwner").eq_ignore_ascii_case(repo) {
            continue;
        }
        for n in chunk {
            let pull = &raw["data"]["repository"][format!("p{n}")];
            if pull["number"] == *n {
                result.insert(*n, pull.clone());
            }
        }
    }
    result
}

pub(super) type Linked = BTreeMap<String, Value>;

pub(super) async fn linked(
    settings: &Settings,
    login: &str,
    keys: BTreeSet<String>,
    groups: &BTreeMap<String, Vec<Value>>,
    previous: &Linked,
    closed: &mut HashSet<String>,
) -> Linked {
    closed.retain(|key| keys.contains(key));
    let listed: HashSet<_> = groups.values().flatten().map(|v| text(v, "key")).collect();
    let mut wanted: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for key in keys
        .into_iter()
        .filter(|k| !listed.contains(k.as_str()) && !closed.contains(k))
        .filter(|k| commands::coordinate(k).as_ref() == Some(k))
        .take(60)
    {
        let (repo, n) = key.split_once('#').unwrap();
        wanted
            .entry(repo.into())
            .or_default()
            .push(n.parse().unwrap());
    }
    let mut rows = Linked::new();
    for (repo, mut numbers) in wanted {
        numbers.sort_unstable();
        let pulls = batch(
            &repo,
            &numbers,
            "CollieLinkedPulls",
            include_str!("github/linked.graphql"),
            None,
        )
        .await;
        for n in numbers {
            let key = format!("{repo}#{n}");
            let Some(pull) = pulls.get(&n) else {
                if let Some(last) = previous.get(&key) {
                    rows.insert(key, last.clone());
                }
                continue;
            };
            if matches!(text(pull, "state"), "CLOSED" | "MERGED") {
                closed.insert(key);
                continue;
            }
            if pull["state"] != "OPEN" {
                if let Some(last) = previous.get(&key) {
                    rows.insert(key, last.clone());
                }
                continue;
            }
            let name = text(&pull["author"], "login");
            let mut row = json!({
                "key":key, "repository":repo, "number":n,
                "title":text(pull,"title"), "author":name, "draft":pull["isDraft"]==true,
                "updated":text(pull,"updatedAt"), "decision":text(pull,"reviewDecision"),
                "lane":if name.eq_ignore_ascii_case(login){"mine"}else{"team"},
                "reasons":["Linked to a task"],"signals":signals(pull,settings),
            });
            row.as_object_mut()
                .unwrap()
                .append(labels(&pull["labels"]["nodes"]).as_object_mut().unwrap());
            rows.insert(key, row);
        }
    }
    rows
}
