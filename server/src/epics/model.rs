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

pub(super) fn follow_up(story: &Value, epic: &str) -> bool {
    story["state"] == "follow-up"
        || story["epic"]
            .as_str()
            .and_then(issue)
            .is_some_and(|parent| !epic.is_empty() && parent != epic)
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

fn complete(story: &Value) -> bool {
    // A reopened tracker issue takes precedence. Without tracker evidence a
    // merge alone cannot establish that a human fulfilled a gate.
    if !story["category"].is_null() {
        return story["category"] == "done";
    }
    story["state"] == "done"
        || (story["pr"]["state"] == "MERGED"
            && !matches!(story["label"].as_str(), Some("human-only" | "human-gate"))
            && story["state"] != "needs-human")
}

fn status(story: &Value, waits: String, action: Option<&str>) -> (&'static str, String, bool) {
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
    let gate = story["label"] == "human-gate";

    let needs = story["needs"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != "human-only");
    if complete(story) {
        return (
            "done",
            if merged {
                format!("Merged #{number}")
            } else if story["category"] == "done" {
                "Done in tracker".into()
            } else {
                "Done in epic run".into()
            },
            false,
        );
    }
    if merged && human && !waits.is_empty() {
        return ("blocked", format!("Waits on {waits}"), false);
    }
    if merged && gate && (action.is_some() || needs.is_some() || tracker.is_none()) {
        return (
            "you",
            action.or(needs).unwrap_or("Confirm the human gate").into(),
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
    if !waits.is_empty() && !approved && !built && review.is_null() && state != "running" {
        return ("blocked", format!("Waits on {waits}"), false);
    }
    if waits.is_empty()
        && (story["label"] == "human-only"
            || state == "needs-human"
            || (human && needs.is_some() && !built))
    {
        return (
            "you",
            action.or(needs).unwrap_or("Available now").into(),
            false,
        );
    }
    if approved || built || !review.is_null() {
        let revising = review["status"] == "changes_requested";
        if gate && waits.is_empty() && !revising {
            return (
                "you",
                action.or(needs).unwrap_or("Confirm the human gate").into(),
                false,
            );
        }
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
    pub epic: String,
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
            label(&raw["note"], 512),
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
        let mut follow_ups = Vec::new();
        order.retain(|key| {
            let Some(raw) = self.raw.get(key).filter(|raw| follow_up(raw, &self.epic)) else {
                return true;
            };
            let mut story = self.story(key, &BTreeSet::new());
            let parent = raw["epic"].as_str().and_then(issue);
            // Keep the established status vocabulary for clients predating the follow-up group.
            story["status"] = status(&story, String::new(), None).0.into();
            story["words"] = parent
                .map_or_else(
                    || "Outside this epic".to_owned(),
                    |p| format!("Moved to {p}"),
                )
                .into();
            story["follow_up"] = true.into();
            story["blockers"] = json!([]);
            stories.insert(key.clone(), story);
            follow_ups.push(key.clone());
            false
        });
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
                if (self.raw.contains_key(&child) || tracker.get(&child).is_some())
                    && !follow_ups.contains(&child)
                {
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
                if let Some(parent) = stories
                    .get_mut(dependency)
                    .filter(|v| v["follow_up"] != true)
                {
                    parent["blocks"].as_array_mut().unwrap().push(json!(key));
                    let stacked = strings(&stories[key]["stacked_on"]).any(|d| d == dependency);
                    edges.push(json!({"source":dependency,"target":key,"stacked":stacked}));
                } else {
                    let row = tracker
                        .get(dependency)
                        .unwrap_or(&self.jira["outside"][dependency]);
                    let title = label(&row["title"], 512);
                    outside.insert(dependency.clone(),json!({"key":dependency,"title":if title.is_empty(){dependency}else{&title},"status":label(&row["status"],512),"done":row["category"]=="done"}));
                }
            }
            graph.insert(key.clone(), blocked);
        }
        let mut depths: BTreeMap<String, usize> = BTreeMap::new();
        let mut waves: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        let mut done = Vec::new();
        let mut actionable = BTreeSet::new();
        let mut cycle = false;
        let mut counts: BTreeMap<_, usize> = PRIORITY.map(|s| (s, 0)).into();
        // Completed nodes break dependency chains, including historical cycles.
        let completed = order
            .iter()
            .filter(|k| complete(&stories[*k]))
            .collect::<BTreeSet<_>>();
        while depths.len() < order.len() {
            let mut ready = order
                .iter()
                .filter(|k| {
                    !depths.contains_key(*k)
                        && (completed.contains(k)
                            || graph[*k]
                                .iter()
                                .all(|d| depths.contains_key(d) || outside.contains_key(d)))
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
                let mut stackable = true;
                let mut depth = 0;
                for dependency in &graph[key] {
                    let state = stories
                        .get(dependency)
                        .filter(|v| v["follow_up"] != true)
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
                    stackable &= state == "built"
                        && stories.get(dependency).is_some_and(|s| {
                            s["label"] == "agent-auto"
                                && s["approved"] == true
                                && s["evidence_problem"] != true
                        });
                    if let Some(level) = depths.get(dependency) {
                        depth = depth.max(level + 1);
                    }
                    waits.push(format!("{dependency} ({words})"));
                }
                let story = stories.get_mut(key).unwrap();
                let unblocked = waits.is_empty();
                let action = self
                    .raw
                    .get(key)
                    .map(|v| label(&v["humanAction"], 1800))
                    .filter(|v| !v.is_empty());
                let (state, words, problem) = status(story, waits.join(", "), action.as_deref());
                if state == "blocked"
                    && stackable
                    && matches!(story["label"].as_str(), Some("agent-auto" | "human-gate"))
                {
                    story["stackable"] = true.into();
                }
                if matches!(state, "ready" | "you" | "stuck")
                    || problem
                    || (state == "built" && unblocked)
                {
                    actionable.insert(key.clone());
                }
                story["status"] = state.into();
                story["words"] = words.into();
                story["evidence_problem"] = problem.into();
                *counts.get_mut(state).unwrap() += 1;
                depths.insert(key.clone(), depth);
                if state == "done" {
                    done.push(key.clone());
                } else {
                    waves.entry(depth).or_default().push(key.clone());
                }
            }
        }
        if !cycle {
            annotate_paths(&waves, &mut stories);
        }
        let mut waves = waves
            .into_values()
            .map(|mut keys| {
                // A cycle has no valid execution order. Keep the evidence visible by status.
                if cycle {
                    keys.sort_by_key(|k| PRIORITY.iter().position(|v| stories[k]["status"] == *v));
                    return keys;
                }
                keys.sort_by_key(|k| {
                    let s = &stories[k];
                    (
                        s["slack"] != 0,
                        s["status"] == "blocked",
                        s["label"] == "human-only",
                        std::cmp::Reverse(s["unblocks"].as_u64().unwrap_or_default()),
                        tracker[k]["rank"].as_u64().unwrap_or(u64::MAX),
                        PRIORITY.iter().position(|v| s["status"] == *v),
                    )
                });
                keys
            })
            .collect::<Vec<_>>();
        let actions = waves
            .iter()
            .flatten()
            .filter(|k| !cycle && actionable.contains(*k))
            .cloned()
            .collect::<Vec<_>>();
        // Older clients use waves for navigation. Include the two unnumbered
        // groups only after computing the remaining graph and queue.
        if !done.is_empty() {
            waves.insert(0, done);
        }
        if !follow_ups.is_empty() {
            waves.push(follow_ups);
        }
        let mut outside = outside.into_values().collect::<Vec<_>>();
        outside.sort_by(|a, b| {
            natural(a["key"].as_str().unwrap()).cmp(&natural(b["key"].as_str().unwrap()))
        });
        Ok(
            json!({"total":order.len(),"actions":actions,"stories":stories,"edges":edges,"outside":outside,"waves":waves,"counts":counts,"cycle":cycle}),
        )
    }
}

// One unit per remaining dependency wave. Count each descendant once even
// when parallel branches converge. This is structural slack, not elapsed time.
fn annotate_paths(waves: &BTreeMap<usize, Vec<String>>, stories: &mut Rows) {
    let Some((&last, _)) = waves.last_key_value() else {
        return;
    };
    let mut paths = BTreeMap::<String, (usize, BTreeSet<String>)>::new();
    for (&depth, keys) in waves.iter().rev() {
        for key in keys {
            let mut descendants = BTreeSet::new();
            let mut tail = 0;
            for child in strings(&stories[key]["blocks"]) {
                if let Some((length, downstream)) = paths.get(child) {
                    tail = tail.max(length + 1);
                    descendants.insert(child.to_owned());
                    descendants.extend(downstream.iter().cloned());
                }
            }
            let story = stories.get_mut(key).unwrap();
            story["slack"] = (last - depth - tail).into();
            story["unblocks"] = descendants.len().into();
            paths.insert(key.clone(), (tail, descendants));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(stories: Value) -> Model {
        Model {
            epic: "DEMO-1".into(),
            raw: recorded(&json!({"stories":stories})),
            repo: None,
            runs: Rows::new(),
            pulls: Rows::new(),
            reviews: Rows::new(),
            jira: Value::Null,
        }
    }

    #[test]
    fn remaining_waves_count_shared_descendants_once() {
        let model = fixture(json!({
            "DEMO-2":{"state":"done"},
            "DEMO-3":{"state":"needs-human","label":"human-only","needsHuman":"human-only"},
            "DEMO-4":{"state":"built","label":"human-gate","humanAction":"Deploy and verify","blockedBy":["DEMO-2"]},
            "DEMO-5":{"label":"human-gate","blockedBy":["DEMO-4"]},
            "DEMO-6":{"label":"human-only","state":"needs-human","blockedBy":["DEMO-4"]},
            "DEMO-7":{"blockedBy":["DEMO-5","DEMO-6"]},
            "DEMO-8":{"state":"follow-up","label":"human-gate"},
            "DEMO-9":{"epic":"DEMO-99"}
        })).derive().unwrap();
        assert_eq!(model["total"], 6);
        assert_eq!(model["actions"], json!(["DEMO-4", "DEMO-3"]));
        assert_eq!(model["counts"]["blocked"], 3);
        assert_eq!(model["waves"][1], model["actions"]);
        let s = &model["stories"];
        assert_eq!(s["DEMO-4"]["words"], "Deploy and verify");
        assert_eq!(s["DEMO-4"]["unblocks"], 3);
        assert_eq!(s["DEMO-4"]["slack"], 0);
        assert_eq!(s["DEMO-3"]["slack"], 2);
        assert_eq!(s["DEMO-8"]["follow_up"], true);
    }

    #[test]
    fn merged_gate_waits_for_confirmation_and_stack_is_conditional() {
        let mut m = fixture(json!({
            "DEMO-2":{"state":"built","label":"human-gate"},
            "DEMO-3":{"label":"human-gate","blockedBy":["DEMO-2"]},
            "DEMO-4":{"state":"built","label":"agent-auto","agentApproved":true},
            "DEMO-5":{"label":"agent-auto","blockedBy":["DEMO-4"]}
        }));
        m.pulls
            .insert("DEMO-2".into(), json!({"state":"MERGED","number":3}));
        let result = m.derive().unwrap();
        let s = &result["stories"];
        assert_eq!(s["DEMO-2"]["status"], "you");
        assert_eq!(s["DEMO-3"]["status"], "blocked");
        assert_eq!(s["DEMO-5"]["stackable"], true);
        m.jira = json!({"stories":{"DEMO-2":{"category":"done"}}});
        assert_eq!(m.derive().unwrap()["stories"]["DEMO-3"]["status"], "ready");
    }

    #[test]
    fn reopened_tracker_and_unknown_external_dependencies_are_not_satisfied() {
        let mut m = fixture(json!({
            "DEMO-2":{"state":"done"},
            "DEMO-3":{"label":"human-only","blockedBy":["DEMO-2"]},
            "DEMO-4":{"label":"human-gate","blockedBy":["OTHER-1"]},
            "DEMO-5":{"state":"follow-up","epic":"DEMO-99"},
            "DEMO-6":{"blockedBy":["DEMO-5"]}
        }));
        m.jira = json!({"stories":{"DEMO-2":{"category":"indeterminate"}}});
        let result = m.derive().unwrap();
        assert_eq!(result["counts"]["blocked"], 3);
        assert_eq!(result["actions"], json!([]));
        assert_eq!(result["total"], 4);
    }

    #[test]
    fn rank_breaks_ties_and_cycles_suppress_scheduling() {
        let mut m = fixture(json!({
            "DEMO-2":{"blockedBy":["DEMO-3"]},
            "DEMO-3":{"blockedBy":["DEMO-2"]},
            "DEMO-4":{}
        }));
        let result = m.derive().unwrap();
        assert_eq!(result["cycle"], true);
        assert_eq!(result["actions"], json!([]));
        assert!(result["stories"]["DEMO-4"]["slack"].is_null());
        m.jira = json!({"stories":{"DEMO-3":{"category":"done"},"DEMO-4":{"rank":0},"DEMO-2":{"rank":1}}});
        let result = m.derive().unwrap();
        assert_eq!(result["cycle"], false);
        assert_eq!(result["actions"], json!(["DEMO-4", "DEMO-2"]));
    }
}
