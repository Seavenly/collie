//! Cursor-bounded activity queries. Preserve prior evidence if a later page
//! fails instead of turning incomplete coverage into a read receipt.
use super::{gh, nodes, signals, text};
use crate::review::{config::Settings, overview::labels};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::time::timeout;

fn author(item: &Value) -> String {
    text(&item["author"], "login").to_lowercase()
}

fn events(entry: &Value) -> Vec<(String, &str)> {
    let mut result = vec![];
    for (key, at) in [("reviews", "submittedAt"), ("comments", "createdAt")] {
        result.extend(nodes(entry, key).iter().map(|v| (author(v), text(v, at))));
    }
    for thread in nodes(entry, "reviewThreads") {
        result.extend(
            nodes(thread, "comments")
                .iter()
                .map(|v| (author(v), text(v, "createdAt"))),
        );
    }
    result
}

fn feedback<'a>(
    events: &[(String, &'a str)],
    login: &str,
    settings: &Settings,
    after: &str,
) -> Vec<&'a str> {
    events
        .iter()
        .filter_map(|(name, at)| {
            (*at > after
                && !name.is_empty()
                && name != login
                && !settings.ignored.contains(name)
                && !name.ends_with("[bot]"))
            .then_some(*at)
        })
        .collect()
}

async fn search(repo: &str, login: &str, filter: &str) -> Result<(Vec<Value>, Option<String>)> {
    let search = format!("search=repo:{repo} is:pr is:open {filter} sort:updated-desc");
    let query = format!("query={}", include_str!("activity.graphql"));
    let viewer = format!("viewer={login}");
    let mut entries = vec![];
    let mut used = HashSet::new();
    let mut cursor = None;
    let mut page = 0;
    let result = timeout(Duration::from_secs(15), async {
        while page < 3 {
            let mut args = vec![
                "api",
                "graphql",
                "--hostname",
                "github.com",
                "-f",
                &query,
                "-f",
                &search,
                "-f",
                &viewer,
                "-F",
                "pageSize=50",
            ];
            if let Some(c) = cursor.as_deref() {
                args.extend(["-f", c]);
            }
            let raw = gh(&args, false).await?;
            ensure!(
                !raw["errors"].as_array().is_some_and(|e| !e.is_empty()),
                "GitHub returned incomplete review activity."
            );
            let connection = &raw["data"]["search"];
            let info = &connection["pageInfo"];
            let more = info["hasNextPage"]
                .as_bool()
                .context("GitHub omitted the pagination status.")?;
            let rows = connection["nodes"]
                .as_array()
                .filter(|rows| rows.iter().all(Value::is_object))
                .context("Provider returned an invalid list.")?;
            entries.extend_from_slice(rows);
            if !more {
                return Ok(None);
            }
            let next = text(info, "endCursor");
            ensure!(
                !next.is_empty() && used.insert(next.to_string()),
                "GitHub returned an invalid pagination cursor."
            );
            cursor = Some(format!("cursor={next}"));
            page += 1;
        }
        Ok(Some(format!("fetched the newest {}.", entries.len())))
    })
    .await
    .context("Search budget reached.")
    .and_then(|r| r);
    match result {
        Ok(warning) => Ok((entries, warning)),
        Err(_) if page > 0 || !entries.is_empty() => Ok((
            entries,
            Some("GitHub could not complete pagination.".into()),
        )),
        Err(e) => Err(e),
    }
}

pub(super) async fn rereviews(
    repo: &str,
    login: &str,
    settings: &Settings,
    seen: &mut HashSet<u64>,
) -> Result<(Vec<Value>, Option<String>)> {
    let (entries, warning) =
        search(repo, login, &format!("reviewed-by:{login} draft:false")).await?;
    let mut rows = vec![];
    for entry in entries {
        let Some(n @ 1..=9_999_999_999) = entry["number"].as_u64() else {
            continue;
        };
        let name = author(&entry);
        if !seen.insert(n)
            || entry["isDraft"] == true
            || entry["reviewDecision"] == "APPROVED"
            || name == login
        {
            continue;
        }
        ensure!(
            entry["viewerReview"].is_object(),
            "GitHub did not return your latest review."
        );
        let last = nodes(&entry, "viewerReview")
            .iter()
            .filter(|v| author(v) == login)
            .map(|v| text(v, "submittedAt"))
            .max()
            .unwrap_or_default();
        if last.is_empty()
            || (!nodes(&entry, "commits")
                .iter()
                .any(|v| text(&v["commit"], "committedDate") > last)
                && feedback(&events(&entry), login, settings, last).is_empty())
        {
            continue;
        }
        let mut row = json!({
            "key": format!("{repo}#{n}"), "repository": repo, "number": n,
            "title": entry["title"].as_str().context("Missing title")?, "author": name,
            "draft": false, "updated": entry["updatedAt"].as_str().context("Missing update time")?,
            "decision": text(&entry,"reviewDecision"), "lane": "team",
            "reasons": ["New activity since your review"], "rereview": true,
            "signals": signals(&entry,settings),
        });
        row.as_object_mut()
            .unwrap()
            .append(labels(&entry["labels"]["nodes"]).as_object_mut().unwrap());
        rows.push(row);
    }
    Ok((rows, warning))
}

pub(super) async fn mine(
    repo: &str,
    login: &str,
    settings: &Settings,
) -> Result<(HashMap<u64, Value>, Option<String>)> {
    let (entries, warning) = search(repo, login, &format!("author:{login}")).await?;
    let mut rows = HashMap::new();
    for entry in entries {
        let Some(n) = entry["number"].as_u64() else {
            continue;
        };
        if author(&entry) != login {
            continue;
        }
        let notes = events(&entry);
        let mut last = notes
            .iter()
            .filter(|(name, _)| name == login)
            .map(|(_, time)| *time)
            .max()
            .unwrap_or_default();
        for item in nodes(&entry, "commits") {
            let commit = &item["commit"];
            if text(&commit["author"]["user"], "login").eq_ignore_ascii_case(login) {
                last = last.max(text(commit, "committedDate"));
            }
        }
        rows.insert(n,json!({"feedback_times":feedback(&notes,login,settings,last),"signals":signals(&entry,settings)}));
    }
    Ok((rows, warning))
}
