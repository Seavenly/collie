//! Bounded GitHub detail reads. A newer refresh wins even when an older
//! request is still waiting for a page of thread replies.
mod discussion;
mod pages;
use crate::{Service, commands, provider, snapshot};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

struct Entry {
    key: String,
    started: Instant,
    data: Value,
}
pub(crate) struct Cache {
    entries: Mutex<VecDeque<Entry>>,
    slots: Semaphore,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            entries: Default::default(),
            slots: Semaphore::new(3),
        }
    }
}

impl Cache {
    fn cached(&self, key: &str, started: Instant) -> Option<Value> {
        let mut entries = self.entries.lock().unwrap();
        let index = entries.iter().position(|e| {
            e.key == key && started.saturating_duration_since(e.started) < Duration::from_secs(120)
        })?;
        let entry = entries.remove(index)?;
        let data = entry.data.clone();
        entries.push_back(entry);
        Some(data)
    }

    fn store(&self, key: String, started: Instant, data: Value) -> Value {
        let mut entries = self.entries.lock().unwrap();
        if let Some(index) = entries.iter().position(|e| e.key == key) {
            if entries[index].started > started {
                return entries[index].data.clone();
            }
            entries.remove(index);
        }
        entries.push_back(Entry {
            key,
            started,
            data: data.clone(),
        });
        if entries.len() > 128 {
            entries.pop_front();
        }
        data
    }

    pub(crate) async fn read(&self, query: &str, refresh: bool) -> Result<Value> {
        let key = percent_encoding::percent_decode_str(query).decode_utf8_lossy();
        let key = commands::coordinate(&key)
            .filter(|_| !key.starts_with("https:"))
            .context("Enter a pull request as owner/repository#number.")?;
        let started = Instant::now();
        if !refresh && let Some(value) = self.cached(&key, started) {
            return Ok(value);
        }
        let _slot = self
            .slots
            .try_acquire()
            .context("GitHub details are busy. Try again shortly.")?;
        let (repo, n) = key.split_once('#').unwrap();
        let (facts, discussion) = tokio::join!(facts(repo, n), discussion::read(repo, n));
        let mut data =
            facts.with_context(|| format!("Could not read GitHub details for {key}."))?;
        match discussion {
            Ok(d) => data["discussion"] = d,
            Err(_) => {
                data["discussion_error"] = json!("Could not read the GitHub review discussion.")
            }
        }
        Ok(self.store(key, started, data))
    }
}

pub(crate) async fn get(service: &Service, request: Request) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let uri = request.uri();
    Ok(
        match service
            .overviews
            .read(
                uri.query().unwrap_or_default(),
                uri.path().ends_with("/refresh"),
            )
            .await
        {
            Ok(value) => Json(value).into_response(),
            Err(error) => snapshot::error(StatusCode::CONFLICT, &error.to_string()),
        },
    )
}

async fn gh(args: &[&str], seconds: u64) -> Result<Value> {
    let bytes = provider::read("gh", args, None, 2 * 1024 * 1024, seconds, false).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

fn checks(raw: &Value) -> Value {
    let mut verdicts = BTreeMap::new();
    for check in raw.as_array().into_iter().flatten() {
        let name = ["name", "context"]
            .into_iter()
            .map(|key| text(check, key))
            .find(|v| !v.is_empty())
            .unwrap_or("Unnamed check");
        let status = text(check, "status");
        let verdict = ["conclusion", "state", "status"]
            .into_iter()
            .map(|key| text(check, key))
            .find(|v| !v.is_empty())
            .unwrap_or_default()
            .to_ascii_uppercase();
        let rank = if !status.is_empty() && status != "COMPLETED"
            || matches!(
                verdict.as_str(),
                "PENDING" | "EXPECTED" | "QUEUED" | "IN_PROGRESS"
            ) {
            1
        } else if matches!(verdict.as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED") {
            0
        } else if verdict.is_empty() {
            continue;
        } else {
            2
        };
        verdicts
            .entry(name)
            .and_modify(|v: &mut u8| *v = (*v).max(rank))
            .or_insert(rank);
    }
    let count = |rank: u8| verdicts.values().filter(|v| **v == rank).count();
    let failures: Vec<_> = verdicts
        .iter()
        .filter(|(_, v)| **v == 2)
        .take(4)
        .map(|(name, _)| name)
        .collect();
    json!({"passing":count(0),"pending":count(1),"failed":count(2),"failures":failures})
}

pub(crate) fn labels(raw: &Value) -> Value {
    let mut names = vec![];
    let mut colors = serde_json::Map::new();
    for item in raw.as_array().into_iter().flatten().take(32) {
        let name = text(item, "name");
        if name.trim().is_empty() {
            continue;
        }
        let color = text(item, "color");
        let color = if color.len() == 6 && color.bytes().all(|b| b.is_ascii_hexdigit()) {
            color.to_ascii_lowercase()
        } else {
            "ededed".into()
        };
        if colors.insert(name.into(), json!(color)).is_none() {
            names.push(name);
        }
    }
    json!({"labels":names,"label_colors":colors})
}

fn description(mut body: &str) -> String {
    let mut value = String::new();
    while let Some((prefix, rest)) = body.split_once("<!--") {
        value.push_str(prefix);
        body = rest.split_once("-->").map_or("", |(_, tail)| tail);
    }
    value.push_str(body);
    value.trim().chars().take(65536).collect()
}

async fn facts(repo: &str, n: &str) -> Result<Value> {
    const FIELDS: &str = concat!(
        "number,title,author,isDraft,state,reviewDecision,mergeable,headRefName,baseRefName,",
        "additions,deletions,changedFiles,statusCheckRollup,body,labels"
    );
    let raw = gh(&["pr", "view", n, "--repo", repo, "--json", FIELDS], 15).await?;
    ensure!(
        raw["number"].as_u64() == Some(n.parse()?)
            && ["title", "baseRefName", "headRefName", "state"]
                .iter()
                .all(|k| raw[k].is_string())
            && raw["isDraft"].is_boolean()
            && ["additions", "deletions", "changedFiles"]
                .iter()
                .all(|k| raw[k].is_u64()),
        "Invalid pull request."
    );
    for key in ["statusCheckRollup", "labels"] {
        ensure!(
            raw[key].is_null()
                || raw[key]
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_object)),
            "Invalid pull request list."
        );
    }
    let description = description(text(&raw, "body"));
    let mut data = json!({
        "key": format!("{repo}#{n}"),
        "title": raw["title"],
        "author": text(&raw["author"], "login"),
        "base": raw["baseRefName"],
        "head": raw["headRefName"],
        "draft": raw["isDraft"],
        "state": raw["state"],
        "decision": text(&raw, "reviewDecision"),
        "mergeable": text(&raw, "mergeable"),
        "added": raw["additions"],
        "removed": raw["deletions"],
        "files": raw["changedFiles"],
        "checks": checks(&raw["statusCheckRollup"]),
        "excerpt": description.chars().take(1200).collect::<String>(),
        "description": description,
    });
    data.as_object_mut()
        .unwrap()
        .append(labels(&raw["labels"]).as_object_mut().unwrap());
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_results_replace_cached_data_and_reads_do_not_extend_expiry() {
        let cache = Cache::default();
        let now = Instant::now();
        let started = now + Duration::from_secs(1);
        cache.store("a".into(), started, json!(2));
        assert_eq!(cache.store("a".into(), now, json!(1)), json!(2));
        assert_eq!(
            cache.cached("a", started + Duration::from_secs(119)),
            Some(json!(2))
        );
        assert_eq!(cache.cached("a", started + Duration::from_secs(120)), None);
        for i in 0..128 {
            cache.store(i.to_string(), started, json!(i));
        }
        assert_eq!(cache.cached("a", started), None);
    }
}
