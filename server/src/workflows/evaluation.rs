//! Keep immutable evidence out of ordinary run responses. Comparisons always
//! run fresh workers against an identical snapshot, including comments and CI.
use super::*;
use std::collections::BTreeMap;

pub(super) fn original(c: &Connection, run: &V) -> Result<Option<V>> {
    if run["regenerate"].is_string() {
        let old = review::regenerate::source(c, run)?;
        return snapshot(c, &old).map(Some);
    }
    let Some(id) = run["evaluate"].as_str() else {
        return Ok(None);
    };
    let old = read(c, id)?;
    ensure!(
        matches!(old["state"].as_str(), Some("complete" | "incomplete"))
            && old["report"].is_object(),
        "Choose a finished review with a report"
    );
    ensure!(
        matches!(run["program"].as_str(), Some("quick" | "full"))
            && run["reuse"] != true
            && [
                "definition",
                "input",
                "owner",
                "target",
                "focus",
                "delta",
                "program"
            ]
            .iter()
            .all(|k| old[*k] == run[*k]),
        "Comparison needs the same review, task, focus and scope"
    );
    snapshot(c, &old).map(Some)
}

fn snapshot(c: &Connection, old: &V) -> Result<V> {
    let id = old["id"].as_str().context("Missing source id")?;
    let raw: String = c
        .query_row("SELECT body FROM workflow_evidence WHERE id=?", [id], |r| {
            r.get(0)
        })
        .context("No retained evidence for this run")?;
    let evidence: V = serde_json::from_str(&raw)?;
    ensure!(
        old["snapshot"]["digest"] == hash(&evidence),
        "Evidence changed"
    );
    Ok(json!({"pin":old["pin"],"evidence":evidence,"digest":old["snapshot"]["digest"]}))
}

pub(super) fn summary(run: &V) -> V {
    let mut input = 0u64;
    let mut output = 0u64;
    let mut missing = 0;
    let mut calls = 0;
    let mut gaps = run["snapshot"]["gaps"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for s in run["steps"].as_array().into_iter().flatten() {
        gaps.extend(
            s["output"]["gaps"]
                .as_array()
                .into_iter()
                .flatten()
                .cloned(),
        );
        if s["state"] == "failed" || s["state"] == "interrupted" {
            gaps.push(json!(format!("{} {}", s["role"], s["state"])));
        }
        if s["started"].is_null() || s["reused"] == true || run["fixture"] == true {
            continue;
        }
        calls += 1;
        match (s["usage"]["input"].as_u64(), s["usage"]["output"].as_u64()) {
            (Some(a), Some(b)) => {
                input = input.saturating_add(a);
                output = output.saturating_add(b);
            }
            _ => missing += 1,
        }
    }
    // Workers often repeat the same caveat. Keep the first occurrence.
    let mut seen = std::collections::BTreeSet::new();
    gaps.retain(|g| {
        seen.insert(
            g.as_str()
                .map_or_else(|| g.to_string(), |s| s.trim().to_lowercase()),
        )
    });
    json!({"id":run["id"],"profile":run["profile"],"calls":calls,"input":input,"output":output,"unknown":missing,
        "seconds":run["finished"].as_i64().unwrap_or_default().saturating_sub(run["started"].as_i64().unwrap_or_default()).max(0),
        "state":run["state"],"gaps":gaps,"stale":run["stale"]})
}
// IDs are assigned independently on every run. Compare the content and
// preserve duplicates, even when workers emit the same line in a different order.
fn findings(run: &V) -> BTreeMap<(String, i64), Vec<V>> {
    let mut result = BTreeMap::new();
    let report = run["report"].get("audited").unwrap_or(&run["report"]);
    for (group, items) in [
        ("findings", &report["findings"]),
        ("contested", &report["contested"]),
        ("missed", &report["missed"]),
        ("page observation", &run["report"]["page_check"]["findings"]),
    ] {
        for f in items.as_array().into_iter().flatten() {
            let key = (
                f["path"].as_str().unwrap_or("?").to_owned(),
                f["line"].as_i64().unwrap_or_default(),
            );
            let audit = f.get("audit").filter(|v| v.is_object()).map(|a| {
                json!({
                    "action":a["action"],"evidence":a["evidence"]
                })
            });
            result.entry(key).or_insert_with(Vec::new).push(json!({
                "group":group,"tier":f["tier"],"before":f["original_tier"],
                "body":f["body"],"evidence":f["evidence"],"audit":audit,
                    "resolution":f["resolution"],"pre_existing":f["pre_existing"]
            }));
        }
    }
    // Old-side lines live in a separate namespace from new-side findings.
    for entry in run["report"]["ledger"]["entries"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let key = (
            format!("Old side · {}", entry["path"].as_str().unwrap_or("?")),
            entry["old_line"].as_i64().unwrap_or_default(),
        );
        result.entry(key).or_default().push(json!({
            "group":"ledger","tier":entry["status"],"body":entry["guarantee"],
            "evidence":entry["evidence"],"declared":entry["declared"],"next_check":entry["next_check"]
        }));
    }
    for rows in result.values_mut() {
        rows.sort_by_cached_key(V::to_string)
    }
    result
}
fn assessment(run: &V) -> Result<V> {
    let mut result = summary(run);
    if !run["input"]["review"].is_object() {
        return Ok(result);
    }
    let view = review::rendered(run)?;
    let page = &view["page_check"];
    let notes = page["annotations"].as_array().into_iter().flatten();
    let count = |state: &str| notes.clone().filter(|n| n["state"] == state).count();
    // A rechecked claim keeps the explainer's response for comparison.
    let responded = |state: &str| {
        notes
            .clone()
            .filter(|n| n["state"] == state || n["response"] == state)
            .count()
    };
    result["assessment"] = json!({
        "posture":view["posture"],"audit":view["audit_status"],
        "draft_total":view["draft_total"],"draft_blockers":view["draft_blockers"],
        "candidates":view["candidate_total"],"traced":view["entries"].as_array().map(Vec::len),
        "unverified":view["entries"].as_array().into_iter().flatten().filter(|e|e["status"]=="unverified").count(),
        "page_status":view["page_status"],"missing":page["missing"],"open":count("open"),
        "changed":responded("changed"),"kept":responded("kept"),
        "aligned":count("aligned"),"reverted":count("reverted"),
        "disputes_aligned":view["alignment"]["agreed"],"disputes_open":view["alignment"]["open"],
        "page_observations":page["findings"].as_array().map_or(0,Vec::len),
        "disputes":view["votes"]["contested"]
    });
    Ok(result)
}

pub(super) fn compare(c: &Connection, id: &str, other: &str) -> Result<V> {
    let a = read(c, id)?;
    let b = read(c, other)?;
    ensure!(
        a["snapshot"]["digest"].is_string()
            && a["report"].is_object()
            && b["report"].is_object()
            && matches!(a["program"].as_str(), Some("quick" | "full"))
            && [
                "program",
                "definition",
                "input",
                "target",
                "focus",
                "owner",
                "delta"
            ]
            .iter()
            .all(|k| a[*k] == b[*k])
            && a["snapshot"]["digest"] == b["snapshot"]["digest"],
        "Reviews need identical evidence and scope"
    );
    let left = findings(&a);
    let right = findings(&b);
    let mut rows = vec![];
    for location in left
        .keys()
        .chain(right.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let x = left.get(location);
        let y = right.get(location);
        let status = if x.is_none() {
            "Second only"
        } else if y.is_none() {
            "First only"
        } else if x == y {
            "Identical"
        } else {
            "Same line, different details"
        };
        let location = format!("{}:{}", location.0, location.1);
        rows.push(json!({"location":location,"status":status,"left":x,"right":y}));
    }
    Ok(
        json!({"comparison":rows,"left":assessment(&a)?,"right":assessment(&b)?,"digest":a["snapshot"]["digest"]}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn equality_uses_evidence_and_verdict_not_local_ids_or_order() {
        let first = json!({"path":"lib.rs","line":8,"body":"Read failed","tier":"important","evidence":"File missing","audit":{"id":"first","action":"keep","evidence":"Observed"}});
        let mut second = first.clone();
        second["body"] = json!("Read timed out");
        let render = |rows: Vec<V>| findings(&json!({"report":{"findings":rows}}));
        let baseline = render(vec![first.clone(), second.clone()]);
        let mut row = first.clone();
        row["audit"]["id"] = json!("another");
        assert_eq!(baseline, render(vec![second.clone(), row.clone()]));
        row["evidence"] = json!("Permission denied");
        assert_ne!(baseline, render(vec![row, second.clone()]));
        assert_ne!(
            baseline,
            render(vec![first.clone(), first.clone(), second.clone()])
        );
        let mut row = first.clone();
        row["audit"]["action"] = json!("strengthen");
        assert_ne!(baseline, render(vec![row, second]));
    }
}
