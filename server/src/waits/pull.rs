//! Evaluate a complete GitHub response against the baseline stored when the
//! user parked the terminal. Partial review pages cannot establish approval.
use crate::{commands, provider};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const FIELDS: &str = r#"
    title state merged reviewDecision updatedAt
    reviews { totalCount }
    comments { totalCount }
    latestOpinionatedReviews(first: 100) {
      pageInfo { hasNextPage }
      nodes { id state submittedAt author { __typename login } }
    }
    commits(last: 1) { nodes { commit {
      oid statusCheckRollup { state }
    } } }
"#;

pub struct Pull {
    pub title: String,
    pub state: String,
    approved: Vec<String>,
    requested: Vec<(String, String, String)>,
    pub baseline: Value,
}

pub type Event = (String, &'static str);

impl Pull {
    pub fn parse(data: &Value, ignored: &HashSet<String>) -> Option<Self> {
        let state = if data["merged"].as_bool()? {
            "MERGED"
        } else {
            data["state"].as_str()?
        };
        if !matches!(state, "OPEN" | "CLOSED" | "MERGED") {
            return None;
        }
        let reviews = &data["latestOpinionatedReviews"];
        if reviews["pageInfo"]["hasNextPage"] != false {
            return None;
        }
        let mut approved = Vec::new();
        let mut requested = Vec::new();
        for row in reviews["nodes"].as_array()? {
            let author = &row["author"];
            let login = author["login"].as_str().unwrap_or_default();
            match row["state"].as_str()? {
                "CHANGES_REQUESTED" => requested.push((
                    row["submittedAt"].as_str().unwrap_or_default().to_owned(),
                    row["id"].as_str()?.to_owned(),
                    login.to_owned(),
                )),
                "APPROVED"
                    if !login.is_empty()
                        && author["__typename"] != "Bot"
                        && !login.to_lowercase().ends_with("[bot]")
                        && !ignored.contains(&login.to_lowercase()) =>
                {
                    approved.push(login.to_owned());
                }
                _ => (),
            }
        }
        let decision = data.get("reviewDecision")?;
        if decision != "APPROVED" && (!decision.is_null() || !requested.is_empty()) {
            approved.clear();
        }
        approved.sort_by_cached_key(|login| (login.to_lowercase(), login.to_owned()));
        approved.dedup();
        requested.sort();
        let commit = match data["commits"]["nodes"].as_array()?.last() {
            Some(last) => last.get("commit")?,
            None => &Value::Null,
        };
        let checks = &commit["statusCheckRollup"]["state"];
        let head = commit["oid"].as_str().unwrap_or_default();
        let fingerprint = json!([
            state,
            decision,
            checks,
            head,
            data["reviews"]["totalCount"].as_i64()?,
            data["comments"]["totalCount"].as_i64()?,
            data["updatedAt"].as_str()?
        ]);
        let baseline = json!({"fingerprint":fingerprint,"checks":checks,"head":head,
            "requested_at":requested.last().map(|r|r.0.as_str()).unwrap_or_default(),
            "request_ids":requested.iter().map(|r|&r.1).collect::<Vec<_>>()});
        Some(Self {
            title: data["title"].as_str()?.into(),
            state: state.into(),
            approved,
            requested,
            baseline,
        })
    }

    pub fn event(&self, key: &str, condition: &str, previous: Option<&Value>) -> Option<Event> {
        let label = format!("PR #{}", key.rsplit_once('#')?.1);
        if self.state == "MERGED" {
            return Some(if condition != "approval" {
                (format!("{label} merged"), "success")
            } else if self.approved.is_empty() {
                (
                    format!("{label} merged without a human approval"),
                    "warning",
                )
            } else {
                (format!("{label} was approved and merged"), "success")
            });
        }
        if self.state == "CLOSED" {
            let suffix = if condition == "merge" {
                " without merging"
            } else {
                ""
            };
            return Some((format!("{label} was closed{suffix}"), "warning"));
        }
        let old = previous?;
        let checks = &self.baseline["checks"];
        let failed = |v: &Value| matches!(v.as_str(), Some("FAILURE" | "ERROR"));
        if condition == "approval" {
            if !self.approved.is_empty() {
                let names = match self.approved.as_slice() {
                    [first, second, others @ ..] if !others.is_empty() => {
                        format!("{first}, {second} and {} others", others.len())
                    }
                    names => names.join(" and "),
                };
                return Some((format!("{label} approved by {names}"), "success"));
            }
            for (at, id, login) in self.requested.iter().rev() {
                if at.as_str() >= old["requested_at"].as_str()?
                    && !old["request_ids"].as_array()?.iter().any(|v| v == id)
                {
                    let body = if login.is_empty() {
                        format!("Changes requested on {label}")
                    } else {
                        format!("{login} requested changes on {label}")
                    };
                    return Some((body, "warning"));
                }
            }
            if failed(checks) && (!failed(&old["checks"]) || old["head"] != self.baseline["head"]) {
                return Some((format!("{label}: checks failed"), "warning"));
            }
        }
        if condition == "change" && old["fingerprint"] != self.baseline["fingerprint"] {
            if old["checks"] != *checks {
                if failed(checks) {
                    return Some((format!("{label}: checks failed"), "warning"));
                }
                if checks == "SUCCESS" {
                    return Some((format!("{label}: checks passed"), "success"));
                }
            }
            return Some((format!("{label} changed"), "info"));
        }
        None
    }
}

pub async fn fetch(keys: &[String], ignored: &HashSet<String>) -> Result<HashMap<String, Pull>> {
    let mut query = "query CollieWatchedPulls { ".to_owned();
    for (i, key) in keys.iter().enumerate() {
        let key = commands::coordinate(key).context("Invalid watched PR")?;
        let (repo, number) = key.split_once('#').unwrap();
        let (owner, name) = repo.split_once('/').unwrap();
        query.push_str(&format!(r#"p{i}: repository(owner: "{owner}", name: "{name}") {{ pullRequest(number: {number}) {{ {FIELDS} }} }} "#));
    }
    query.push('}');
    let bytes = provider::read(
        "gh",
        &["api", "graphql", "-f", &format!("query={query}")],
        None,
        2 * 1024 * 1024,
        15,
        true,
    )
    .await?;
    let raw: Value = serde_json::from_slice(&bytes)?;
    ensure!(raw["data"].is_object(), "Missing GitHub data");
    Ok(keys
        .iter()
        .enumerate()
        .filter_map(|(i, key)| {
            let item = &raw["data"][format!("p{i}")]["pullRequest"];
            Some((key.clone(), Pull::parse(item, ignored)?))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Value {
        json!({"state":"OPEN","merged":false,"reviewDecision":null,"title":"Example","updatedAt":"2026-01-10T12:00:00Z",
            "reviews":{"totalCount":1},"comments":{"totalCount":0},
            "latestOpinionatedReviews":{"pageInfo":{"hasNextPage":false},"nodes":[
                {"id":"first","state":"CHANGES_REQUESTED","submittedAt":"2026-01-10T10:00:00Z","author":{"login":"peer"}}]},
            "commits":{"nodes":[{"commit":{"oid":"head","statusCheckRollup":{"state":"FAILURE"}}}]}})
    }

    #[test]
    fn approval_requires_new_information_and_complete_reviews() {
        let ignored = HashSet::from(["team-bot".to_owned()]);
        let parse = |data: &Value| Pull::parse(data, &ignored).unwrap();
        let original = example();
        let old = parse(&original);
        let event = |data: &Value| parse(data).event("org/repo#1", "approval", Some(&old.baseline));
        assert_eq!(event(&original), None);
        let mut raw = original.clone();
        raw["commits"]["nodes"][0]["commit"]["oid"] = "pushed".into();
        assert_eq!(
            event(&raw),
            Some(("PR #1: checks failed".into(), "warning"))
        );
        let mut raw = original.clone();
        raw["latestOpinionatedReviews"]["nodes"][0]["id"] = "second".into();
        assert_eq!(
            event(&raw),
            Some(("peer requested changes on PR #1".into(), "warning"))
        );
        raw["latestOpinionatedReviews"]["nodes"][0]["submittedAt"] = "2026-01-10T09:00:00Z".into();
        assert_eq!(event(&raw), None);
        raw["latestOpinionatedReviews"]["nodes"][0]["state"] = "APPROVED".into();
        for name in ["ci[bot]", "TEAM-BOT", ""] {
            raw["latestOpinionatedReviews"]["nodes"][0]["author"]["login"] = name.into();
            assert_eq!(event(&raw), None);
        }
        raw["latestOpinionatedReviews"]["nodes"][0]["author"]["login"] = "alex".into();
        assert_eq!(parse(&raw).event("org/repo#1", "approval", None), None);
        assert_eq!(
            event(&raw),
            Some(("PR #1 approved by alex".into(), "success"))
        );
        raw["latestOpinionatedReviews"]["nodes"][0]["author"]["__typename"] = "Bot".into();
        assert_eq!(event(&raw), None);
        raw["merged"] = true.into();
        assert_eq!(
            event(&raw),
            Some(("PR #1 merged without a human approval".into(), "warning"))
        );
        raw["latestOpinionatedReviews"]["pageInfo"]["hasNextPage"] = true.into();
        assert!(Pull::parse(&raw, &ignored).is_none());
    }
}
