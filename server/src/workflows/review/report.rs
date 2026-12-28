//! The reviewed findings in the run are canonical. Recompute the local
//! report and author-facing selection from them after every revision.
use super::*;
use options::TIERS;

pub(super) fn run(c: &Connection, id: &str) -> Result<V> {
    ensure!(uuid::Uuid::parse_str(id).is_ok(), "Invalid review id");
    let v = read(c, id)?;
    ensure!(
        v["id"] == id
            && matches!(v["state"].as_str(), Some("complete" | "incomplete"))
            && v["report"].is_object()
            && matches!(v["program"].as_str(), Some("quick" | "full"))
            && v["input"]["review"].is_object()
            && v["fixture"] != true,
        "Open a finished Flock Review with a report"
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
            Some("Auditor observation")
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
        .filter(|step| {
            matches!(
                step["role"].as_str(),
                Some("reviewer" | "critic" | "verifier")
            ) && step["lens"] != "overview"
        })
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

pub(super) fn project(v: &V) -> V {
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
            steps
                .iter()
                .rev()
                .find(|step| step["role"] == "auditor" && step["state"] == "complete")
        });
        for f in &mut rows {
            if f["group"] == "missed" {
                continue;
            }
            let changed = original
                .and_then(|step| step["output"][f["group"].as_str()?].as_array())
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
    let posture = if v["state"] == "incomplete" {
        "Incomplete review"
    } else if rows
        .iter()
        .any(|f| f["group"] == "missed" || f["group"] == "contested" && f["resolution"].is_null())
    {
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
            "contested":tally("strike"),"raised":audit["missed"].as_array().map_or(0,Vec::len)},
        "audit_status":if stale_audit {json!("stale")} else {audit["audit_status"].clone()},"verified":report["verified"],"auditor":v["routes"]["auditor"],
        "reviewer":v["routes"]["reviewer"],"overview":report["overview"]["summary"],
        "ledger":report["ledger"]["summary"],"page_check":report["page_check"],"corrected":report["corrected"],
        "page":v["input"]["review_plan"]["page"],"usage":summary,"findings":rows,
        "urgency":urgency,"max_comments":max,"prepare_draft":options["prepare_draft"]==true,
        "draft_total":total,"draft_blockers":blockers,"delivery":v["review_delivery"],
        "findings_edited":v["findings_edited"]==true
    });
    view["diff_base"] = v["snapshot"]["diff_base"].clone();
    view["candidate_total"] = v["snapshot"]["candidate_total"].clone();
    view["entries"] = report["ledger"]["entries"].clone();
    view["absences"] = overview["absences"].clone();
    view["items"] = overview["items"].clone();
    view["cluster"] = json!(themes);
    view["counts"] = json!(counts);
    view["ledger_corrected"] = json!(report["ledger"]["corrected"] == true);
    let plan = &v["input"]["review_plan"];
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
            if item[field] != *value {
                correction |= field != "draft";
                item[field] = value.clone();
                changed = true;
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
}
