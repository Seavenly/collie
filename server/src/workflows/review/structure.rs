//! The extra provider fields belong only to the versioned Trails program.
//! Stored prose reports and ordinary Quick/Full workflows keep their contract.
use super::*;
use std::collections::BTreeSet;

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
            if job["lens"] == "correction" {
                field(schema, "ledger", text);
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
    if let Some(notes) = out["annotations"].as_array() {
        let expected = originals.context("Missing overview items")?;
        ensure!(
            notes.len() == expected.len() && ids(notes)? == ids(expected)?,
            "Incomplete overview check"
        );
        if notes.iter().any(|n| n["verdict"] != "supported") {
            out["escalate"] = json!(true);
        }
    }
    Ok(())
}
