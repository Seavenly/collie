//! The extra provider fields belong only to the versioned Flock program.
//! Stored prose reports and ordinary Quick/Full workflows keep their contract.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn field(schema: &mut V, name: &str, spec: V) {
    schema["required"].as_array_mut().unwrap().push(json!(name));
    schema["properties"][name] = spec;
}

fn list(properties: V) -> V {
    let required = properties.as_object().unwrap().keys().collect::<Vec<_>>();
    json!({"type":"array","items":{"type":"object","additionalProperties":false,
        "required":required,"properties":properties}})
}

pub(in crate::workflows) fn schema(schema: &mut V, job: &V) {
    let text = json!({"type":"string"});
    let finding = &mut schema["properties"]["findings"]["items"];
    field(finding, "confidence", json!({"type":"number"}));
    field(finding, "cluster", text.clone());
    if matches!(job["lens"].as_str(), Some("ledger" | "correction")) {
        field(
            schema,
            "entries",
            list(json!({
                "id":text, "guarantee":text, "evidence":text, "next_check":text,
                "status":{"type":"string","enum":["kept","changed","lost","moot","noise","unverified"]},
                "declared":{"type":"string","enum":["declared","partly","undeclared","unknown"]}
            })),
        );
    }
    match job["lens"].as_str() {
        Some("walkthrough" | "correction") => {
            field(
                schema,
                "effort",
                json!({"type":"string","enum":["Light","Standard","Deep"]}),
            );
            field(schema, "reason", text.clone());
            field(
                schema,
                "items",
                list(json!({
                    "id":text,"title":text,"before":text,"after":text,"decision":text,
                    "declared":{"type":"string","enum":["declared","partly","undeclared","unknown"]},
                    "raised_by":text,"proof":text,"path":text,"line":{"type":"integer"}
                })),
            );
            field(
                schema,
                "absences",
                list(json!({"id":text,"claim":text,"evidence":text})),
            );
            if job["lens"] == "correction" {
                field(schema, "responses", list(json!({"id":text,"reason":text})));
            }
        }
        Some("overview") => field(
            schema,
            "annotations",
            list(json!({
                "id":text,"verdict":{"type":"string","enum":["supported","wrong","misleading","unsupported"]},
                "evidence":text,"finding":text
            })),
        ),
        _ => {}
    }
}

fn ids(items: &[V]) -> Result<BTreeSet<&str>> {
    let mut result = BTreeSet::new();
    for item in items {
        let id = item["id"].as_str().context("Missing overview ID")?;
        ensure!(
            valid(id) && result.insert(id),
            "Invalid or duplicate overview ID"
        );
    }
    Ok(result)
}

pub(in crate::workflows) fn validate(out: &mut V, job: &V, evidence: &V) -> Result<()> {
    for f in out["findings"].as_array().into_iter().flatten() {
        ensure!(
            f["cluster"].as_str().is_some_and(|s| s.len() <= 240),
            "Oversized finding cluster"
        );
    }
    let originals = job["data"]["items"].as_array();
    if let Some(items) = out["items"].as_array_mut() {
        ensure!(
            (1..=10).contains(&items.len()),
            "Expected one to ten overview items"
        );
        let actual = ids(items)?;
        if let Some(first) = originals {
            ensure!(actual == ids(first)?, "Correction changed overview IDs");
        }
        for item in items {
            let path = item["path"].as_str().unwrap();
            ensure!(valid_path(path), "Invalid overview path");
            let line = item["line"].as_u64().unwrap();
            let anchored = anchor(&evidence["patch"], path, line).is_some();
            item["anchored"] = json!(anchored);
        }
    }
    if let Some(entries) = out["entries"].as_array_mut() {
        let candidates = evidence["removed_candidates"]["items"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let expected = if job["lens"] == "correction" {
            job["data"]["entries"]
                .as_array()
                .context("Missing original ledger")?
                .as_slice()
        } else {
            candidates
        };
        ensure!(
            ids(entries)? == ids(expected)?,
            "Ledger must account for every candidate exactly once"
        );
        for entry in entries {
            let source = candidates
                .iter()
                .find(|c| c["id"] == entry["id"])
                .context("Unknown removal")?;
            ensure!(
                present(&entry["evidence"]) && present(&entry["guarantee"]),
                "Missing ledger evidence"
            );
            ensure!(
                entry["status"] != "unverified" || present(&entry["next_check"]),
                "Missing verification step"
            );
            entry["path"] = source["path"].clone();
            entry["old_line"] = source["old_line"].clone();
        }
    }
    if let Some(absences) = out["absences"].as_array() {
        let keys = ids(absences)?;
        ensure!(
            absences
                .iter()
                .all(|a| present(&a["claim"]) && present(&a["evidence"])),
            "Missing absence evidence"
        );
        if let Some(original) = job["data"]["absences"].as_array() {
            ensure!(keys == ids(original)?, "Correction changed absence IDs");
        }
    }
    if job["lens"] == "overview" {
        check_page(out, &job["data"])?;
    } else if job["lens"] == "correction" {
        reconcile(out, &job["data"]["corrections"]["annotations"])?;
    }
    Ok(())
}

fn present(value: &V) -> bool {
    value.as_str().is_some_and(|s| !s.trim().is_empty())
}

// Audit just the content a reader sees. Provider flags and correction
// responses never count as changes to a claim.
fn claims(data: &V) -> BTreeMap<String, String> {
    let mut result = BTreeMap::from([
        (
            "takeaway".into(),
            hash(data.get("takeaway").unwrap_or(&data["summary"])),
        ),
        (
            "effort".into(),
            hash(&json!([data["effort"], data["reason"]])),
        ),
    ]);
    for (group, prefix) in [
        ("items", "item"),
        ("absences", "absence"),
        ("entries", "ledger"),
    ] {
        for row in data[group].as_array().into_iter().flatten() {
            let id = row["id"].as_str().unwrap_or_default();
            result.insert(format!("{prefix}.{id}"), hash(row));
        }
    }
    result
}

fn check_page(out: &mut V, data: &V) -> Result<()> {
    let mut expected = claims(data);
    let notes = out["annotations"]
        .as_array_mut()
        .context("Missing annotations")?;
    ensure!(!notes.is_empty(), "Empty overview check");
    let mut disputed = false;
    for note in notes {
        let key = note["id"].as_str().context("Missing claim ID")?;
        let digest = expected.remove(key).context("Unknown or duplicate claim")?;
        ensure!(present(&note["evidence"]), "Missing verdict evidence");
        let supported = note["verdict"] == "supported";
        disputed |= !supported;
        note["digest"] = json!(digest);
        note["state"] = json!(if supported { "supported" } else { "open" });
    }
    out["escalate"] = json!(disputed);
    out["status"] = json!(if expected.is_empty() {
        "applied"
    } else {
        "partial"
    });
    if !expected.is_empty() {
        let missing = expected.into_keys().collect::<Vec<_>>();
        out["gaps"]
            .as_array_mut()
            .context("Missing gaps")?
            .push(json!(format!(
                "Overview check missing: {}",
                missing.join(", ")
            )));
        out["missing"] = json!(missing);
    }
    Ok(())
}

fn reconcile(out: &mut V, original: &V) -> Result<()> {
    let current = claims(out);
    let mut notes = original.clone();
    let mut replies = BTreeMap::new();
    for reply in out["responses"].as_array().into_iter().flatten() {
        ensure!(
            present(&reply["reason"])
                && replies
                    .insert(
                        reply["id"].as_str().context("Missing key")?,
                        &reply["reason"]
                    )
                    .is_none(),
            "Invalid correction response"
        );
    }
    for note in notes.as_array_mut().context("Missing original audit")? {
        let key = note["id"].as_str().context("Missing key")?;
        let digest = current.get(key).context("Missing original claim")?;
        if note["digest"] != digest.as_str() {
            ensure!(
                note["state"] == "open",
                "Correction altered a supported claim"
            );
            note["state"] = json!("changed");
        } else if note["state"] == "open"
            && let Some(reason) = replies.remove(key)
        {
            note["reason"] = reason.clone();
            note["state"] = json!("kept");
        }
    }
    ensure!(replies.is_empty(), "Unexpected correction response");
    out["checked"] = notes;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_claims_are_partial_and_replies_do_not_clear_unrelated_disputes() {
        let data = json!({"takeaway":"No risk","items":[{"id":"a","after":"Missing"}],
            "entries":[{"id":"r1"}],"absences":[{"id":"flag"}]});
        let mut audit = json!({"gaps":[],"annotations":[
            {"id":"item.a","verdict":"wrong","evidence":"Caller exists"},
            {"id":"absence.flag","verdict":"unsupported","evidence":"Verify caller"},
            {"id":"takeaway","verdict":"misleading","evidence":"Caller changed"}]});
        check_page(&mut audit, &data).unwrap();
        assert_eq!(audit["status"], "partial");
        assert_eq!(audit["missing"], json!(["effort", "ledger.r1"]));
        let mut correction = json!({"summary":"Updated","items":data["items"],"absences":data["absences"],
            "responses":[{"id":"absence.flag","reason":"Caller removed at line 3"}]});
        reconcile(&mut correction, &audit["annotations"]).unwrap();
        assert_eq!(correction["checked"][0]["state"], "open");
        assert_eq!(correction["checked"][1]["state"], "kept");
        assert_eq!(correction["checked"][2]["state"], "changed");
        assert!(check_page(&mut json!({"annotations":[]}), &data).is_err());
        let mut duplicate =
            json!({"annotations":[audit["annotations"][0],audit["annotations"][0]]});
        assert!(check_page(&mut duplicate, &data).is_err());
    }

    #[test]
    fn ledger_accounts_for_each_candidate_and_requires_a_check_for_uncertainty() {
        let evidence =
            json!({"removed_candidates":{"items":[{"id":"r1","path":"prior.rs","old_line":7}]}});
        let job = json!({"lens":"ledger"});
        let entry = json!({"id":"r1","status":"unverified","guarantee":"No guest access",
            "evidence":"Guard removed","next_check":"Trace upstream callers"});
        for rows in [json!([]), json!([entry, entry]), json!([{"id":"other"}])] {
            assert!(validate(&mut json!({"entries":rows}), &job, &evidence).is_err());
        }
        let mut out = json!({"entries":[entry]});
        validate(&mut out, &job, &evidence).unwrap();
        assert_eq!(out["entries"][0]["old_line"], 7);
        out["entries"][0]["next_check"] = json!(" ");
        assert!(validate(&mut out, &job, &evidence).is_err());
    }
}
