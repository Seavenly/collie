//! Host-qualified run and execution projections. Older workflow hosts expose
//! snapshots only. Do not invent missing attempts, timing or token usage.
use super::Worker;
use serde::{Deserialize, Serialize};
use serde_json::{Value as V, json};

impl Worker {
    pub fn supports_trails(&self, host: &str) -> bool {
        self.client_for(host).is_ok_and(|client| {
            client
                .topics
                .trails
                .load(std::sync::atomic::Ordering::Relaxed)
        })
    }
}

#[derive(Debug, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Address {
    pub host: String,
    pub id: String,
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct ReportAttempt {
    pub id: String,
    pub state: String,
    pub created: i64,
    pub error: String,
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub progress: V,
    pub junction: bool,
    pub owner_controlled: bool,
    pub waiting_children: Vec<String>,
    pub completed_children: u64,
    pub epic_source: String,
    pub history_available: bool,
    pub report_history: Vec<ReportAttempt>,
    pub original_review: String,
    pub engineering_edition: u64,
    pub id: String,
    pub kind: String,
    pub title: String,
    pub repo: String,
    pub profile: String,
    pub state: String,
    pub stage: String,
    pub updated: i64,
    pub created: i64,
    pub owner: String,
    pub parent: String,
    pub epic: String,
    pub story: String,
    pub review: String,
    pub base: String,
    pub head: String,
    pub revision: Option<u64>,
    pub summary: String,
    pub calls: Option<u64>,
    pub findings: String,
    pub outcomes: Vec<String>,
    pub needs_review: bool,
    pub disabled: Vec<String>,
    pub planned: Vec<String>,
    pub replay: bool,
}

fn string(v: &V, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_owned()
}
fn strings(v: &V) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(V::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
fn first(v: &V, fields: &[&str]) -> String {
    fields
        .iter()
        .filter_map(|key| v[*key].as_str())
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default()
        .to_owned()
}
fn outcomes(v: &V) -> Vec<String> {
    let counts = &v["outcome"];
    let mut result = vec![];
    for (key, one, many) in [
        ("disputes", "unresolved dispute", "unresolved disputes"),
        ("gaps", "acceptance gap", "acceptance gaps"),
        ("stuck", "stuck slice", "stuck slices"),
        ("findings", "open finding", "open findings"),
        ("deferred", "deferred check", "deferred checks"),
        ("draftBlockers", "draft blocker", "draft blockers"),
        ("observations", "page observation", "page observations"),
    ] {
        if let Some(n) = counts[key].as_u64().filter(|n| *n > 0) {
            result.push(format!("{n} {}", if n == 1 { one } else { many }));
        }
    }
    // Older native summaries included a count without a structured outcome.
    if counts.is_null()
        && let Some(n) = v["findings"]
            .as_str()
            .and_then(|s| s.strip_suffix(" unresolved"))
            .and_then(|s| s.split_whitespace().last()?.parse::<u64>().ok())
            .filter(|&n| n > 0)
    {
        result.push(format!(
            "{n} unresolved dispute{}",
            if n == 1 { "" } else { "s" }
        ));
    }
    result
}

impl Run {
    pub fn read(v: &V) -> Option<Self> {
        let id = v["id"].as_str()?.to_string();
        let kind = match v["kind"].as_str() {
            Some("review" | "feature" | "epic" | "research" | "script") => string(v, "kind"),
            _ if id.starts_with("feature-") => "feature".into(),
            _ if id.starts_with("epic-") => "epic".into(),
            _ if v["manifest"]["output"] == "investigation" || v["research"].is_object() => {
                "research".into()
            }
            _ if matches!(
                v["manifest"]["output"].as_str(),
                Some("audit" | "assessment")
            ) =>
            {
                "review".into()
            }
            _ if matches!(v["program"].as_str(), Some("full" | "quick")) => "review".into(),
            _ => "script".into(),
        };
        let title = first(v, &["target", "goal", "epic", "title", "program", "id"]);
        let title = if v["regenerate"].is_string() {
            format!("Report · {title}")
        } else {
            title
        };
        Some(Self {
            id,
            progress: v["progress"].clone(),
            kind,
            title,
            junction: v["junction"] == true,
            owner_controlled: v["ownerControlled"] == true,
            waiting_children: strings(&v["waitingChildren"]),
            completed_children: v["completedChildren"].as_u64().unwrap_or_default(),
            epic_source: string(v, "epicSource"),
            history_available: v["historyAvailable"] == true,
            original_review: string(v, "regenerate"),
            engineering_edition: v["engineeringEdition"].as_u64().unwrap_or_default(),
            report_history: v["reportHistory"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| {
                    Some(ReportAttempt {
                        id: item["id"].as_str()?.to_owned(),
                        state: string(item, "state"),
                        created: item["created"].as_i64().unwrap_or_default(),
                        error: string(item, "error"),
                    })
                })
                .collect(),
            repo: string(v, "repo"),
            profile: string(v, "profile"),
            state: string(v, "state"),
            stage: first(v, &["stage", "phase"]),
            created: v["created"].as_i64().unwrap_or_default(),
            updated: v["updated"]
                .as_i64()
                .or(v["created"].as_i64())
                .unwrap_or_default(),
            owner: string(v, "owner"),
            parent: string(v, "parent"),
            epic: string(v, "epic"),
            story: string(v, "story"),
            review: string(v, "localReviewId"),
            base: first(v, &["baseSha", "base"]),
            head: first(v, &["reviewedHead", "head"]),
            summary: first(v, &["summary", "step", "error"]),
            revision: v["revision"].as_u64(),
            calls: v["usage"]["calls"].as_u64().or(v["callsUsed"].as_u64()),
            findings: string(v, "findings"),
            outcomes: outcomes(v),
            needs_review: v["needsReview"] == true,
            disabled: strings(&v["disabled"]),
            planned: strings(&v["planned"]),
            replay: v["replay"] == true,
        })
    }
    pub fn group(&self) -> usize {
        match self.state.as_str() {
            "waiting" => 0,
            "running" | "queued" | "cancelling" => 1,
            _ => 2,
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct Node {
    pub preview: Vec<(String, String, String)>,
    pub key: String,
    pub slice: String,
    pub revision: Option<u64>,
    pub blocked_by: Vec<String>,
    pub kind: String,
    pub title: String,
    pub state: String,
    pub stage: String,
    pub parent: String,
    pub child: String,
    pub child_state: String,
    pub child_stage: String,
    pub outcome: String,
    pub story: String,
    pub dependencies: Option<Vec<String>>,
    pub attempt: Option<u64>,
    pub batch: Option<u64>,
    pub started: Option<i64>,
    pub finished: Option<i64>,
    pub role: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub summary: String,
    pub evidence: bool,
    pub fallback: String,
    pub reused: bool,
}
impl Node {
    fn read(v: &V) -> Option<Self> {
        Some(Self {
            preview: v["preview"]
                .as_array()
                .into_iter()
                .flatten()
                .take(6)
                .map(|s| (string(s, "key"), string(s, "title"), string(s, "state")))
                .collect(),
            key: v["key"].as_str()?.to_owned(),
            slice: string(v, "slice"),
            revision: v["revision"].as_u64(),
            blocked_by: v["blockedBy"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(V::as_str)
                .map(str::to_owned)
                .collect(),
            kind: string(v, "kind"),
            title: first(v, &["title", "stage", "role", "kind"]),
            state: string(v, "state"),
            stage: string(v, "stage"),
            parent: string(v, "parent"),
            child: string(v, "child"),
            child_state: string(v, "childState"),
            child_stage: string(v, "childStage"),
            outcome: outcomes(v).join(" · "),
            story: string(v, "story"),
            dependencies: v["dependsOn"].as_array().map(|_| strings(&v["dependsOn"])),
            attempt: v["attempt"].as_u64(),
            batch: v["batch"].as_u64(),
            started: v["started"].as_i64(),
            finished: v["finished"].as_i64(),
            role: string(v, "role"),
            provider: string(v, "provider"),
            model: string(v, "model"),
            effort: string(v, "effort"),
            input: v["input"].as_u64(),
            output: v["output"].as_u64(),
            summary: string(v, "summary"),
            evidence: v["evidence"] == true,
            fallback: string(v, "fallback"),
            reused: v["reused"] == true,
        })
    }
    pub fn elapsed(&self, now: i64) -> Option<i64> {
        let start = self.started?;
        let end = self
            .finished
            .or_else(|| (self.state == "running").then_some(now))?;
        Some(end.saturating_sub(start).max(0))
    }
}

#[derive(Default, Debug)]
pub struct Trace {
    pub result_token: Option<String>,
    pub run: Run,
    pub nodes: Vec<Node>,
    pub live: Vec<Node>,
    pub changes: Vec<Node>,
    pub live_more: bool,
    pub changes_more: bool,
    pub position: Option<[i64; 2]>,
    pub cursor: Option<String>,
    pub older: Option<i64>,
    pub legacy: bool,
    pub has_report: bool,
}
impl Trace {
    pub fn read(v: &V) -> Option<Self> {
        let run = Run::read(&v["run"])?;
        let nodes = v["events"]
            .as_array()?
            .iter()
            .filter_map(Node::read)
            .collect();
        Some(Self {
            run,
            nodes,
            live: v["run"]["live"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Node::read)
                .collect(),
            changes: v["run"]["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Node::read)
                .collect(),
            live_more: v["run"]["liveMore"] == true,
            changes_more: v["run"]["changesMore"] == true,
            position: serde_json::from_value(v["run"]["position"].clone()).ok(),
            result_token: v["resultToken"].as_str().map(str::to_owned),
            cursor: v["cursor"].as_str().map(str::to_owned),
            older: v["next"].as_i64(),
            legacy: v["legacy"] == true,
            has_report: v["hasReport"] == true,
        })
    }
    pub fn focus(&self) -> Option<&Node> {
        self.nodes
            .iter()
            .rev()
            .find(|n| n.state == "waiting")
            .or_else(|| self.nodes.iter().rev().find(|n| n.state == "running"))
            .or_else(|| self.nodes.last())
    }
    pub fn snapshot(v: &V) -> Option<Self> {
        let mut run = Run::read(v)?;
        if run.head.is_empty() {
            run.head = string(&v["pin"], "head");
        }
        if run.base.is_empty() {
            run.base = string(&v["pin"], "base");
        }
        let mut nodes = vec![];
        for (index, step) in v["steps"].as_array().into_iter().flatten().enumerate() {
            let route = &step["route"];
            let mut node = step.clone();
            node["key"] = json!(format!("step-{index}"));
            node["kind"] = json!("step");
            node["title"] = json!(first(step, &["lens", "role"]));
            if !node["title"].as_str().is_some_and(|s| !s.is_empty()) {
                node["title"] = json!(format!("Step {}", index + 1));
            }
            for key in ["provider", "model", "effort"] {
                node[key] = route[key].clone()
            }
            node["summary"] = step["output"]["summary"].clone();
            node["input"] = step["usage"]["input"].clone();
            node["output"] = step["usage"]["output"].clone();
            nodes.push(Node::read(&node)?);
        }
        for (key, story) in v["stories"].as_object().into_iter().flatten() {
            nodes.push(Node {
                key: format!("story-{key}"),
                kind: "story".into(),
                title: format!("{key} · {}", string(story, "summary")),
                state: string(story, "state"),
                child: string(story, "child"),
                summary: first(story, &["needsHuman", "why"]),
                ..Default::default()
            });
        }
        for (index, item) in v["ledger"].as_array().into_iter().flatten().enumerate() {
            nodes.push(Node {
                key: format!("check-{index}"),
                kind: "check".into(),
                title: first(item, &["label", "name", "command"]),
                state: first(item, &["status", "state"]),
                summary: string(item, "summary"),
                ..Default::default()
            });
        }
        // Older hosts echo the last worker's role in phase. The recorded
        // step already carries its timing, outcome and position in the batch.
        let title = first(v, &["step", "stage", "phase", "state"]);
        let represented = title == run.stage
            && nodes.last().is_some_and(|n| {
                n.kind == "step"
                    && n.state == run.state
                    && (n.role == run.stage || n.title == run.stage)
            });
        if nodes.is_empty() || run.group() == 0 || !run.stage.is_empty() && !represented {
            nodes.push(Node {
                key: format!("current-{}", run.stage),
                kind: "stage".into(),
                title,
                stage: run.stage.clone(),
                state: run.state.clone(),
                summary: run.summary.clone(),
                ..Default::default()
            });
        }
        Some(Self {
            run,
            nodes,
            legacy: true,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_only_add_information_missing_from_the_last_step() {
        let mut value = json!({"id":"r","state":"complete","phase":"auditor",
            "steps":[{"role":"reviewer","state":"complete"},{"role":"auditor","state":"complete"}]});
        let trace = Trace::snapshot(&value).unwrap();
        assert_eq!(trace.nodes.len(), 2);
        assert_eq!(trace.focus().unwrap().key, "step-1");
        value["steps"][0]["role"] = json!("auditor");
        assert_eq!(Trace::snapshot(&value).unwrap().nodes.len(), 2);
        value["state"] = json!("running");
        assert_eq!(Trace::snapshot(&value).unwrap().nodes.len(), 3);
        value["steps"][1]["state"] = json!("running");
        assert_eq!(Trace::snapshot(&value).unwrap().nodes.len(), 2);
        value["step"] = json!("Compare findings");
        let trace = Trace::snapshot(&value).unwrap();
        assert_eq!(trace.focus().unwrap().title, "Compare findings");
        value["step"] = V::Null;
        value["state"] = json!("waiting");
        value["steps"][1]["state"] = json!("waiting");
        let trace = Trace::snapshot(&value).unwrap();
        assert_eq!(trace.focus().unwrap().stage, "auditor");
        value["steps"] = json!([]);
        assert_eq!(Trace::snapshot(&value).unwrap().nodes.len(), 1);
    }
    #[test]
    fn old_batches_preserve_missing_usage_and_reused_results() {
        let t=Trace::snapshot(&json!({"id":"a","program":"full","steps":[{"batch":2,"state":"complete","role":"critic","reused":true},{"batch":2,"state":"running","started":1,"route":{"provider":"codex"}}]})).unwrap();
        assert!(t.legacy && t.nodes[0].reused);
        assert_eq!(t.nodes[0].input, None);
        assert_eq!(t.nodes[1].batch, Some(2));
        assert_eq!(t.focus().unwrap().elapsed(20), Some(19));
    }
    #[test]
    fn decision_precedes_background_child() {
        let t=Trace::read(&json!({"run":{"id":"epic-x","revision":2},"cursor":"9","events":[{"key":"a","state":"waiting"},{"key":"b","state":"running"}]})).unwrap();
        assert_eq!(t.focus().unwrap().key, "a");
        assert_eq!(t.run.revision, Some(2));
        assert_eq!(t.cursor.as_deref(), Some("9"));
    }
}
