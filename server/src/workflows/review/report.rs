//! The reviewed findings in the run are canonical. Recompute the local
//! report and author-facing selection from them after every revision.
use super::*;
use options::TIERS;

pub(super) fn run(c: &Connection, id: &str) -> Result<V> {
    ensure!(uuid::Uuid::parse_str(id).is_ok(), "Invalid review id");
    let v = read(c, id)?;
    ensure!(
        v["id"] == id
            && v["regenerate"].is_null()
            && matches!(v["state"].as_str(), Some("complete" | "incomplete"))
            && v["report"].is_object()
            && matches!(v["program"].as_str(), Some("quick" | "full"))
            && v["input"]["review"].is_object()
            && v["fixture"] != true,
        "Open a finished Trails Review with a report"
    );
    Ok(v)
}

fn level(f: &V) -> usize {
    TIERS
        .iter()
        .position(|name| f["tier"] == *name)
        .unwrap_or(TIERS.len())
}

fn findings(audit: &V) -> Vec<V> {
    let mut rows = vec![];
    for group in ["findings", "contested", "missed"] {
        for original in audit[group].as_array().into_iter().flatten() {
            let mut entry = original.clone();
            entry["group"] = json!(group);
            rows.push(entry);
        }
    }
    rows.sort_by(|a, b| {
        level(a).cmp(&level(b)).then_with(|| {
            b["confidence"]
                .as_f64()
                .unwrap_or(0.5)
                .total_cmp(&a["confidence"].as_f64().unwrap_or(0.5))
        })
    });
    rows
}

fn select(rows: &mut [V], urgency: &str, max: u64, caps: &V) -> u64 {
    let last = match urgency {
        "hotfix" => 0,
        "fast" => 1,
        _ => 3,
    };
    let mut per = [0u64; 4];
    let mut total = 0;
    for f in rows {
        let tier = level(f);
        let cap = TIERS.get(tier).and_then(|&s| caps.get(s)).map_or(
            match tier {
                2 => Some(10),
                3 => Some(3),
                _ => None,
            },
            V::as_u64,
        );
        let reason = if f["group"] == "missed" {
            Some(if f["alignment"]["outcome"] == "rejected" {
                "Withdrawn on alignment"
            } else {
                "Auditor observation"
            })
        } else if f["group"] == "contested" && f["resolution"] != "restore" {
            Some(if f["resolution"] == "strike" {
                "Struck"
            } else {
                "Awaiting decision"
            })
        } else if f["pre_existing"] == true {
            Some("Pre-existing")
        } else if f["draft"] == false {
            Some("Excluded by reviewer")
        } else if tier > last {
            Some("Outside urgency")
        } else if cap.is_some_and(|n| per[tier] >= n) {
            Some("Tier limit")
        } else if tier > 1 && total >= max {
            Some("Comment limit")
        } else {
            per[tier] += 1;
            total += 1;
            None
        };
        f["excluded"] = json!(reason);
        f["in_draft"] = json!(reason.is_none());
    }
    total
}

fn coverage(v: &V) -> Vec<V> {
    v["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|step| core(step) && step["role"] != "auditor")
        .map(|step| {
            let summary = step["output"]["summary"].as_str().unwrap_or_default();
            let mut excerpt = summary.chars().take(1500).collect::<String>();
            if excerpt.len() < summary.len() {
                excerpt.push_str("… See the run step for details.");
            }
            let gaps = step["output"]["gaps"].as_array().map_or(0, Vec::len);
            json!({"gaps":gaps, "escalate":step["output"]["escalate"]==true, "name":step["lens"].as_str().or_else(|| step["role"].as_str()),
                "state":step["state"],"summary":excerpt,
                "findings":step["output"]["findings"].as_array().map(Vec::len)})
        })
        .collect()
}

fn step_name(step: &V) -> String {
    match (step["role"].as_str(), step["lens"].as_str()) {
        (Some("explainer"), Some("ledger")) => "Behavior ledger".into(),
        (Some("explainer"), Some("correction")) => "Overview correction".into(),
        (Some("explainer"), _) => "Overview".into(),
        (Some("verifier"), Some("overview")) => "Overview check".into(),
        (Some("verifier"), Some("recheck")) => "Overview recheck".into(),
        (Some("reviewer"), Some("defence")) => "Reviewer defence".into(),
        (Some("auditor"), Some("verdict")) => "Auditor ruling".into(),
        (_, Some(lens)) => lens.into(),
        (Some(role), None) => role.into(),
        _ => "Step".into(),
    }
}

fn consequence(step: &V) -> &'static str {
    match (step["role"].as_str(), step["lens"].as_str()) {
        (Some("explainer"), Some("ledger")) => "Removed guarantees are not traced.",
        (Some("explainer"), Some("correction")) => "Disputed overview claims stay open as written.",
        (Some("explainer"), _) => "The walkthrough is unavailable.",
        (Some("verifier"), Some("overview")) => "Overview claims are not checked.",
        (Some("verifier"), Some("recheck")) => {
            "Revised and kept overview claims are not rechecked."
        }
        (Some("reviewer" | "auditor"), _) => "The disputed findings stay open for your decision.",
        _ => "",
    }
}

fn finished(step: &V) -> bool {
    step["state"] == "complete"
}

// Snapshot gaps and failed core steps explain an incomplete review. Worker
// notes and optional steps stay visible without changing its state.
fn gaps(v: &V) -> (Vec<V>, Vec<V>, Vec<V>) {
    let steps = v["steps"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut gaps = v["snapshot"]["gaps"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut optional = vec![];
    for step in steps.iter().filter(|s| !finished(s)) {
        let name = step_name(step);
        let state = step["state"].as_str().unwrap_or("unfinished");
        if core(step) {
            gaps.push(json!(format!("{name} {state}")));
        } else {
            let error = step["error"]
                .as_str()
                .and_then(|e| e.lines().next())
                .map(|e| e.chars().take(160).collect::<String>())
                .filter(|e| !e.trim().is_empty())
                .map(|e| format!(" {e}."))
                .unwrap_or_default();
            optional.push(json!(
                format!("{name} {state}.{error} {}", consequence(step))
                    .trim_end()
                    .to_owned()
            ));
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let notes = steps
        .iter()
        .flat_map(|s| s["output"]["gaps"].as_array().into_iter().flatten())
        .filter_map(V::as_str)
        .map(str::trim)
        .filter(|g| !g.is_empty() && seen.insert(g.to_lowercase()))
        .map(|g| json!(g))
        .collect();
    (gaps, notes, optional)
}

fn effort(overview: &V) -> Option<&str> {
    let mut lines = overview.as_str()?.lines();
    while let Some(line) = lines.next() {
        if line.trim().eq_ignore_ascii_case("## Review effort") {
            return lines
                .map(str::trim)
                .find(|s| !s.is_empty() && !s.starts_with("## "));
        }
    }
    None
}

// Selection and explicit human adjudication do not rewrite the audited claim.
fn content(f: &V) -> String {
    hash(&json!([
        f["id"],
        f["path"],
        f["line"],
        f["tier"],
        f["body"],
        f["evidence"]
    ]))
}

pub(in crate::workflows) fn project(v: &V) -> V {
    let plan = v.get("report_plan").unwrap_or(&v["input"]["review_plan"]);
    let report = &v["report"];
    let audit = report.get("audited").unwrap_or(report);
    let options = &v["input"]["review"];
    let settings = &v["review_settings"];
    let urgency = settings["urgency"]
        .as_str()
        .or_else(|| options["urgency"].as_str())
        .unwrap_or("standard");
    let max = settings["max_comments"]
        .as_u64()
        .or_else(|| options["max_comments"].as_u64())
        .unwrap_or(20);
    let mut rows = findings(audit);
    let total = select(&mut rows, urgency, max, &options["per_tier_caps"]);
    for f in &mut rows {
        f["dispute"] = dispute(f);
        if let Some(status) = placement(f) {
            f["placement"]["status"] = json!(status);
        }
    }
    let mut blockers = vec![];
    if v["pin"]["replay"] == true || options["at_head"].is_string() {
        blockers.push("Replay is local only");
    }
    if v["pin"]["closed"] == true {
        blockers.push("Closed pull request");
    }
    if v["stale"] != false {
        blockers.push("PR changed or freshness unknown");
    }
    let mut stale_audit = false;
    if v["program"] == "quick" && audit["audit_status"] == "applied" {
        // The successful auditor step is immutable, even on reports edited
        // by older clients. Never learn a baseline from the editable copy.
        let original = v["steps"].as_array().and_then(|steps| {
            steps.iter().rev().find(|step| {
                step["role"] == "auditor" && step["lens"].is_null() && step["state"] == "complete"
            })
        });
        for f in &mut rows {
            if f["group"] == "missed" {
                continue;
            }
            // A raised finding both agents accepted keeps its audited text.
            let group = if f["origin"] == "audit" {
                "missed"
            } else {
                f["group"].as_str().unwrap_or_default()
            };
            let changed = original
                .and_then(|step| step["output"][group].as_array())
                .and_then(|group| group.iter().find(|item| item["id"] == f["id"]))
                .is_none_or(|audited| content(audited) != content(f));
            f["audit_stale"] = json!(changed);
            stale_audit |= changed;
        }
        if rows
            .iter()
            .any(|f| f["audit_stale"] == true && f["in_draft"] == true)
        {
            blockers.push("Quick finding changed after audit. Restore the audited content, exclude it or run a new review");
        }
    }
    if v["program"] == "quick" && audit["audit_status"] != "applied" {
        blockers.push("Quick review needs a completed independent audit");
    }
    if v["program"] == "full" && report["verified"] != true {
        blockers.push("Verification did not finish");
    }
    if rows.iter().any(|f| {
        f["group"] == "contested"
            && (level(f) <= 1
                || matches!(f["original_tier"].as_str(), Some("critical" | "important")))
            && f["resolution"].is_null()
    }) {
        blockers.push("Restore or strike disputed critical and important findings");
    }
    if total == 0 {
        blockers.push("No selected comments at this urgency");
    }
    if !v["review_delivery"].is_null() {
        blockers.push("This review has already been sent or needs reconciliation");
    }
    let mut counts = [0; 4];
    for f in &rows {
        if f["pre_existing"] != true
            && (f["group"] == "findings" || f["resolution"] == "restore")
            && level(f) < 4
        {
            counts[level(f)] += 1;
        }
    }
    // Only disputes the agents could not align need the user.
    let posture = if v["state"] == "incomplete" {
        "Incomplete review"
    } else if rows.iter().any(unaligned) {
        "Needs adjudication"
    } else if counts[0] > 0 || counts[1] > 0 {
        "Changes requested"
    } else {
        "No blocking findings"
    };
    let summary = evaluation::summary(v);
    let overview = &report["overview"];
    let effort = overview["effort"]
        .as_str()
        .map(|level| {
            format!(
                "{level} - {}",
                overview["reason"].as_str().unwrap_or_default()
            )
        })
        .or_else(|| effort(&overview["summary"]).map(str::to_owned));
    let deep = v["program"] == "quick"
        && effort
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().starts_with("deep"));
    let coverage = coverage(v);
    let escalate =
        audit["escalate"] == true || deep || coverage.iter().any(|step| step["escalate"] == true);
    let votes = audit["verdicts"].as_array().into_iter().flatten();
    let tally = |action: &str| {
        votes
            .clone()
            .filter(|vote| vote["action"] == action)
            .count()
    };
    // Recompute themes after adjudication. Draft-only limits never affect a
    // local assessment, and a single surviving issue no longer forms a group.
    let mut themes = std::collections::BTreeMap::<&str, usize>::new();
    for f in &rows {
        if (f["group"] == "findings" || f["resolution"] == "restore")
            && f["pre_existing"] != true
            && let Some(theme) = f["cluster"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            *themes.entry(theme).or_default() += 1;
        }
    }
    themes.retain(|_, count| *count > 1);
    let mut view = json!({
        "id":v["id"],"revision":v["revision"],"target":v["target"],"program":v["program"],"profile":v["profile"],
        "head":v["pin"]["head"],"base":v["pin"]["base"],"comparison":v["pin"]["comparison"],
        "replay":v["pin"]["replay"]==true,"delta":v["delta"],"state":v["state"],"stale":v["stale"],
        "posture":posture,"summary":audit["summary"],"escalate":escalate,
        "title":v["snapshot"]["title"],"census":v["snapshot"]["census"],"ci_annotations":v["snapshot"]["ci_annotations"],
        "effort":effort,"coverage":coverage,
        "votes":{"kept":tally("keep"),"strengthened":tally("strengthen"),"lowered":tally("down_tier"),
            "contested":tally("strike"),"raised":rows.iter().filter(|f| f["group"] == "missed" || f["origin"] == "audit").count()},
        "audit_status":if stale_audit {json!("stale")} else {audit["audit_status"].clone()},"verified":report["verified"],"auditor":v["routes"]["auditor"],
        "reviewer":v["routes"]["reviewer"],"overview":report["overview"]["summary"],
        "ledger":report["ledger"]["summary"],"page_check":report["page_check"],"corrected":report["corrected"],
        "page":plan["page"],"usage":summary,"findings":rows,
        "urgency":urgency,"max_comments":max,"prepare_draft":options["prepare_draft"]==true,
        "draft_total":total,"draft_blockers":blockers,"delivery":v["review_delivery"],
        "findings_edited":v["findings_edited"]==true
    });
    let (coverage_gaps, notes, optional) = gaps(v);
    view["coverage_gaps"] = json!(coverage_gaps);
    view["coverage_notes"] = json!(notes);
    view["optional_failures"] = json!(optional);
    let rows = view["findings"].as_array().unwrap();
    let agreed = rows
        .iter()
        .filter(|f| f["alignment"]["resolved"] == true && f["resolved_by"] != "user")
        .count();
    let unresolved = rows.iter().filter(|f| unaligned(f)).count();
    view["alignment"] = json!({"agreed":agreed,"open":unresolved});
    view["diff_base"] = v["snapshot"]["diff_base"].clone();
    view["candidate_total"] = v["snapshot"]["candidate_total"].clone();
    view["entries"] = report["ledger"]["entries"].clone();
    view["absences"] = overview["absences"].clone();
    view["items"] = overview["items"].clone();
    if overview["page"].is_object() {
        view["presentation"] = json!({"page":overview["page"],"items":overview["items"],
            "summary":overview["summary"],"reason":overview["reason"],"effort":overview["effort"],
            "absences":overview["absences"]});
        // Keep the Markdown evidence export and diff anchors available for
        // clients that don't display the overview page.
        for item in view["items"].as_array_mut().into_iter().flatten() {
            let citation = item["refs"][0].clone();
            item["path"] = citation["path"].clone();
            item["line"] = json!(
                citation["lines"]
                    .as_str()
                    .and_then(|s| s.split('-').next()?.parse::<u64>().ok())
                    .unwrap_or(0)
            );
            item["raised_by"] = item["already_raised"]["by"].clone();
        }
    }
    view["cluster"] = json!(themes);
    view["counts"] = json!(counts);
    view["ledger_corrected"] = json!(report["ledger"]["corrected"] == true);
    view["ledger_requested"] = json!(plan["ledger"] == true);
    view["page_status"] = if plan["check"] != true {
        json!("disabled")
    } else if !report["page_check"].is_object() {
        json!("failed")
    } else {
        report["page_check"]
            .get("status")
            .cloned()
            .unwrap_or(json!("items only"))
    };
    view["check_requested"] = json!(plan["check"] == true);
    view["overview_requested"] = json!(plan["overview"] == true);
    if let Err(e) = draft::payload(&view) {
        view["draft_blockers"]
            .as_array_mut()
            .unwrap()
            .push(json!(e.to_string()));
    }
    view
}

// Where a finding posts. Only a finding on an added line posts inline. The
// report, export and native client all show this same text.
fn placement(f: &V) -> Option<String> {
    let placed = &f["placement"];
    let from = &placed["from"];
    let status = if f["context"].is_string() {
        if placed["state"] != "moved" {
            return None;
        }
        format!(
            "Moved to this changed line from {}:{}",
            from["path"].as_str().unwrap_or_default(),
            from["line"]
        )
    } else if placed["state"] == "outside" {
        "Outside the diff · the reviewer confirmed it is about unchanged code · posts in the review body".to_owned()
    } else {
        "Not on a changed line · posts in the review body".to_owned()
    };
    Some(
        match placed["evidence"].as_str().filter(|s| !s.trim().is_empty()) {
            Some(evidence) => format!("{status} · {evidence}"),
            None => status,
        },
    )
}

// Who settled a disputed finding, and both agents' positions on it. The
// report, export and native client all show this same text.
fn dispute(f: &V) -> V {
    let text = |v: &V| v.as_str().unwrap_or_default().to_owned();
    let record = &f["alignment"];
    let missed = f["group"] == "missed" || f["origin"] == "audit";
    let status = match (f["resolution"].as_str(), f["resolved_by"].as_str()) {
        (Some(choice @ ("restore" | "strike")), by) => Some(format!(
            "{} · {}",
            if choice == "restore" {
                "Restored"
            } else {
                "Struck"
            },
            match by {
                Some("user") => "your decision",
                Some("agents") => "reviewer and auditor agree",
                _ => "decided",
            }
        )),
        _ => match record["outcome"].as_str() {
            Some("accepted") => Some("Raised by the auditor · reviewer agrees".to_owned()),
            Some("rejected") => {
                Some("Withdrawn · reviewer and auditor agree it is not a defect".to_owned())
            }
            Some("open") if record["reviewer"]["stance"].is_null() => {
                Some("Unresolved · the reviewer gave no valid position".to_owned())
            }
            Some("open") if record["auditor"].is_null() => Some(
                "Unresolved · the auditor did not rule on the defence. The defence is below."
                    .to_owned(),
            ),
            Some("open") => Some(
                "Unresolved · reviewer and auditor disagree. Both positions are below.".to_owned(),
            ),
            _ => None,
        },
    };
    let mut positions = vec![];
    if record["reviewer"]["evidence"].is_string() {
        let name = match (missed, record["reviewer"]["stance"].as_str()) {
            (false, Some("defend")) => "Reviewer defence",
            (false, _) => "Reviewer concedes",
            (true, Some("defend")) => "Reviewer rejects",
            (true, _) => "Reviewer agrees",
        };
        positions.push(json!({"name":name,"evidence":text(&record["reviewer"]["evidence"])}));
    }
    if record["auditor"]["evidence"].is_string() {
        let name = match (missed, record["auditor"]["verdict"].as_str()) {
            (false, Some("accept")) => "Auditor accepts the defence",
            (true, Some("accept")) => "Auditor withdraws",
            _ => "Auditor maintains",
        };
        positions.push(json!({"name":name,"evidence":text(&record["auditor"]["evidence"])}));
    }
    if status.is_none() && positions.is_empty() {
        return V::Null;
    }
    json!({"status":status,"positions":positions})
}

/// A dispute neither agent conceded, or one that was never aligned.
fn unaligned(f: &V) -> bool {
    match f["group"].as_str() {
        Some("missed") => f["alignment"]["outcome"] != "rejected",
        Some("contested") => f["resolution"].is_null(),
        _ => false,
    }
}

fn edit(v: &mut V, q: &V) -> Result<()> {
    ensure!(
        v["revision"] == q["revision"],
        "Report changed. Reopen it first."
    );
    ensure!(
        !matches!(
            v["review_delivery"]["state"].as_str(),
            Some("sending" | "unknown")
        ),
        "Reconcile the pending review first"
    );
    let mut changed = false;
    if let Some(urgency) = q.get("urgency") {
        ensure!(
            matches!(urgency.as_str(), Some("hotfix" | "fast" | "standard")),
            "Invalid urgency"
        );
        v["review_settings"]["urgency"] = urgency.clone();
        changed = true;
    }
    if let Some(n) = q.get("max_comments") {
        v["review_settings"]["max_comments"] = json!(options::budget(n)?);
        changed = true;
    }
    if let Some(id) = q["finding"].as_str() {
        let full = v["program"] == "full";
        let a = if full {
            &mut v["report"]["audited"]
        } else {
            &mut v["report"]
        };
        let group = ["findings", "contested"]
            .into_iter()
            .find(|key| {
                a[*key]
                    .as_array()
                    .is_some_and(|fs| fs.iter().any(|f| f["id"] == id))
            })
            .context("Unknown finding or local auditor observation")?;
        let item = a[group]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f["id"] == id)
            .unwrap();
        let mut correction = false;
        for field in [
            "body",
            "tier",
            "draft",
            "resolution",
            "evidence",
            "pre_existing",
        ] {
            let Some(value) = q.get(field) else { continue };
            ensure!(
                match field {
                    "body" | "evidence" => value.as_str().is_some_and(|s| !s.trim().is_empty()
                        && s.len() <= 8192
                        && !s.contains('\0')),
                    "tier" => value.as_str().is_some_and(|s| TIERS.contains(&s)),
                    "resolution" =>
                        group == "contested" && matches!(value.as_str(), Some("restore" | "strike")),
                    _ => value.is_boolean(),
                },
                "Invalid {field}"
            );
            if field == "tier" && item["original_tier"].is_null() {
                item["original_tier"] = item["tier"].clone();
            }
            // The user's restore or strike overrides the agents' alignment.
            let overrides = field == "resolution" && item["resolved_by"] != "user";
            if item[field] != *value || overrides {
                correction |= field != "draft";
                item[field] = value.clone();
                changed = true;
            }
            if overrides {
                item["resolved_by"] = json!("user");
            }
        }
        if correction {
            v["findings_edited"] = json!(true);
            let projection = project(v);
            let a = if full {
                &mut v["report"]["audited"]
            } else {
                &mut v["report"]
            };
            a["posture"] = projection["posture"].clone();
        }
    }
    ensure!(changed, "No review edits supplied");
    Ok(())
}

/// Upgrade the presentation of an older export in memory only. Keep the
/// original if its underlying run or a usable new projection is unavailable.
pub(in crate::workflows) fn display_html(c: &Connection, id: &str, saved: String) -> String {
    if !saved.contains(render::VERSION)
        && let Ok(v) = run(c, id)
        && let Ok(mut view) = rendered(&v)
        && let V::String(html) = view["html"].take()
        && html.len() <= 2_800_000
    {
        return html;
    }
    saved
}

pub(in crate::workflows) fn rendered(v: &V) -> Result<V> {
    let mut view = project(v);
    let reason = match render::report(&view) {
        Ok((md, html)) => {
            view["markdown"] = V::String(md);
            view["html"] = V::String(html);
            if view.to_string().len() <= 2_800_000 {
                return Ok(view);
            }
            "Rendered report exceeds the response limit".to_string()
        }
        Err(error) => format!("Could not render overview. {error}"),
    };
    view["draft_blockers"]
        .as_array_mut()
        .unwrap()
        .push(json!(reason));
    view["warning"] = V::String(reason);
    view["html"] = V::Null;
    view["markdown"] = json!(render::fallback(&view));
    Ok(view)
}

pub(in crate::workflows) fn handle(root: &Path, q: &V) -> Result<V> {
    let id = q["id"].as_str().context("Choose a review")?;
    let mut c = db(root)?;
    let mut v = run(&c, id)?;
    match q["action"].as_str() {
        Some("review_report") => rendered(&v),
        Some("review_edit") => {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            v = run(&tx, id)?;
            edit(&mut v, q)?;
            write(&tx, &mut v)?;
            let mut view = rendered(&v)?;
            tx.commit()?;
            if let Err(e) = publish(root, id) {
                view["warning"] = json!(format!("Local export unavailable: {e}"));
            }
            Ok(view)
        }
        Some("review_preview_draft" | "review_post" | "review_reconcile") => {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(draft::handle(root, q, &v))
        }
        _ => bail!("Unknown Review action"),
    }
}

pub(in crate::workflows) fn publish(root: &Path, id: &str) -> Result<()> {
    let c = db(root)?;
    let v = read(&c, id)?;
    if !v["report"].is_object()
        || !matches!(v["program"].as_str(), Some("quick" | "full"))
        || v["fixture"] == true
    {
        return Ok(());
    }
    let v = run(&c, id)?;
    let view = rendered(&v)?;
    render::save(root, &v, &view)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn broken_renderer_preserves_readable_findings_and_blocks_a_draft() {
        let run = json!({"program":"quick","target":"org/repo#3","stale":false,
            "pin":{"head":"a".repeat(40),"comparison":"invalid"},
            "report":{"audit_status":"applied","overview":{"summary":"## Review effort\nDeep - many callers"},
            "findings":[{"id":"hot","tier":"critical","body":"Fix","path":"a","line":1}]}});
        let view = rendered(&run).unwrap();
        assert!(view["html"].is_null());
        assert!(view["markdown"].as_str().unwrap().contains("Fix"));
        assert!(
            view["draft_blockers"]
                .to_string()
                .contains("Could not render overview")
        );
        assert_eq!(view["escalate"], true);
    }
    #[test]
    fn budget_exempts_serious_defects_and_never_sends_private_observations() {
        let mut rows = findings(&json!({
            "findings":[{"id":"nit","tier":"nit"},{"id":"important","tier":"important"},
                {"id":"critical","tier":"critical"},{"id":"pre","tier":"critical","pre_existing":true},
                {"id":"manual","tier":"important","draft":false}],
            "missed":[{"id":"local","tier":"critical"}],
            "contested":[{"id":"dispute","tier":"important"},{"id":"restored","tier":"important","resolution":"restore"}]
        }));
        assert_eq!(select(&mut rows, "standard", 1, &V::Null), 3);
        let sent = rows
            .iter()
            .filter(|f| f["in_draft"] == true)
            .map(|f| f["id"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(sent, ["critical", "important", "restored"]);
        assert_eq!(select(&mut rows, "standard", 20, &json!({"nit":0})), 3);
        assert_eq!(select(&mut rows, "hotfix", 20, &V::Null), 1);
        assert_eq!(select(&mut rows, "standard", 20, &V::Null), 4);
    }

    #[test]
    fn urgency_does_not_hide_an_unresolved_dispute() {
        let mut v = json!({"id":"one","pin":{"head":"a".repeat(40)},"revision":1,"state":"complete","stale":false,
            "program":"quick","input":{"review":{"urgency":"hotfix"}},
            "report":{"audit_status":"applied","findings":[{"id":"hot","tier":"critical","body":"Fix","path":"a","line":1}],
                "contested":[{"id":"one","tier":"important","path":"a","line":1,"body":"Question"}]}});
        v["steps"] = json!([{"state":"complete","role":"auditor","output":v["report"]}]);
        assert_eq!(project(&v)["draft_blockers"].as_array().unwrap().len(), 1);
        edit(&mut v, &json!({"revision":1,"finding":"one","tier":"nit"})).unwrap();
        assert_eq!(project(&v)["draft_blockers"].as_array().unwrap().len(), 1);
        edit(
            &mut v,
            &json!({"revision":1,"finding":"one","resolution":"restore"}),
        )
        .unwrap();
        let view = project(&v);
        assert_eq!(view["draft_blockers"], json!([]));
        assert_eq!(view["draft_total"], 1);
        assert_eq!(view["findings"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn placed_findings_post_inline_or_in_the_body_without_blocking_the_draft() {
        let finding = |id: &str, line: u64, context: V, placement: V| {
            json!({"id":id,"tier":"important","path":"a.rs","line":line,"body":id,"evidence":"e",
                "context":context,"placement":placement})
        };
        let findings = json!([
            finding(
                "moved",
                2,
                json!("> 2 two"),
                json!({"state":"moved",
                "from":{"path":"a.rs","line":3},"evidence":"The call starts at a.rs:2"})
            ),
            finding(
                "caller",
                9,
                V::Null,
                json!({"state":"outside",
                "from":{"path":"a.rs","line":9},"evidence":"a.rs:9 still calls the old API"})
            ),
            finding("inline", 2, json!("> 2 two"), V::Null),
        ]);
        let mut v = json!({"id":"one","pin":{"head":"a".repeat(40),"comparison":"b".repeat(40)},
            "revision":1,"state":"complete","stale":false,"target":"org/repo#3",
            "program":"quick","input":{"review":{}},
            "report":{"audit_status":"applied","findings":findings,"contested":[],"missed":[]}});
        v["steps"] = json!([{"state":"complete","role":"auditor","output":v["report"]}]);
        let view = project(&v);
        assert_eq!(view["posture"], "Changes requested");
        assert_eq!(view["draft_blockers"], json!([]));
        let status = |id: &str| {
            view["findings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["id"] == id)
                .unwrap()["placement"]["status"]
                .clone()
        };
        assert_eq!(
            status("moved"),
            "Moved to this changed line from a.rs:3 · The call starts at a.rs:2"
        );
        assert!(
            status("caller")
                .as_str()
                .unwrap()
                .starts_with("Outside the diff")
        );
        assert!(status("inline").is_null());
        // The finding about unchanged code posts in the body, the others inline.
        let payload = draft::payload(&view).unwrap();
        assert_eq!(payload["comments"].as_array().unwrap().len(), 2);
        assert!(
            payload["body"]
                .as_str()
                .unwrap()
                .contains("`a.rs:9` **[important]** caller")
        );
    }

    #[test]
    fn an_unanswered_dispute_says_which_agent_gave_no_position() {
        let open = |reviewer: V, auditor: V| {
            dispute(
                &json!({"group":"contested","alignment":{"outcome":"open","resolved":false,
                "reviewer":reviewer,"auditor":auditor}}),
            )
        };
        let silent = open(json!({"stance":null,"evidence":null}), V::Null);
        assert_eq!(
            silent["status"],
            "Unresolved · the reviewer gave no valid position"
        );
        assert_eq!(silent["positions"], json!([]));
        let unruled = open(
            json!({"stance":"defend","evidence":"Still reachable at a.rs:4"}),
            V::Null,
        );
        assert!(
            unruled["status"]
                .as_str()
                .unwrap()
                .starts_with("Unresolved · the auditor did not rule")
        );
        assert_eq!(unruled["positions"][0]["name"], "Reviewer defence");
    }

    fn aligned(outcome: &str, resolved: bool) -> V {
        json!({"outcome":outcome,"resolved":resolved,
            "reviewer":{"stance":"defend","evidence":"Still reachable at a.rs:4"},
            "auditor":{"verdict":if resolved {"accept"} else {"maintain"},"evidence":"Guard at a.rs:2"}})
    }

    fn disputed(contested: V, missed: V, findings: V) -> V {
        let audited = findings
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["origin"] != "audit")
            .cloned()
            .collect::<Vec<_>>();
        let report = json!({"audit_status":"applied","findings":findings,"contested":contested,"missed":missed});
        json!({"id":"one","pin":{"head":"a".repeat(40),"comparison":"b".repeat(40)},"revision":1,
            "state":"complete","stale":false,"target":"org/repo#3",
            "program":"quick","input":{"review":{}},"report":report,
            "steps":[{"state":"complete","role":"auditor","output":{"findings":audited,
                "contested":contested,"missed":[{"id":"raised","tier":"important","path":"a","line":2,"body":"Leak"}]}}]})
    }

    #[test]
    fn agreed_disputes_need_no_adjudication_and_only_open_ones_block_a_draft() {
        let finding = |id: &str| json!({"id":id,"tier":"important","path":"a","line":1,"body":id});
        let restored = json!({"id":"restored","tier":"important","path":"a","line":1,"body":"restored",
            "resolution":"restore","resolved_by":"agents","alignment":aligned("restore",true)});
        let struck = json!({"id":"struck","tier":"important","path":"a","line":1,"body":"struck",
            "resolution":"strike","resolved_by":"agents","alignment":aligned("strike",true)});
        let rejected = json!({"id":"noise","tier":"important","path":"a","line":3,"body":"noise",
            "alignment":aligned("rejected",true)});
        let accepted = json!({"id":"raised","tier":"important","path":"a","line":2,"body":"Leak",
            "origin":"audit","alignment":aligned("accepted",true)});
        let mut v = disputed(
            json!([restored, struck]),
            json!([rejected]),
            json!([finding("kept"), accepted]),
        );
        let view = project(&v);
        assert_eq!(view["posture"], "Changes requested");
        assert_eq!(view["draft_blockers"], json!([]));
        assert_eq!(view["alignment"], json!({"agreed":4,"open":0}));
        let selected = |view: &V| {
            view["findings"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|f| f["in_draft"] == true)
                .map(|f| f["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        // An accepted auditor finding keeps its audited content and joins the draft.
        assert_eq!(selected(&view), ["kept", "raised", "restored"]);
        let noise = view["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == "noise")
            .unwrap();
        assert_eq!(noise["excluded"], "Withdrawn on alignment");
        assert_eq!(view["votes"]["raised"], 2);
        // A disagreement stays documented and is the only source of adjudication.
        let open = json!({"id":"argued","tier":"critical","path":"a","line":1,"body":"argued",
            "alignment":aligned("open",false)});
        v["report"]["contested"]
            .as_array_mut()
            .unwrap()
            .push(open.clone());
        v["steps"][0]["output"]["contested"] = v["report"]["contested"].clone();
        let view = project(&v);
        assert_eq!(view["posture"], "Needs adjudication");
        assert_eq!(view["alignment"]["open"], 1);
        assert_eq!(
            view["draft_blockers"],
            json!(["Restore or strike disputed critical and important findings"])
        );
        let (md, html) = render::report(&view).unwrap();
        for page in [&md, &html] {
            assert!(page.contains("reviewer and auditor disagree"));
            assert!(page.contains("Still reachable at a.rs:4") && page.contains("Guard at a.rs:2"));
            assert!(page.contains("reviewer and auditor agree"));
        }
        // The user's decision settles the disagreement and overrides the agents.
        edit(
            &mut v,
            &json!({"revision":1,"finding":"argued","resolution":"strike"}),
        )
        .unwrap();
        edit(
            &mut v,
            &json!({"revision":1,"finding":"restored","resolution":"strike"}),
        )
        .unwrap();
        let view = project(&v);
        assert_eq!(view["posture"], "Changes requested");
        assert_eq!(view["draft_blockers"], json!([]));
        assert_eq!(selected(&view), ["kept", "raised"]);
        let contested = &v["report"]["contested"];
        assert_eq!(contested[0]["resolved_by"], "user");
        assert_eq!(contested[2]["resolved_by"], "user");
        // Confirming an agreed outcome records the user's decision.
        edit(
            &mut v,
            &json!({"revision":1,"finding":"struck","resolution":"strike"}),
        )
        .unwrap();
        assert_eq!(v["report"]["contested"][1]["resolved_by"], "user");
    }

    #[test]
    fn worker_gaps_and_optional_failures_are_notes_not_coverage_gaps() {
        let mut v = disputed(json!([]), json!([]), json!([]));
        v["report"]["findings"] =
            json!([{"id":"hot","tier":"critical","body":"Fix","path":"a","line":1}]);
        v["steps"] = json!([
            {"state":"complete","role":"reviewer","output":{"summary":"Done","gaps":["Tests not run"," tests not run "],"findings":[]}},
            {"state":"complete","role":"auditor","output":{"findings":[{"id":"hot","tier":"critical","body":"Fix","path":"a","line":1}],"gaps":["No CI logs"]}},
            {"state":"failed","role":"explainer","lens":"correction","error":"Correction changed overview IDs\nmore"},
            {"state":"failed","role":"auditor","lens":"verdict","error":"Missing rulings"}]);
        let view = project(&v);
        assert_eq!(view["coverage_gaps"], json!([]));
        assert_eq!(
            view["coverage_notes"],
            json!(["Tests not run", "No CI logs"])
        );
        let optional = view["optional_failures"].to_string();
        assert!(optional.contains("Overview correction failed. Correction changed overview IDs."));
        assert!(optional.contains("Auditor ruling failed"));
        assert!(!optional.contains("more"));
        assert_eq!(view["posture"], "Changes requested");
        let (md, html) = render::report(&view).unwrap();
        for page in [&md, &html] {
            assert!(page.contains("Optional steps unavailable"));
            assert!(page.contains("Coverage notes (2)"));
            assert!(!page.contains("Coverage gaps"));
        }
        v["steps"][0]["state"] = json!("failed");
        v["snapshot"] = json!({"gaps":["CI incomplete"]});
        let view = project(&v);
        assert_eq!(
            view["coverage_gaps"],
            json!(["CI incomplete", "reviewer failed"])
        );
    }
}
