//! Resolve story evidence before ordering the graph. Tracker state wins
//! over a merge when a story has subsequently been reopened.
use super::{issue, label, natural, strings};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const PRIORITY: [&str; 9] = [
    "you", "stuck", "pr", "built", "building", "jira", "ready", "blocked", "done",
];
pub(super) type Rows = BTreeMap<String, Value>;

fn keys(v: &Value) -> BTreeSet<String> {
    strings(v).filter_map(issue).collect()
}

pub(super) fn recorded(data: &Value) -> Rows {
    data["stories"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((issue(k)?, v.clone())))
        .collect()
}

pub(super) fn all(raw: &Rows, tracker: &Value) -> Result<Vec<String>> {
    let mut set = raw.keys().cloned().collect::<BTreeSet<_>>();
    set.extend(keys(tracker));
    ensure!(set.len() <= 500, "An epic can show up to 500 stories.");
    Ok(set.into_iter().collect())
}

fn pr_words(p: &Value) -> (&'static str, bool) {
    let merge = &p["merge_state"];
    let checks = &p["checks"];
    let decision = &p["decision"];
    if p["mergeable"] == "CONFLICTING" || merge == "DIRTY" {
        ("Conflict", true)
    } else if checks == "FAILURE" || checks == "ERROR" {
        ("Checks failing", true)
    } else if decision == "CHANGES_REQUESTED" {
        ("Changes requested", true)
    } else if p["draft"] == true || merge == "DRAFT" {
        ("draft", false)
    } else if merge == "BLOCKED" {
        ("Merge blocked", true)
    } else if merge == "BEHIND" {
        ("Base update required", true)
    } else if p["unresolved"].as_u64().is_some_and(|n| n > 0) {
        ("Unresolved threads", true)
    } else if checks == "PENDING" || checks == "EXPECTED" {
        ("checks running", false)
    } else if decision == "APPROVED" {
        ("approved", false)
    } else {
        ("in review", false)
    }
}

fn status(story: &Value, waits: String) -> (&'static str, String, bool) {
    let pull = &story["pr"];
    let run = &story["run"];
    let review = &story["review"];
    let state = &story["state"];
    let human = matches!(story["label"].as_str(), Some("human-only" | "human-gate"))
        || state == "needs-human";
    let built = state == "built" || state == "integrated";
    let approved = story["approved"] == true;
    let merged = pull["state"] == "MERGED";
    let number = &pull["number"];
    let tracker = story["tracker_status"].as_str().filter(|s| !s.is_empty());
    if story["category"] == "done" || (merged && story["category"].is_null()) {
        return (
            "done",
            if merged {
                format!("Merged #{number}")
            } else {
                "Done in tracker".into()
            },
            false,
        );
    }
    if merged {
        return (
            if human { "you" } else { "jira" },
            format!(
                "Merged #{number} · {} in tracker",
                tracker.unwrap_or("Open")
            ),
            false,
        );
    }
    if pull["state"] == "OPEN" {
        let (words, problem) = pr_words(pull);
        return (
            "pr",
            if problem {
                format!("{words} · #{number}")
            } else {
                format!("#{number} · {words}")
            },
            problem,
        );
    }
    let needs = story["needs"].as_str().filter(|s| !s.is_empty());
    if human && (needs.is_some() || story["label"] == "human-only") {
        return (
            "you",
            needs.unwrap_or("A person owns this story").into(),
            false,
        );
    }
    if run["finished"] == false && !built && (!approved || state == "running") {
        if run["unavailable"] == true {
            return ("building", "Run progress unavailable".into(), false);
        }
        let slices = run["slices"].as_u64().unwrap_or_default();
        let done = run["done"].as_u64().unwrap_or_default();
        let failed = run["failing"] == true;
        let words = if slices == 0 {
            "Starting".into()
        } else if done >= slices {
            format!("{done} of {slices} slices passed · final review")
        } else if failed {
            format!("Slice {}/{slices}", done + 1)
        } else {
            format!("Slice {} of {slices}", done + 1)
        };
        return (
            "building",
            if failed {
                format!("Gate failing · {words}")
            } else {
                words
            },
            failed,
        );
    }
    if approved || built || !review.is_null() {
        let revising = review["status"] == "changes_requested";
        let mut words = String::from(if revising {
            "Changes requested locally"
        } else if review["status"] == "approved" {
            "Approved locally"
        } else if !review.is_null() {
            "In local review"
        } else {
            "Built"
        });
        if !waits.is_empty() {
            words.push_str(" · waits on ");
            words.push_str(&waits);
        } else if !revising {
            words.push_str(" · ready to raise");
        }
        return ("built", words, revising);
    }
    if run["finished"] == true {
        return ("stuck", "Run ended without an approved build".into(), false);
    }
    if state == "running" {
        return ("building", "Run progress unavailable".into(), false);
    }
    if story["category"] == "indeterminate" {
        return (
            "jira",
            tracker.unwrap_or("In progress in tracker").into(),
            false,
        );
    }
    if human {
        return ("you", "Needs a person".into(), false);
    }
    if !waits.is_empty() {
        return ("blocked", format!("Waits on {waits}"), false);
    }
    (
        "ready",
        if story["blockers"] == json!([]) {
            "Ready to start"
        } else {
            "Dependencies landed"
        }
        .into(),
        false,
    )
}

pub(super) fn prefix<'a>(title: &'a str, key: &str) -> Option<&'a str> {
    let start = title.get(..key.len())?;
    let rest = &title[key.len()..];
    (start.eq_ignore_ascii_case(key)
        && !rest.starts_with(|c: char| c == '_' || c.is_alphanumeric()))
    .then_some(rest)
}
pub(super) struct Model {
    pub repo: Option<String>,
    pub raw: Rows,
    pub runs: Rows,
    pub pulls: Rows,
    pub reviews: Rows,
    pub jira: Value,
}

fn ordered(items: BTreeSet<String>) -> Vec<String> {
    let mut keys: Vec<_> = items.into_iter().collect();
    keys.sort_by(|a, b| natural(a).cmp(&natural(b)));
    keys
}

impl Model {
    fn story(&self, key: &str, stacked: &BTreeSet<String>) -> Value {
        let raw = self.raw.get(key).unwrap_or(&Value::Null);
        let tracker = &self.jira["stories"][key];
        let number = raw["pr"]["number"]
            .as_u64()
            .filter(|n| (1..=9_999_999_999).contains(n));
        let coordinate = self
            .repo
            .as_ref()
            .zip(number)
            .map(|(r, n)| format!("{}#{n}", r.to_ascii_lowercase()));
        let pull = self
            .pulls
            .get(key)
            .or_else(|| coordinate.as_ref().and_then(|coord| self.pulls.get(coord)))
            .unwrap_or(&Value::Null);
        let pr_key = pull["key"].as_str().or(coordinate.as_deref());
        let title = label(&pull["title"], 512);
        let short = prefix(&title, key)
            .map(|s| s.trim_start_matches(|c: char| c == ':' || c == '-' || c.is_whitespace()))
            .unwrap_or(&title);
        let title = [
            label(&tracker["title"], 512),
            label(&raw["summary"], 512),
            short.into(),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| key.into());
        let mut status = label(&tracker["status"], 160);
        if status.is_empty() {
            status = label(&raw["jiraStatus"], 160);
        }
        let category = tracker["category"]
            .as_str()
            .or_else(|| status.eq_ignore_ascii_case("done").then_some("done"));
        let tag = strings(&tracker["labels"])
            .chain(raw["label"].as_str())
            .find(|s| matches!(*s, "agent-auto" | "human-only" | "human-gate"));
        let review = raw["reviewSlug"].as_str().and_then(|s| self.reviews.get(s));
        let slug = label(&raw["reviewSlug"], 400);
        let needs = &raw["needsHuman"];
        let needs = label(needs.get("why").unwrap_or(needs), 1800);
        json!({"key":key,"title":title,"tracker_status":status,"category":category,"label":tag,
            "state":label(&raw["state"],64),"approved":raw["agentApproved"]==true,"needs":needs,
            "blocks":[],"stacked_on":ordered(stacked.clone()),"pr":pull,"pr_key":pr_key,"run":self.runs.get(key),
            "review_slug":(!slug.is_empty()).then_some(slug),"review":review,"tracked":self.raw.contains_key(key)})
    }

    pub fn derive(&self) -> Result<Value> {
        let tracker = &self.jira["stories"];
        let mut order = all(&self.raw, tracker)?;
        order.sort_by(|a, b| natural(a).cmp(&natural(b)));
        let mut stories = Rows::new();
        let mut deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for key in &order {
            let raw = self.raw.get(key).unwrap_or(&Value::Null);
            let stacked = keys(&raw["stackedOn"]);
            stories.insert(key.clone(), self.story(key, &stacked));
            let entry = deps.entry(key.clone()).or_default();
            entry.extend(stacked);
            entry.extend(keys(&raw["blockedBy"]));
            entry.extend(keys(&tracker[key]["blocked_by"]));
            for child in keys(&tracker[key]["blocks"]) {
                if self.raw.contains_key(&child) || tracker.get(&child).is_some() {
                    deps.entry(child).or_default().insert(key.clone());
                }
            }
        }
        ensure!(
            deps.values().map(BTreeSet::len).sum::<usize>() <= 4000,
            "An epic can show up to 4,000 dependencies."
        );
        let mut edges = vec![];
        let mut outside = Rows::new();
        let mut graph = BTreeMap::new();
        for key in &order {
            let blocked = ordered(deps.remove(key).unwrap_or_default());
            stories.get_mut(key).unwrap()["blockers"] = json!(blocked);
            for dependency in &blocked {
                if let Some(parent) = stories.get_mut(dependency) {
                    parent["blocks"].as_array_mut().unwrap().push(json!(key));
                    let stacked = strings(&stories[key]["stacked_on"]).any(|d| d == dependency);
                    edges.push(json!({"source":dependency,"target":key,"stacked":stacked}));
                } else {
                    let row = &self.jira["outside"][dependency];
                    let title = label(&row["title"], 512);
                    outside.insert(dependency.clone(),json!({"key":dependency,"title":if title.is_empty(){dependency}else{&title},"status":label(&row["status"],512),"done":row["category"]=="done"}));
                }
            }
            graph.insert(key.clone(), blocked);
        }
        let mut depths: BTreeMap<String, usize> = BTreeMap::new();
        let mut waves: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        let mut cycle = false;
        let mut counts: BTreeMap<_, usize> = PRIORITY.map(|s| (s, 0)).into();
        while depths.len() < order.len() {
            let mut ready = order
                .iter()
                .filter(|k| {
                    !depths.contains_key(*k)
                        && graph[*k]
                            .iter()
                            .all(|d| depths.contains_key(d) || outside.contains_key(d))
                })
                .collect::<Vec<_>>();
            if ready.is_empty() {
                // Unresolved cycle members and their dependents still appear
                // in the UI. Assume their unplaced blockers are outstanding.
                cycle = true;
                ready = order.iter().filter(|k| !depths.contains_key(*k)).collect();
            }
            for key in ready {
                let mut waits = vec![];
                let mut depth = 0;
                for dependency in &graph[key] {
                    if let Some(level) = depths.get(dependency) {
                        depth = depth.max(level + 1);
                    }
                    let state = stories
                        .get(dependency)
                        .and_then(|s| s["status"].as_str())
                        .unwrap_or_else(|| {
                            if outside.get(dependency).is_some_and(|s| s["done"] == true) {
                                "done"
                            } else {
                                "blocked"
                            }
                        });
                    let words = match state {
                        "done" => continue,
                        "pr" => "PR open",
                        "you" => "needs you",
                        "jira" => "in progress",
                        s => s,
                    };
                    waits.push(format!("{dependency} ({words})"));
                }
                let story = stories.get_mut(key).unwrap();
                let (state, words, problem) = status(story, waits.join(", "));
                story["status"] = state.into();
                story["words"] = words.into();
                story["evidence_problem"] = problem.into();
                *counts.get_mut(state).unwrap() += 1;
                depths.insert(key.clone(), depth);
                waves.entry(depth).or_default().push(key.clone());
            }
        }
        let waves = waves
            .into_values()
            .map(|mut keys| {
                keys.sort_by_key(|k| PRIORITY.iter().position(|s| stories[k]["status"] == *s));
                keys
            })
            .collect::<Vec<_>>();
        let mut outside = outside.into_values().collect::<Vec<_>>();
        outside.sort_by(|a, b| {
            natural(a["key"].as_str().unwrap()).cmp(&natural(b["key"].as_str().unwrap()))
        });
        Ok(
            json!({"stories":stories,"edges":edges,"outside":outside,"waves":waves,"counts":counts,"cycle":cycle}),
        )
    }
}
