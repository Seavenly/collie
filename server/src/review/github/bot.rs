//! Only defer a requested human review when the configured gate has
//! unambiguous evidence for this exact version of the PR.
use super::{Approvals, batch, text};
use crate::review::config::{Gate, Settings};
use caseless::Caseless;
use jiff::Timestamp;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn fold(value: &str) -> String {
    value.chars().default_case_fold().collect()
}

fn warnings(repo: &str, subject: &str, missing: Vec<u64>) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    let names = missing
        .iter()
        .take(5)
        .map(|n| format!("#{n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let suffix = if missing.len() > 5 {
        format!(" and {} more", missing.len() - 5)
    } else {
        String::new()
    };
    Some(format!(
        "{repo} · Could not check review bot {subject} for {names}{suffix}."
    ))
}

fn approval(pull: &Value, updated: &str, settings: &Settings) -> Option<Vec<String>> {
    let data = &pull["latestOpinionatedReviews"];
    if pull["updatedAt"] != updated || data["pageInfo"]["hasPreviousPage"] != false {
        return None;
    }
    let mut bots = BTreeSet::new();
    for review in data["nodes"].as_array()? {
        if review["state"].as_str()? != "APPROVED" {
            continue;
        }
        let person = &review["author"];
        let name = text(person, "login");
        if name.is_empty() || super::human(person, settings) {
            return Some(vec![]);
        }
        bots.insert(name.to_string());
    }
    let mut result: Vec<_> = bots.into_iter().collect();
    result.sort_by_cached_key(|s| fold(s));
    Some(result)
}

pub(super) async fn approvals(
    repo: &str,
    settings: &Settings,
    rows: &mut Vec<Value>,
    candidates: Vec<Value>,
    previous: &Approvals,
) -> (Approvals, Option<String>) {
    let mut needed = vec![];
    for row in &candidates {
        let n = row["number"].as_u64().unwrap();
        if !previous.contains_key(&(n, text(row, "updated").to_owned())) {
            needed.push(n);
        }
    }
    needed.sort_unstable();
    let pulls=batch(repo,&needed,"CollieBotApprovals",
        "latestOpinionatedReviews(last: 100) { pageInfo { hasPreviousPage } nodes { state author { __typename login } } }",None).await;
    let mut known = Approvals::new();
    let mut missing = vec![];
    for mut row in candidates {
        let n = row["number"].as_u64().unwrap();
        let key = (n, text(&row, "updated").to_owned());
        let Some(bots) = previous
            .get(&key)
            .cloned()
            .or_else(|| approval(pulls.get(&n)?, &key.1, settings))
        else {
            missing.push(n);
            continue;
        };
        if !bots.is_empty() {
            row["signals"]["human_approval"] = json!(false);
            row["bot_note"] = json!(format!(
                "Approved by {} alone. A human review is still requested.",
                bots.join(", ")
            ));
            rows.push(row);
        }
        known.insert(key, bots);
    }
    (known, warnings(repo, "approvals", missing))
}

fn start(pull: &Value, updated: &str, gate: &Gate, cutoff: i64) -> Option<i64> {
    if pull["updatedAt"] != updated || pull["state"] != "OPEN" || pull["isDraft"] != false {
        return None;
    }
    let instant = |v: &Value| {
        Some(
            text(v, "createdAt")
                .parse::<Timestamp>()
                .ok()?
                .as_second()
                .max(0),
        )
    };
    let mut latest = instant(pull)?;
    let timeline = &pull["timelineItems"];
    let more = timeline["pageInfo"]["hasPreviousPage"].as_bool()?;
    for event in timeline["nodes"].as_array()? {
        match text(event, "__typename") {
            "UnlabeledEvent" => {
                let label = fold(event["label"]["name"].as_str()?);
                if ![&gate.review, &gate.approval, &gate.other]
                    .iter()
                    .any(|set| set.contains(&label))
                {
                    continue;
                }
            }
            "ReadyForReviewEvent" => (),
            _ => return None,
        }
        latest = latest.max(instant(event)?);
    }
    (!more || latest > cutoff).then_some(latest)
}

fn waiting(row: &mut Value) {
    row["held_by_bot"] = json!(true);
    row["bot_note"] = json!("Waiting for the review bot");
}

pub(super) fn review(row: &Value, gate: &Gate) -> bool {
    row["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|s| gate.review.contains(&fold(s)))
}

pub(super) async fn apply(
    repo: &str,
    gate: &Gate,
    rows: &mut [Value],
    previous: &[Value],
) -> Option<String> {
    let cutoff = Timestamp::now().as_second() - gate.minutes * 60;
    let known: HashMap<_, _> = previous
        .iter()
        .filter_map(|row| {
            Some((
                (row["number"].as_u64()?, text(row, "updated")),
                row["bot_wait_since"].as_i64()?,
            ))
        })
        .collect();
    let mut pending = vec![];
    let mut needed = BTreeSet::new();
    for row in rows.iter_mut().filter(|v| v["lane"] == "team") {
        for field in [
            "held_by_bot",
            "bot_note",
            "bot_wait_since",
            "review_gate_label",
        ] {
            row.as_object_mut()?.remove(field);
        }
        let seen: BTreeMap<_, _> = row["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|s| (fold(s), s.to_string()))
            .collect();
        let select = |names: &[String]| {
            seen.iter()
                .filter(|(k, _)| names.contains(k))
                .map(|(_, s)| s.as_str())
                .collect::<Vec<_>>()
        };
        let review = select(&gate.review);
        let approved = select(&gate.approval);
        let other = select(&gate.other);
        if !review.is_empty() {
            row["review_gate_label"] = json!(review[0]);
            row["bot_note"] = json!(format!("Bot labels: {}", review.join(", ")));
        } else if !approved.is_empty() {
            row["held_by_bot"] = json!(true);
            row["bot_note"] = json!(format!("Bot approved: {}", approved.join(", ")));
        } else if !other.is_empty() {
            row["bot_note"] = json!(format!("Bot labels: {}", other.join(", ")));
        } else if gate.minutes == 0 {
            waiting(row);
        } else {
            let Some(n) = row["number"].as_u64() else {
                continue;
            };
            let prior = known.get(&(n, text(row, "updated"))).copied();
            if prior.is_none() {
                needed.insert(n);
            }
            pending.push((n, prior, row));
        }
    }
    let since = Timestamp::from_second(cutoff)
        .ok()?
        .strftime("%Y-%m-%dT%H:%M:%S+00:00")
        .to_string();
    let timeline=batch(repo,&needed.into_iter().collect::<Vec<_>>(),"CollieBotTimeline",
        "state isDraft createdAt
         timelineItems(last: 40, since: $since, itemTypes: [READY_FOR_REVIEW_EVENT, UNLABELED_EVENT]) {
           pageInfo { hasPreviousPage }
           nodes { __typename ... on ReadyForReviewEvent { createdAt }
                   ... on UnlabeledEvent { createdAt label { name } } }
         }",Some(&since)).await;
    let mut missing = vec![];
    for (n, prior, row) in pending {
        let Some(since) =
            prior.or_else(|| start(timeline.get(&n)?, text(row, "updated"), gate, cutoff))
        else {
            missing.push(n);
            continue;
        };
        row["bot_wait_since"] = json!(since);
        if since > cutoff {
            waiting(row)
        } else {
            row["bot_note"] = json!(format!("Bot: no review after {} min", gate.minutes));
        }
    }
    warnings(repo, "timing", missing)
}
