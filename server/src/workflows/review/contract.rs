//! JS chooses the work. Reconstruct the claims a report can make from the
//! host's worker records, including the evidence each follow-up saw.
use super::*;

fn items(value: &V) -> impl DoubleEndedIterator<Item = &V> {
    value.as_array().into_iter().flatten()
}

// JSON.stringify serializes integral confidence scores such as 1.0 as 1.
fn js_numbers(value: &mut V) {
    match value {
        V::Array(a) => a.iter_mut().for_each(js_numbers),
        V::Object(o) => o.values_mut().for_each(js_numbers),
        V::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap();
            if f.fract() == 0.0 && f.abs() < (1u64 << 53) as f64 {
                *value = json!(f as i64);
            }
        }
        _ => (),
    }
}

// Use the digest of the full admitted job. The displayed data may be
// truncated and a program can itself send an object shaped like a digest.
fn check_input(step: &V, data: &V) -> Result<()> {
    let mut expected = json!({"role":step["role"],"task":step["task"],"data":data});
    js_numbers(&mut expected);
    if step["lens"].is_null() && step["input"] == hash(&expected) {
        return Ok(());
    }
    expected["lens"] = step["lens"].clone();
    ensure!(
        step["input"] == hash(&expected),
        "Changed input to {} {}",
        step["role"],
        step["lens"]
    );
    Ok(())
}

struct Record<'a>(&'a V);
impl Record<'_> {
    fn step(&self, role: &str, lens: &str) -> Option<&V> {
        // Failed retries cannot erase a completed audit or ruling. Keep
        // the latest attempt only when none of them succeeded.
        let mut failed = None;
        for step in items(&self.0["steps"])
            .rev()
            .filter(|s| s["role"] == role && s["lens"].as_str().unwrap_or("") == lens)
        {
            if step["state"] == "complete" {
                return Some(step);
            }
            failed.get_or_insert(step);
        }
        failed
    }
    fn output(&self, role: &str, lens: &str) -> &V {
        self.step(role, lens)
            .filter(|s| s["state"] == "complete")
            .map(|s| &s["output"])
            .unwrap_or(&V::Null)
    }
    fn follow(&self, role: &str, lens: &str, data: &V) -> Result<&V> {
        if let Some(step) = self.step(role, lens) {
            check_input(step, data)?;
        }
        Ok(self.output(role, lens))
    }

    fn audit(&self) -> Result<V> {
        let run = self.0;
        let structured = native(run);
        let reviewer = items(&run["steps"])
            .find(|s| s["state"] == "complete" && s["role"] == "reviewer" && core(s))
            .context("No completed review")?;
        let mut assessed = &reviewer["output"];
        if full(run) {
            let critic = self.output("critic", "");
            ensure!(critic.is_object(), "Missing critique");
            // An ordinary Full Review may also use a verifier after the audit.
            let verifier = if structured {
                self.step("verifier", "")
                    .filter(|s| s["state"] == "complete")
            } else {
                items(&run["steps"])
                    .take_while(|s| s["role"] != "auditor")
                    .filter(|s| s["role"] == "verifier" && core(s) && s["state"] == "complete")
                    .last()
            };
            assessed = if let Some(step) = verifier {
                check_input(step, critic)?;
                &step["output"]
            } else {
                critic
            };
        }
        let enabled = !structured || run["input"]["review_plan"]["audit"] == true;
        let mut audit = if enabled {
            ensure!(
                self.step("auditor", "").is_some(),
                "Missing independent audit"
            );
            self.follow("auditor", "", assessed)?.clone()
        } else {
            V::Null
        };
        if !structured {
            ensure!(audit.is_object(), "Missing audit evidence");
            return Ok(audit);
        }
        if audit.is_object() {
            audit["audit_status"] = "applied".into();
            self.align(&mut audit)?;
        } else {
            audit = assessed.clone();
            audit["audit_status"] = if enabled { "failed" } else { "disabled" }.into();
            audit["posture"] = if items(&audit["findings"])
                .any(|f| matches!(f["tier"].as_str(), Some("important" | "critical")))
            {
                "Changes requested"
            } else {
                "No blocking findings"
            }
            .into();
            audit["contested"] = json!([]);
            audit["missed"] = json!([]);
        }
        self.place(&mut audit)?;
        Ok(audit)
    }

    fn align(&self, audit: &mut V) -> Result<()> {
        let mut disputes = json!({"contested":audit["contested"],"missed":audit["missed"]});
        let defence = self.follow("reviewer", "defence", &disputes)?;
        if defence.is_null() {
            ensure!(
                self.step("auditor", "verdict").is_none(),
                "Ruling without defence"
            );
            return Ok(());
        }
        disputes["outcomes"] = defence["outcomes"].clone();
        let ruling = self.follow("auditor", "verdict", &disputes)?;
        let aligned = if ruling.is_null() { defence } else { ruling };
        for group in ["contested", "missed"] {
            let mut retained = vec![];
            for mut f in items(&audit[group].take()).cloned() {
                let o = items(&aligned["outcomes"])
                    .find(|o| o["id"] == f["id"] && o["group"] == group)
                    .context("Missing dispute outcome")?;
                f["alignment"] = json!({"outcome":o["outcome"],"resolved":o["resolved"],"reviewer":o["reviewer"],"auditor":o["auditor"]});
                if group == "contested" && o["resolved"] == true {
                    f["resolution"] = o["outcome"].clone();
                    f["resolved_by"] = "agents".into();
                }
                if group == "missed" && o["outcome"] == "accepted" {
                    f["origin"] = "audit".into();
                    audit["findings"]
                        .as_array_mut()
                        .context("Missing findings")?
                        .push(f);
                } else {
                    retained.push(f)
                }
            }
            audit[group] = V::Array(retained);
        }
        Ok(())
    }

    fn place(&self, audit: &mut V) -> Result<()> {
        let mut wanted = vec![];
        for group in ["findings", "contested", "missed"] {
            for f in items(&audit[group]).filter(|f| f["anchored"] == false) {
                wanted.push(json!({"id":f["id"],"tier":f["tier"],"path":f["path"],"line":f["line"],"body":f["body"],"evidence":f["evidence"]}));
            }
        }
        if wanted.is_empty() {
            return Ok(());
        }
        let placement = self.follow("reviewer", "placement", &json!({"findings":wanted}))?;
        for group in ["findings", "contested", "missed"] {
            for f in audit[group]
                .as_array_mut()
                .into_iter()
                .flatten()
                .filter(|f| f["anchored"] == false)
            {
                if let Some(p) = items(&placement["placements"]).find(|p| p["id"] == f["id"]) {
                    f["placement"] =
                        json!({"state":p["state"],"from":p["from"],"evidence":p["evidence"]});
                    f["path"] = p["path"].clone();
                    f["line"] = p["line"].clone();
                } else {
                    f["placement"] = json!({"state":"unplaced","from":{"path":f["path"],"line":f["line"]},"evidence":"The placement step did not finish."});
                }
            }
        }
        Ok(())
    }

    fn explanation(&self, audit: &V, mut ledger: V) -> Result<V> {
        let lens = if self.0["input"]["review_plan"]["page"] == "legacy" {
            "legacy"
        } else {
            "walkthrough"
        };
        let mut overview = self.output("explainer", lens).clone();
        let mut check = V::Null;
        let mut corrected = false;
        if overview.is_object() && self.0["input"]["review_plan"]["check"] == true {
            let mut original = claims(&overview, &ledger);
            let mut request = original.clone();
            request["audited"] = audit.clone();
            check = self.follow("verifier", "overview", &request)?.clone();
            original["corrections"] = check.clone();
            let mut replacement = self.follow("explainer", "correction", &original)?.clone();
            if replacement.is_object() {
                ensure!(check.is_object(), "Correction without a check");
                let fields = replacement.as_object_mut().context("Missing correction")?;
                let notes = fields
                    .remove("checked")
                    .context("Missing correction notes")?;
                let entries = fields
                    .remove("entries")
                    .context("Missing corrected entries")?;
                if let Some(o) = ledger.as_object_mut() {
                    o.insert("entries".into(), entries);
                    o.remove("summary");
                }
                overview = replacement;
                let mut request = claims(&overview, &ledger);
                request["annotations"] = notes.clone();
                request["audited"] = audit.clone();
                let recheck = self.follow("verifier", "recheck", &request)?;
                check["annotations"] = recheck.get("checked").cloned().unwrap_or(notes);
                let revised = |n: &V| n["state"] == "changed" || n["response"] == "changed";
                let changed =
                    |key: &str| items(&check["annotations"]).any(|n| n["id"] == key && revised(n));
                for item in overview["items"].as_array_mut().into_iter().flatten() {
                    item["corrected"] =
                        changed(&format!("item.{}", item["id"].as_str().unwrap_or_default()))
                            .into();
                }
                if ledger.is_object() {
                    ledger["corrected"] = items(&check["annotations"])
                        .any(|n| {
                            n["id"].as_str().is_some_and(|s| s.starts_with("ledger.")) && revised(n)
                        })
                        .into();
                }
                corrected = check["status"] == "applied"
                    && items(&check["annotations"]).any(revised)
                    && items(&check["annotations"]).all(|n| {
                        matches!(
                            n["state"].as_str(),
                            Some("supported" | "aligned" | "reverted")
                        )
                    });
            }
        }
        Ok(json!({"overview":overview,"ledger":ledger,"page_check":check,"corrected":corrected}))
    }
}

fn claims(overview: &V, ledger: &V) -> V {
    json!({"page":overview["page"],"items":overview["items"],"takeaway":overview["summary"],"absences":overview["absences"],
        "effort":overview["effort"],"reason":overview["reason"],"entries":ledger.get("entries").cloned().unwrap_or_else(||json!([]))})
}

pub(in crate::workflows) fn validate(run: &V, report: &V, saved: Option<&V>) -> Result<()> {
    let record = Record(run);
    let mut expected = if let Some(saved) = saved {
        record.explanation(&saved["audited"], saved["ledger"].clone())?
    } else {
        let audit = record.audit()?;
        if !native(run) {
            let mut expected = audit;
            js_numbers(&mut expected);
            ensure!(
                if full(run) {
                    &report["audited"]
                } else {
                    report
                } == &expected,
                "Report differs from the recorded audit"
            );
            return Ok(());
        }
        let mut details =
            record.explanation(&audit, record.output("explainer", "ledger").clone())?;
        details["verified"] = json!(full(run) && record.output("verifier", "").is_object());
        if full(run) {
            details["audited"] = audit;
        } else {
            details
                .as_object_mut()
                .unwrap()
                .extend(audit.as_object().context("Missing audit")?.clone());
        }
        details
    };
    js_numbers(&mut expected);
    ensure!(
        report == &expected,
        "Report differs from recorded audit, dispute or page evidence"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_requires_observed_work_and_grounds_each_finding() -> Result<()> {
        let mut run = json!({"manifest":{"output":"audit"},"steps":[]});
        let finding = json!({"id":"f1","path":"file","line":7,"body":"Impact","evidence":"line 7","tier":"critical"});
        let report = json!({"findings":[finding],"contested":[],"missed":[],"verdicts":[{"id":"f1","action":"keep"}]});
        assert!(validate(&run, &report, None).is_err());
        let review = json!({"findings":[finding]});
        let job = json!({"role":"auditor","task":"Check","data":review});
        run["steps"] = json!([
            {"role":"reviewer","state":"complete","output":review},
            {"role":"auditor","task":"Check","state":"complete","input":hash(&job),"output":report},
            {"role":"auditor","state":"failed"}
        ]);
        validate(&run, &report, None)?;
        for (field, value) in [
            ("body", json!("Invented")),
            ("line", json!(15)),
            ("tier", json!("nit")),
            ("resolution", json!("restore")),
        ] {
            let mut edited = report.clone();
            edited["findings"][0][field] = value;
            assert!(validate(&run, &edited, None).is_err(), "{field}");
        }
        for group in ["findings", "verdicts"] {
            let mut edited = report.clone();
            edited[group] = json!([]);
            assert!(validate(&run, &edited, None).is_err());
        }
        run["steps"][0]["output"]["findings"] = json!([]);
        assert!(validate(&run, &report, None).is_err());
        Ok(())
    }

    #[test]
    fn a_display_digest_cannot_substitute_for_the_disputed_evidence() {
        let mut data = json!({"contested":[{"confidence":1.0,"body":"x".repeat(5000)}]});
        let mut job = json!({"role":"reviewer","lens":"defence","task":"Check","data":data});
        job["data"]["contested"][0]["confidence"] = json!(1);
        let mut step =
            json!({"role":"reviewer","lens":"defence","task":"Check","input":hash(&job)});
        assert!(check_input(&step, &data).is_ok());
        job["data"] = json!({"digest":hash(&data),"omitted":true});
        step["input"] = json!(hash(&job));
        assert!(check_input(&step, &data).is_err());
        data["contested"] = json!([]);
        assert!(check_input(&step, &data).is_err());
    }
}
