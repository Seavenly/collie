use super::{Approvals, Group, Settings, activity, bot, gh, labels, signals, text};
use crate::commands;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};

const LIMIT: usize = 150;
const FIELDS: &str = concat!(
    "number,title,author,isDraft,updatedAt,reviewDecision,reviewRequests,assignees,labels,mergeable,",
    "headRefName,headRepository,headRepositoryOwner"
);

#[derive(Default)]
struct Searches {
    entries: Vec<Value>,
    positions: HashMap<u64, usize>,
    limits: HashMap<String, String>,
    coverage: Vec<String>,
}

impl Searches {
    async fn load(&mut self, repo: &str, filter: &str, category: &str) -> Result<()> {
        let raw = gh(
            &[
                "pr",
                "list",
                "--repo",
                repo,
                "--state",
                "open",
                "--limit",
                &(LIMIT + 1).to_string(),
                "--search",
                &format!("{filter} sort:updated-desc"),
                "--json",
                FIELDS,
            ],
            false,
        )
        .await?;
        let rows = raw
            .as_array()
            .filter(|a| a.iter().all(Value::is_object))
            .context("Provider returned an invalid list.")?;
        if rows.len() > LIMIT {
            self.limits.insert(
                category.into(),
                rows[LIMIT - 1]["updatedAt"]
                    .as_str()
                    .context("Missing update time")?
                    .into(),
            );
            self.coverage
                .push(format!("{repo} · {category}: fetched the newest {LIMIT}."));
        }
        for entry in rows.iter().take(LIMIT) {
            let n = entry["number"]
                .as_u64()
                .filter(|n| (1..10_000_000_000).contains(n))
                .context("GitHub returned an invalid pull request number.")?;
            let updated = entry["updatedAt"].as_str().context("Missing update time")?;
            if let Some(&index) = self.positions.get(&n) {
                if text(&self.entries[index], "updatedAt") <= updated {
                    self.entries[index] = entry.clone();
                }
            } else {
                self.positions.insert(n, self.entries.len());
                self.entries.push(entry.clone());
            }
        }
        Ok(())
    }

    fn retain(&self, row: &Value) -> bool {
        let covered = |category: &str| {
            self.limits
                .get(category)
                .is_some_and(|at| text(row, "updated") <= at.as_str())
        };
        if row["lane"] == "mine" {
            covered("Your pull requests")
        } else if row["decision"] == "APPROVED" {
            covered("Bot approvals")
        } else {
            row["reasons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .any(covered)
        }
    }
}

fn head(entry: &Value) -> Option<Value> {
    let branch = entry["headRefName"]
        .as_str()
        .filter(|s| (1..=1024).contains(&s.chars().count()))?;
    let repo = &entry["headRepository"];
    let mut name = text(repo, "nameWithOwner").to_owned();
    if name.is_empty() {
        name = format!(
            "{}/{}",
            text(&entry["headRepositoryOwner"], "login"),
            text(repo, "name")
        );
    }
    let coordinate = commands::coordinate(&format!("{name}#1"))?;
    let repository = coordinate.strip_suffix("#1")?;
    if !name.eq_ignore_ascii_case(repository) {
        return None;
    }
    Some(json!({"repository":repository,"branch":branch}))
}

fn candidate(
    entry: &Value,
    repo: &str,
    login: &str,
    teams: &[&str],
    settings: &Settings,
) -> Result<Option<Value>> {
    let org = repo.split_once('/').unwrap().0;
    let n = &entry["number"];
    let name = text(&entry["author"], "login");
    let mine = name.eq_ignore_ascii_case(login);
    let draft = entry["isDraft"].as_bool().context("Missing draft state")?;
    let mut reasons = vec![];
    for (field, reason) in [
        ("assignees", "Assigned to you"),
        ("reviewRequests", "Review requested"),
    ] {
        let people = entry[field].as_array().context("Missing reviewers")?;
        if people
            .iter()
            .any(|person| text(person, "login").eq_ignore_ascii_case(login))
        {
            reasons.push(reason.into());
        }
    }
    let mut requests = BTreeSet::new();
    for person in entry["reviewRequests"].as_array().unwrap() {
        let mut slug = text(person, "slug").to_ascii_lowercase();
        if !slug.contains('/') {
            slug = format!("{org}/{slug}");
        }
        if teams.contains(&slug.as_str()) {
            requests.insert(format!("Team request · {slug}"));
        }
    }
    reasons.extend(requests);
    if !mine && (draft || reasons.is_empty()) {
        return Ok(None);
    }
    let mut row = json!({
        "key":format!("{repo}#{n}"), "repository":repo, "number":n,
        "title":entry["title"].as_str().context("Missing title")?, "author":name,
        "draft":draft, "updated":entry["updatedAt"], "decision":text(entry,"reviewDecision"),
        "lane":if mine{"mine"}else{"team"}, "reasons":reasons, "signals":signals(entry,settings),
    });
    row.as_object_mut()
        .unwrap()
        .append(labels(&entry["labels"]).as_object_mut().unwrap());
    if mine && let Some(identity) = head(entry) {
        row["authoring_head"] = identity;
    }
    Ok(Some(row))
}

pub(in crate::review) async fn read(
    repo: &str,
    login: &str,
    settings: &Settings,
    previous: &[Value],
    approvals: &Approvals,
) -> Result<Group> {
    let org = repo.split_once('/').context("Invalid repository")?.0;
    let teams: Vec<_> = settings
        .teams
        .iter()
        .map(String::as_str)
        .filter(|t| t.split('/').next() == Some(org))
        .collect();
    let gate = settings
        .gate
        .as_ref()
        .filter(|gate| gate.repositories.iter().any(|v| v == repo));
    let mut searches = Searches::default();
    let mut result = Group::default();
    for (filter, category) in [
        (format!("author:{login}"), "Your pull requests"),
        (format!("assignee:{login} draft:false"), "Assigned to you"),
        (
            format!("review-requested:{login} draft:false"),
            "Review requested",
        ),
    ] {
        searches.load(repo, &filter, category).await?;
    }
    for team in &teams {
        searches
            .load(
                repo,
                &format!("team-review-requested:{team} draft:false"),
                &format!("Team request · {team}"),
            )
            .await?;
    }
    if let Some(gate) = gate
        && !gate.review.is_empty()
    {
        let labels = gate
            .review
            .iter()
            .map(serde_json::to_string)
            .collect::<serde_json::Result<Vec<_>>>()?
            .join(",");
        if searches
            .load(
                repo,
                &format!("review:approved label:{labels} draft:false"),
                "Bot approvals",
            )
            .await
            .is_err()
        {
            result.warnings.push(format!(
                "{repo} · Could not find approved PRs with review bot labels."
            ));
        }
    }
    result.coverage = std::mem::take(&mut searches.coverage);
    let mut seen = HashSet::new();
    let mut approved = vec![];
    for entry in &searches.entries {
        let n = entry["number"].as_u64().unwrap();
        if entry["reviewDecision"] == "APPROVED" {
            seen.insert(n);
        }
        if let Some(row) = candidate(entry, repo, login, &teams, settings)? {
            if row["lane"] == "mine" || row["decision"] != "APPROVED" {
                seen.insert(n);
                result.rows.push(row);
            } else if gate.is_some_and(|gate| bot::review(&row, gate)) {
                approved.push(row);
            }
        }
    }
    // A malformed page invalidates the whole re-review search. Only
    // displace cached rows for PRs from a successfully decoded result.
    let mut examined = seen.clone();
    let incomplete = match activity::rereviews(repo, login, settings, &mut examined).await {
        Ok((rows, warning)) => {
            seen = examined;
            result.rows.extend(rows);
            result.coverage.extend(
                warning
                    .as_ref()
                    .map(|w| format!("{repo} · Re-reviews: {w}")),
            );
            warning.is_some()
        }
        Err(e) => {
            result
                .warnings
                .push(format!("{repo} · Could not check re-reviews. {e}"));
            true
        }
    };
    if incomplete {
        result.rows.extend(
            previous
                .iter()
                .filter(|row| {
                    row["rereview"] == true
                        && row["number"].as_u64().is_some_and(|n| !seen.contains(&n))
                })
                .cloned(),
        );
    }
    if let Some(gate) = gate {
        result
            .warnings
            .extend(bot::apply(repo, gate, &mut result.rows, previous).await);
        let (cache, warning) =
            bot::approvals(repo, settings, &mut result.rows, approved, approvals).await;
        result.approvals = cache;
        result.warnings.extend(warning);
    }
    let present: HashSet<_> = searches
        .positions
        .keys()
        .copied()
        .chain(result.rows.iter().filter_map(|r| r["number"].as_u64()))
        .collect();
    result.rows.extend(
        previous
            .iter()
            .filter(|r| {
                r["number"].as_u64().is_some_and(|n| !present.contains(&n)) && searches.retain(r)
            })
            .cloned(),
    );
    if result.rows.iter().any(|row| row["lane"] == "mine") {
        let (mut activity, partial) = match activity::mine(repo, login, settings).await {
            Ok((rows, warning)) => {
                result
                    .coverage
                    .extend(warning.as_ref().map(|w| format!("{repo} · Feedback: {w}")));
                (rows, warning.is_some())
            }
            Err(e) => {
                result
                    .warnings
                    .push(format!("{repo} · Could not check feedback. {e}"));
                (HashMap::new(), true)
            }
        };
        if partial {
            for old in previous
                .iter()
                .filter(|v| v["lane"] == "mine" && v["feedback_times"].is_array())
            {
                if let Some(n) = old["number"].as_u64() {
                    activity
                        .entry(n)
                        .or_insert_with(|| json!({"feedback_times":old["feedback_times"]}));
                }
            }
        }
        for row in result.rows.iter_mut().filter(|r| r["lane"] == "mine") {
            if let Some(n) = row["number"].as_u64()
                && let Some(data) = activity.get_mut(&n)
            {
                row.as_object_mut()
                    .unwrap()
                    .append(data.as_object_mut().unwrap());
            }
        }
    }
    Ok(result)
}
