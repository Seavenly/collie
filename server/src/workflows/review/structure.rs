//! The extra provider fields belong only to the versioned Trails program.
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

// Same pr-v2 fields as review-flow, split around the worker envelope.
// Empty optional strings, figures and lists keep strict provider schemas valid.
fn page_fields(schema: &mut V) -> V {
    let text = json!({"type":"string"});
    let strings = json!({"type":"array","items":text});
    let object = |properties| list(properties)["items"].clone();
    let refs =
        list(json!({"path":text,"side":{"type":"string","enum":["new","old"]},"lines":text}));
    let dimensions = list(json!({
        "name":{"type":"string","enum":["Blast radius","Reversibility","Architectural fit","Safety net"]},
        "risk":{"type":"string","enum":["low","medium","high","unknown"]},"value":text,"evidence":text
    }));
    field(
        schema,
        "page",
        object(json!({
            "title":text,"dimensions":dimensions,"note":text,
            "structure":object(json!({"html":text,"caption":text,"refs":refs})),
            "proof":list(json!({"behaviour":text,"evidence":{"type":"string","enum":["test-run","assertion-read","none"]},
                "detail":text,"riskiest":{"type":"boolean"},"refs":refs})),
            "units":list(json!({"name":text,"files":strings,"serves_purpose":{"type":"boolean"},"note":text})),
            "open_questions":strings,"terms":list(json!({"term":text,"definition":text}))
        })),
    );
    list(json!({
        "id":text,"title":text,"type":{"type":"string","enum":["decision","pattern-introduced","pattern-missed","pattern-followed","behaviour-change","bundled-unit"]},
        "declared":{"type":"string","enum":["declared","partly","undeclared"]},
        "what":text,"why":text,"decide":text,"refs":refs,"ledger_ids":strings,
        "figure":object(json!({"html":text,"caption":text})),
        "already_raised":object(json!({"by":text,"source":text}))
    }))
}

pub(in crate::workflows) fn schema(schema: &mut V, job: &V, format: u64) {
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
            let mut items = list(json!({
                "id":text,"title":text,"before":text,"after":text,"decision":text,
                "declared":{"type":"string","enum":["declared","partly","undeclared","unknown"]},
                "raised_by":text,"proof":text,"path":text,"line":{"type":"integer"}
            }));
            if format == 4 {
                field(
                    &mut items["items"],
                    "diagram",
                    list(json!({
                        "side":{"type":"string","enum":["before","after"]},
                        "label":text,"interval_ms":text
                    })),
                );
            }
            if format == 5 {
                items = page_fields(schema);
            }
            field(schema, "items", items);
            field(
                schema,
                "absences",
                list(json!({"id":text,"claim":text,"evidence":text})),
            );
            if format == 5 {
                field(
                    &mut schema["properties"]["absences"]["items"],
                    "search",
                    text.clone(),
                );
            }
            if job["lens"] == "correction" {
                field(schema, "responses", list(json!({"id":text,"reason":text})));
            }
        }
        Some("overview" | "recheck") => field(
            schema,
            "annotations",
            list(json!({
                "id":text,"verdict":{"type":"string","enum":["supported","wrong","misleading","unsupported"]},
                "evidence":text,"finding":text
            })),
        ),
        Some("defence") => field(
            schema,
            "positions",
            list(json!({
                "id":text,"stance":{"type":"string","enum":["concede","defend"]},"evidence":text
            })),
        ),
        Some("verdict") => field(
            schema,
            "rulings",
            list(json!({
                "id":text,"verdict":{"type":"string","enum":["accept","maintain"]},"evidence":text
            })),
        ),
        Some("placement") => field(
            schema,
            "placements",
            list(json!({
                "id":text,"path":text,"line":{"type":"integer"},"outside":{"type":"boolean"},"evidence":text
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

#[derive(Debug)]
pub(in crate::workflows) struct InvalidPage(pub String);
impl std::fmt::Display for InvalidPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for InvalidPage {}

pub(in crate::workflows) fn validate(out: &mut V, job: &V, evidence: &V) -> Result<()> {
    // Only a finding on an added line can post inline. The program asks the
    // reviewer to place any other finding before the review finishes.
    for group in ["findings", "contested", "missed"] {
        for f in out[group].as_array_mut().into_iter().flatten() {
            let anchored = anchor(
                &evidence["patch"],
                f["path"].as_str().unwrap_or_default(),
                f["line"].as_u64().unwrap_or(0),
            )
            .is_some();
            f["anchored"] = json!(anchored);
        }
    }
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
            if let Some(refs) = item["refs"].as_array() {
                ensure!(
                    !refs.is_empty()
                        && refs
                            .iter()
                            .all(|r| valid_path(r["path"].as_str().unwrap_or(""))),
                    "Invalid item references"
                );
                let source = &refs[0];
                let line = source["lines"]
                    .as_str()
                    .and_then(|s| s.split('-').next()?.parse().ok())
                    .unwrap_or(0);
                item["anchored"] = json!(
                    source["side"] == "new"
                        && anchor(&evidence["patch"], source["path"].as_str().unwrap(), line)
                            .is_some()
                );
                continue;
            }
            let path = item["path"].as_str().context("Missing overview path")?;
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
    match job["lens"].as_str() {
        Some("overview") => check_page(out, &job["data"])?,
        Some("correction") => reconcile(out, &job["data"])?,
        Some("recheck") => recheck(out, &job["data"])?,
        Some("defence") => defend(out, &job["data"])?,
        Some("verdict") => rule(out, &job["data"])?,
        Some("placement") => place(out, &job["data"], evidence)?,
        _ => {}
    }
    if out["page"].is_object() {
        page::validate(out, job).map_err(|e| InvalidPage(format!("{e:#}")))?;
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
    if data["page"].is_object() {
        for (key, field) in data["page"].as_object().unwrap() {
            result.insert(format!("page.{key}"), hash(field));
        }
    }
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

// A correction may only revise disputed claims. Restore any supported claim
// it altered instead of discarding the valid revisions alongside it.
fn reconcile(out: &mut V, data: &V) -> Result<()> {
    let current = claims(out);
    let mut notes = data["corrections"]["annotations"].clone();
    // Reasons can defend only unchanged, disputed claims. Isolate ambiguous
    // or extraneous replies without letting them veto independent revisions.
    let mut replies = answers(&out["responses"], |r| present(&r["reason"]));
    let mut ignored = out["responses"].as_array().map_or(0, Vec::len);
    let mut reverted = vec![];
    for note in notes.as_array_mut().context("Missing original audit")? {
        let key = note["id"].as_str().context("Missing key")?;
        let digest = current.get(key).context("Missing original claim")?;
        if note["digest"] != digest.as_str() {
            if note["state"] == "open" {
                note["state"] = json!("changed");
            } else {
                reverted.push(key.to_owned());
                note["state"] = json!("reverted");
            }
        } else if note["state"] == "open"
            && let Some(reply) = replies.remove(key)
        {
            ignored -= 1;
            note["reason"] = reply["reason"].clone();
            note["state"] = json!("kept");
        }
    }
    if ignored > 0 {
        out["ignored_responses"] = json!(ignored);
        if let Some(gaps) = out["gaps"].as_array_mut() {
            gaps.push(json!(format!("Ignored {ignored} duplicate, empty or inapplicable correction replies. Only unchanged disputed claims accept a defense.")));
        }
    }
    for key in reverted {
        restore(out, data, &key)?;
    }
    out["checked"] = notes;
    Ok(())
}

fn restore(out: &mut V, original: &V, key: &str) -> Result<()> {
    match key {
        "takeaway" => out["summary"] = original["takeaway"].clone(),
        "effort" => {
            out["effort"] = original["effort"].clone();
            out["reason"] = original["reason"].clone();
        }
        _ => {
            let (prefix, id) = key.split_once('.').context("Unknown claim")?;
            if prefix == "page" {
                out["page"][id] = original["page"][id].clone();
                return Ok(());
            }
            let group = match prefix {
                "item" => "items",
                "absence" => "absences",
                "ledger" => "entries",
                _ => bail!("Unknown claim"),
            };
            let row = original[group]
                .as_array()
                .and_then(|rows| rows.iter().find(|r| r["id"] == id))
                .context("Missing original claim")?;
            let slot = out[group]
                .as_array_mut()
                .and_then(|rows| rows.iter_mut().find(|r| r["id"] == id))
                .context("Missing corrected claim")?;
            *slot = row.clone();
        }
    }
    Ok(())
}

/// The one valid answer for each id. An agent answering more than it was
/// asked, twice or without the required evidence never fails its step: that
/// answer is ignored, and the item behaves as if the step had not run.
fn answers<'a>(given: &'a V, valid: impl Fn(&V) -> bool) -> BTreeMap<&'a str, &'a V> {
    let mut seen = BTreeMap::<&str, Option<&V>>::new();
    for answer in given.as_array().into_iter().flatten() {
        if let Some(id) = answer["id"].as_str() {
            seen.entry(id)
                .and_modify(|slot| *slot = None)
                .or_insert_with(|| valid(answer).then_some(answer));
        }
    }
    seen.into_iter()
        .filter_map(|(id, answer)| Some((id, answer?)))
        .collect()
}

// The verifier rechecks what the explainer revised or defended. Agreement
// aligns the claim. Disagreement stays open with both positions recorded.
fn recheck(out: &mut V, data: &V) -> Result<()> {
    let given = out["annotations"].take();
    ensure!(given.is_array(), "Missing annotations");
    let mut verdicts = answers(&given, |note| present(&note["evidence"]));
    let mut notes = data["annotations"].clone();
    for note in notes.as_array_mut().context("Missing overview check")? {
        let key = note["id"].as_str().context("Missing claim ID")?;
        if !matches!(note["state"].as_str(), Some("changed" | "kept")) {
            continue;
        }
        // An omitted claim keeps its unrechecked state.
        let Some(verdict) = verdicts.remove(key) else {
            continue;
        };
        note["response"] = note["state"].clone();
        note["recheck"] = json!({"verdict":verdict["verdict"],"evidence":verdict["evidence"]});
        note["state"] = json!(if verdict["verdict"] == "supported" {
            "aligned"
        } else {
            "open"
        });
    }
    // A verdict on a claim nobody disputed is outside the recheck.
    out["findings"] = json!([]);
    out["annotations"] = given;
    out["checked"] = notes;
    Ok(())
}

// Contested findings are reviewer claims the auditor voted to strike.
// Missed findings are auditor claims the reviewer never made.
fn disputes(data: &V) -> Result<BTreeMap<&str, &'static str>> {
    let mut groups = BTreeMap::new();
    for group in ["contested", "missed"] {
        for f in data[group].as_array().into_iter().flatten() {
            let id = f["id"].as_str().context("Missing disputed finding ID")?;
            ensure!(
                groups.insert(id, group).is_none(),
                "Duplicate disputed finding"
            );
        }
    }
    Ok(groups)
}

/// A defence must point at code, not repeat the argument.
fn cited(text: &str) -> bool {
    text.split_whitespace().any(|word| {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
        word.rsplit_once(':').is_some_and(|(path, line)| {
            let line = line.split(['-', ':']).next().unwrap_or_default();
            !path.is_empty()
                && path.chars().any(|c| c.is_alphabetic())
                && !path.contains("://")
                && !line.is_empty()
                && line.bytes().all(|b| b.is_ascii_digit())
        })
    })
}

// The server derives each outcome. Model text only supplies positions.
// A dispute without a valid position, or a defence without a ruling, stays
// open for the user.
fn outcome(id: &str, group: &str, reviewer: &V, ruling: Option<&V>) -> V {
    let accepted = ruling.is_some_and(|r| r["verdict"] == "accept");
    let result = match (group, reviewer["stance"].as_str(), accepted) {
        ("contested", Some("concede"), _) => "strike",
        ("contested", Some("defend"), true) => "restore",
        ("missed", Some("concede"), _) => "accepted",
        ("missed", Some("defend"), true) => "rejected",
        _ => "open",
    };
    json!({"id":id,"group":group,"outcome":result,"resolved":result != "open",
        "reviewer":{"stance":reviewer["stance"],"evidence":reviewer["evidence"]},
        "auditor":ruling.map(|r| json!({"verdict":r["verdict"],"evidence":r["evidence"]}))})
}

fn defend(out: &mut V, data: &V) -> Result<()> {
    let groups = disputes(data)?;
    let positions = out["positions"].take();
    ensure!(positions.is_array(), "Missing positions");
    // A defence must cite new path:line evidence to count.
    let given = answers(&positions, |p| {
        present(&p["evidence"])
            && (p["stance"] == "concede"
                || (p["stance"] == "defend" && cited(p["evidence"].as_str().unwrap_or_default())))
    });
    let none = json!({"stance":null,"evidence":null});
    let outcomes = groups
        .iter()
        .map(|(&id, group)| {
            (
                id,
                outcome(id, group, given.get(id).copied().unwrap_or(&none), None),
            )
        })
        .collect();
    out["findings"] = json!([]);
    out["outcomes"] = json!(order(&groups, outcomes));
    out["positions"] = positions;
    Ok(())
}

fn order<'a>(groups: &BTreeMap<&'a str, &str>, mut outcomes: BTreeMap<&'a str, V>) -> Vec<V> {
    groups.keys().filter_map(|id| outcomes.remove(id)).collect()
}

fn rule(out: &mut V, data: &V) -> Result<()> {
    let groups = disputes(data)?;
    let given = out["rulings"].take();
    ensure!(given.is_array(), "Missing rulings");
    let rulings = answers(&given, |r| present(&r["evidence"]));
    let mut outcomes = BTreeMap::new();
    for prior in data["outcomes"].as_array().context("Missing positions")? {
        let id = prior["id"].as_str().context("Missing position ID")?;
        let group = groups.get(id).context("Unknown disputed finding")?;
        let reviewer = &prior["reviewer"];
        // Only a defence takes a ruling. A missing ruling leaves it open.
        let ruling = (reviewer["stance"] == "defend")
            .then(|| rulings.get(id).copied())
            .flatten();
        outcomes.insert(id, outcome(id, group, reviewer, ruling));
    }
    ensure!(
        outcomes.len() == groups.len(),
        "Every disputed finding needs a position"
    );
    out["findings"] = json!([]);
    out["verdicts"] = json!([]);
    out["outcomes"] = json!(order(&groups, outcomes));
    out["rulings"] = given.clone();
    Ok(())
}

/// A finding off the changed lines is either misplaced or about code the PR
/// leaves unchanged. The reviewer says which. The server checks the line.
/// A placement on an added line moves the finding there. An outside one
/// stays at its cited line and posts in the review body. A claimed changed
/// line that is not one keeps the original citation.
fn place(out: &mut V, data: &V, evidence: &V) -> Result<()> {
    let mut wanted = BTreeMap::new();
    for f in data["findings"].as_array().context("Missing findings")? {
        let id = f["id"].as_str().context("Missing finding ID")?;
        ensure!(wanted.insert(id, f).is_none(), "Duplicate finding");
    }
    let given = out["placements"].take();
    ensure!(given.is_array(), "Missing placements");
    let answered = answers(&given, |p| {
        present(&p["evidence"])
            && p["path"].as_str().is_some_and(valid_path)
            && p["line"].as_u64().is_some_and(|n| n > 0)
    });
    let none = json!({"evidence":"The reviewer gave no valid placement."});
    let mut placed = BTreeMap::new();
    for (&id, original) in &wanted {
        let p = answered.get(id).copied().unwrap_or(&none);
        let path = p["path"].as_str().unwrap_or_default();
        let line = p["line"].as_u64().unwrap_or(0);
        let state = if p["path"].is_string() && anchor(&evidence["patch"], path, line).is_some() {
            "moved"
        } else if p["outside"] == true && p["path"].is_string() {
            "outside"
        } else {
            "unplaced"
        };
        let (path, line) = if state == "unplaced" {
            (original["path"].clone(), original["line"].clone())
        } else {
            (json!(path), json!(line))
        };
        placed.insert(
            id,
            json!({"id":id,"state":state,"path":path,"line":line,
                "from":{"path":original["path"],"line":original["line"]},
                "evidence":p["evidence"]}),
        );
    }
    out["findings"] = json!([]);
    out["placements"] = json!(
        wanted
            .keys()
            .filter_map(|id| placed.remove(id))
            .collect::<Vec<_>>()
    );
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
            "responses":[{"id":"absence.flag","reason":"Caller removed at line 3"},
            {"id":"item.a","reason":"First"},{"id":"item.a","reason":"Second"},
            {"id":"takeaway","reason":"Already changed"},{"id":"unknown","reason":"Extra"}]});
        reconcile(
            &mut correction,
            &json!({"corrections":{"annotations":audit["annotations"]}}),
        )
        .unwrap();
        assert_eq!(correction["ignored_responses"], 4);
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

    #[test]
    fn figure_corrections_cannot_rewrite_verified_proof() {
        let mut data =
            json!({"page":{"structure":{"html":"<p>A to B</p>"},"proof":[{"evidence":"none"}]}});
        let mut check = json!({"gaps":[],"annotations":[
            {"id":"page.structure","verdict":"wrong","evidence":"Direction reversed"},
            {"id":"page.proof","verdict":"supported","evidence":"No test ran"}
        ]});
        check_page(&mut check, &data).unwrap();
        let mut corrected = data.clone();
        data["corrections"] = check;
        corrected["page"]["structure"]["html"] = json!("<p>B to A</p>");
        corrected["page"]["proof"][0]["evidence"] = json!("test-run");
        reconcile(&mut corrected, &data).unwrap();
        assert_eq!(corrected["checked"][0]["state"], "changed");
        assert_eq!(corrected["checked"][1]["state"], "reverted");
        assert_eq!(corrected["page"]["structure"]["html"], "<p>B to A</p>");
        assert_eq!(corrected["page"]["proof"], data["page"]["proof"]);
    }

    #[test]
    fn a_correction_that_alters_a_supported_claim_reverts_it_and_keeps_valid_revisions() {
        let data = json!({"takeaway":"Guests gain access","effort":"Deep","reason":"Auth",
            "items":[{"id":"a","after":"Guests enter"},{"id":"b","after":"Rules change"}],
            "absences":[{"id":"flag","claim":"No flag","evidence":"a.rs:1"}],
            "entries":[{"id":"r1","guarantee":"Login required"}]});
        let mut audit = json!({"gaps":[],"annotations":[
            {"id":"takeaway","verdict":"supported","evidence":"Accurate"},
            {"id":"effort","verdict":"supported","evidence":"Accurate"},
            {"id":"item.a","verdict":"misleading","evidence":"Omits valid sessions"},
            {"id":"item.b","verdict":"supported","evidence":"Accurate"},
            {"id":"absence.flag","verdict":"supported","evidence":"Accurate"},
            {"id":"ledger.r1","verdict":"supported","evidence":"Accurate"}]});
        check_page(&mut audit, &data).unwrap();
        let mut job = data.clone();
        job["corrections"] = audit.clone();
        let mut correction = json!({"summary":"Rewritten takeaway","effort":"Light","reason":"Small",
            "items":[{"id":"a","after":"Guests enter and sessions fail"},{"id":"b","after":"Altered"}],
            "absences":[{"id":"flag","claim":"Altered","evidence":"a.rs:1"}],
            "entries":[{"id":"r1","guarantee":"Altered"}],"responses":[]});
        reconcile(&mut correction, &job).unwrap();
        let states = correction["checked"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| (n["id"].as_str().unwrap(), n["state"].as_str().unwrap()))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(states["item.a"], "changed");
        for key in ["takeaway", "effort", "item.b", "absence.flag", "ledger.r1"] {
            assert_eq!(states[key], "reverted", "{key}");
        }
        assert_eq!(correction["summary"], "Guests gain access");
        assert_eq!(correction["effort"], "Deep");
        assert_eq!(correction["reason"], "Auth");
        assert_eq!(
            correction["items"][0]["after"],
            "Guests enter and sessions fail"
        );
        assert_eq!(correction["items"][1], data["items"][1]);
        assert_eq!(correction["absences"][0], data["absences"][0]);
        assert_eq!(correction["entries"][0], data["entries"][0]);
        // The restored content matches the checked digest again.
        assert_eq!(claims(&correction)["item.b"], claims(&data)["item.b"]);
    }

    #[test]
    fn a_recheck_aligns_accepted_claims_and_documents_remaining_disputes() {
        let notes = json!([
            {"id":"item.a","verdict":"misleading","evidence":"Omits sessions","state":"changed"},
            {"id":"absence.flag","verdict":"unsupported","evidence":"Unproven","state":"kept","reason":"Only a.rs:3 reads it"},
            {"id":"takeaway","verdict":"wrong","evidence":"Overstated","state":"open"},
            {"id":"effort","verdict":"supported","evidence":"Fine","state":"reverted"}]);
        let data = json!({"annotations":notes});
        let mut out = json!({"findings":[{"id":"x"}],"annotations":[
            {"id":"item.a","verdict":"supported","evidence":"Now covers sessions","finding":""},
            {"id":"absence.flag","verdict":"unsupported","evidence":"b.rs:9 also reads it","finding":""}]});
        recheck(&mut out, &data).unwrap();
        let checked = &out["checked"];
        assert_eq!(checked[0]["state"], "aligned");
        assert_eq!(checked[0]["response"], "changed");
        assert_eq!(checked[1]["state"], "open");
        assert_eq!(checked[1]["response"], "kept");
        assert_eq!(checked[1]["reason"], "Only a.rs:3 reads it");
        assert_eq!(checked[1]["recheck"]["evidence"], "b.rs:9 also reads it");
        assert_eq!(checked[2]["state"], "open");
        assert!(checked[2]["recheck"].is_null());
        assert_eq!(checked[3]["state"], "reverted");
        assert_eq!(out["findings"], json!([]));
        // Verdicts on undisputed claims, repeats and unevidenced verdicts
        // are ignored. The claims they name keep their state.
        let mut stray = json!({"annotations":[
            {"id":"takeaway","verdict":"wrong","evidence":"Fine"},
            {"id":"item.a","verdict":"supported","evidence":"One"},
            {"id":"item.a","verdict":"wrong","evidence":"Two"},
            {"id":"absence.flag","verdict":"supported","evidence":" "}]});
        recheck(&mut stray, &data).unwrap();
        assert!(
            stray["checked"]
                .as_array()
                .unwrap()
                .iter()
                .all(|n| n["recheck"].is_null())
        );
        assert_eq!(stray["checked"][0]["state"], "changed");
        assert_eq!(stray["annotations"].as_array().unwrap().len(), 4);
    }

    fn disputed() -> V {
        json!({
            "contested":[{"id":"kept","audit":{"action":"strike","evidence":"Guarded upstream"}},
                {"id":"struck","audit":{"action":"strike","evidence":"Dead code"}},
                {"id":"argued","audit":{"action":"strike","evidence":"Intentional"}}],
            "missed":[{"id":"real","evidence":"Leak"},{"id":"noise","evidence":"Slow path"},
                {"id":"unsure","evidence":"Race"}]})
    }

    #[test]
    fn alignment_derives_outcomes_from_both_positions() {
        let data = disputed();
        let position = |id: &str, stance: &str, evidence: &str| json!({"id":id,"stance":stance,"evidence":evidence});
        let mut defence = json!({"findings":[],"positions":[
            position("kept","defend","The guard was removed at src/auth.rs:12"),
            position("struck","concede","Agreed, unreachable"),
            position("argued","defend","See `src/api.rs:40-44`, callers rely on it"),
            position("real","concede","Confirmed"),
            position("noise","defend","Bounded by src/cache.rs:8"),
            position("unsure","defend","Locked at src/queue.rs:91")]});
        defend(&mut defence, &data).unwrap();
        let outcome = |out: &V, id: &str| {
            out["outcomes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["id"] == id)
                .unwrap()["outcome"]
                .clone()
        };
        assert_eq!(outcome(&defence, "struck"), "strike");
        assert_eq!(outcome(&defence, "real"), "accepted");
        assert_eq!(outcome(&defence, "kept"), "open");
        let mut job = data.clone();
        job["outcomes"] = defence["outcomes"].clone();
        let ruling = |id: &str, verdict: &str| json!({"id":id,"verdict":verdict,"evidence":"Checked the cited lines"});
        let mut verdict = json!({"findings":[],"verdicts":[],"rulings":[
            ruling("kept","accept"),ruling("argued","maintain"),
            ruling("noise","accept"),ruling("unsure","maintain")]});
        rule(&mut verdict, &job).unwrap();
        assert_eq!(outcome(&verdict, "kept"), "restore");
        assert_eq!(outcome(&verdict, "struck"), "strike");
        assert_eq!(outcome(&verdict, "argued"), "open");
        assert_eq!(outcome(&verdict, "real"), "accepted");
        assert_eq!(outcome(&verdict, "noise"), "rejected");
        assert_eq!(outcome(&verdict, "unsure"), "open");
        let argued = verdict["outcomes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == "argued")
            .unwrap();
        assert_eq!(argued["resolved"], false);
        assert_eq!(argued["reviewer"]["stance"], "defend");
        assert_eq!(argued["auditor"]["verdict"], "maintain");
        // A defence without a ruling stays open. A ruling on an undefended
        // finding is ignored.
        let mut missing = verdict.clone();
        missing["rulings"] = json!([ruling("kept", "accept"), ruling("struck", "maintain")]);
        rule(&mut missing, &job).unwrap();
        assert_eq!(outcome(&missing, "kept"), "restore");
        assert_eq!(outcome(&missing, "struck"), "strike");
        assert_eq!(outcome(&missing, "noise"), "open");
        let unruled = missing["outcomes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == "noise")
            .unwrap();
        assert!(unruled["auditor"].is_null());
    }

    #[test]
    fn an_invalid_or_missing_position_leaves_only_that_dispute_open() {
        let data = disputed();
        let ids = ["kept", "struck", "argued", "real", "noise", "unsure"];
        let concede = |id: &str| json!({"id":id,"stance":"concede","evidence":"Agreed"});
        let mut all = json!({"findings":[],"positions":ids.map(concede)});
        defend(&mut all, &data).unwrap();
        assert!(
            all["outcomes"]
                .as_array()
                .unwrap()
                .iter()
                .all(|o| o["resolved"] == true)
        );
        let open = |out: &V| {
            out["outcomes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|o| o["resolved"] == false)
                .map(|o| o["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        // A defence without new path:line evidence does not count.
        let mut vague = all.clone();
        vague["positions"][0] =
            json!({"id":"kept","stance":"defend","evidence":"It is still a bug"});
        defend(&mut vague, &data).unwrap();
        assert_eq!(open(&vague), ["kept"]);
        let kept = vague["outcomes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["id"] == "kept")
            .unwrap();
        assert!(kept["reviewer"]["stance"].is_null() && kept["reviewer"]["evidence"].is_null());
        let mut short = all.clone();
        short["positions"].as_array_mut().unwrap().pop();
        short["positions"]
            .as_array_mut()
            .unwrap()
            .push(concede("elsewhere"));
        defend(&mut short, &data).unwrap();
        assert_eq!(open(&short), ["unsure"]);
        assert_eq!(short["outcomes"].as_array().unwrap().len(), 6);
        // Two answers for one dispute cancel out.
        let mut twice = all.clone();
        twice["positions"][1] = concede("kept");
        defend(&mut twice, &data).unwrap();
        assert_eq!(open(&twice), ["kept", "struck"]);
        assert!(cited("Read at src/a.rs:12."));
        assert!(!cited("see path:line or https://example.com:443 at 12:30"));
    }

    #[test]
    fn diagrams_belong_only_to_new_walkthroughs_and_corrections() {
        for lens in ["walkthrough", "correction"] {
            for format in [3, 4, 5] {
                let mut shape = json!({"required":[],"properties":{"findings":{"items":{"required":[],"properties":{}}}}});
                schema(&mut shape, &json!({"lens":lens}), format);
                assert_eq!(shape["properties"]["page"].is_object(), format == 5);
                let item = &shape["properties"]["items"]["items"];
                assert_eq!(
                    item["required"]
                        .as_array()
                        .unwrap()
                        .contains(&json!("diagram")),
                    format == 4
                );
            }
        }
    }

    #[test]
    fn new_lenses_declare_their_structured_fields() {
        for (lens, key) in [
            ("defence", "positions"),
            ("verdict", "rulings"),
            ("recheck", "annotations"),
            ("placement", "placements"),
        ] {
            let mut shape = json!({"required":[],"properties":{"findings":{"items":{"required":[],"properties":{}}}}});
            schema(&mut shape, &json!({"lens":lens}), 5);
            assert!(
                shape["required"].as_array().unwrap().contains(&json!(key)),
                "{lens}"
            );
        }
    }

    #[test]
    fn placement_moves_findings_onto_changed_lines_or_keeps_them_outside() {
        let evidence = json!({"patch":"diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1,3 @@\n one\n+two\n three\n"});
        let data = json!({"findings":[
            {"id":"near","path":"a.rs","line":3},
            {"id":"caller","path":"b.rs","line":9},
            {"id":"wrong","path":"a.rs","line":1}]});
        let mut out = json!({"findings":[],"placements":[
            {"id":"near","path":"a.rs","line":2,"outside":false,"evidence":"The new call at a.rs:2"},
            {"id":"caller","path":"b.rs","line":10,"outside":true,"evidence":"b.rs:10 still calls the old API"},
            {"id":"wrong","path":"a.rs","line":3,"outside":false,"evidence":"Context line a.rs:3"}]});
        validate(
            &mut out,
            &json!({"lens":"placement","data":data}),
            &evidence,
        )
        .unwrap();
        let by = |id: &str| {
            out["placements"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(
            (by("near")["state"].clone(), by("near")["line"].clone()),
            (json!("moved"), json!(2))
        );
        assert_eq!(
            (by("caller")["state"].clone(), by("caller")["line"].clone()),
            (json!("outside"), json!(10))
        );
        // A claimed changed line that is not one keeps the original citation.
        assert_eq!(
            (by("wrong")["state"].clone(), by("wrong")["line"].clone()),
            (json!("unplaced"), json!(1))
        );
        assert_eq!(by("wrong")["from"], json!({"path":"a.rs","line":1}));

        let mut partial = json!({"findings":[],"placements":[
            {"id":"near","path":"a.rs","line":2,"outside":false,"evidence":"a.rs:2"}]});
        partial["placements"].as_array_mut().unwrap().extend([
            json!({"id":"other","path":"a.rs","line":2,"outside":false,"evidence":"a.rs:2"}),
            json!({"id":"caller","path":"../x","line":2,"outside":true,"evidence":"x:2"}),
        ]);
        validate(
            &mut partial,
            &json!({"lens":"placement","data":data}),
            &evidence,
        )
        .unwrap();
        // An unasked or invalid placement is ignored. That finding keeps its
        // citation and posts in the review body.
        let states = partial["placements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["id"].as_str().unwrap(),
                    p["state"].as_str().unwrap(),
                    p["line"].as_u64().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            states,
            [
                ("caller", "unplaced", 9),
                ("near", "moved", 2),
                ("wrong", "unplaced", 1)
            ]
        );
        // Every validated finding records whether it can post inline.
        let mut review = json!({"findings":[
            {"id":"in","path":"a.rs","line":2,"cluster":""},
            {"id":"off","path":"a.rs","line":3,"cluster":""}]});
        validate(&mut review, &json!({"lens":null,"data":{}}), &evidence).unwrap();
        assert_eq!(review["findings"][0]["anchored"], true);
        assert_eq!(review["findings"][1]["anchored"], false);
    }
}
