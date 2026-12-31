//! The preview and VM share a single resolved plan. The JS body never sees
//! provider credentials, raw shell commands or user-supplied source code.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const SOURCE: &str = include_str!("../../../../workflows/flock-review.js");
const LENSES: [&str; 5] = [
    "security",
    "correctness",
    "design",
    "tests",
    "observability",
];
pub(super) const TIERS: [&str; 4] = ["critical", "important", "recommended", "nit"];

pub(super) fn budget(value: &V) -> Result<u64> {
    value
        .as_u64()
        .filter(|n| (1..=100).contains(n))
        .context("Choose between 1 and 100 comments")
}

fn resolved(q: &V) -> Result<V> {
    let o = &q["input"]["review"];
    ensure!(
        o["no_codex"] != true || q["regenerate"].is_string(),
        "--no-codex never excluded Codex. Select a Claude-only profile to exclude Codex or use no_audit and no_page_check to skip checks."
    );
    let full = q["program"] == "full";
    for (key, v) in o.as_object().context("Missing review options")? {
        let ok = match key.as_str() {
            "no_ledger" | "no_page_check" | "no_codex" | "no_audit" | "prepare_draft"
            | "allow_closed" => v.is_boolean(),
            "page" => matches!(v.as_str(), Some("v2" | "legacy")),
            "urgency" => matches!(v.as_str(), Some("standard" | "fast" | "hotfix")),
            "max_comments" => budget(v).is_ok(),
            "per_tier_caps" => v.as_object().is_some_and(|caps| {
                caps.iter().all(|(tier, cap)| {
                    TIERS.contains(&tier.as_str())
                        && (cap.is_null() || cap.as_u64().is_some_and(|n| n <= 100))
                })
            }),
            "lenses" => v.as_array().is_some_and(|a| {
                let mut seen = BTreeSet::new();
                !a.is_empty()
                    && a.iter().all(|x| {
                        x.as_str()
                            .is_some_and(|s| LENSES.contains(&s) && seen.insert(s))
                    })
            }),
            "at_head" | "at_base" => sha(v).is_ok(),
            _ => false,
        };
        ensure!(ok, "Unknown or invalid review option {key}");
    }
    if o["at_base"].is_string() || o["at_head"].is_string() {
        ensure!(
            o["at_base"].is_string() && o["at_head"].is_string() && o["at_head"] != o["at_base"],
            "Replay needs distinct base and head SHAs"
        );
        ensure!(
            q["delta"] != true && o["prepare_draft"] != true,
            "Replay cannot post or use delta"
        );
    }
    let page = o["page"].as_str().unwrap_or("v2");
    let overview = o["urgency"] != "hotfix";
    let ledger = overview && page == "v2" && o["no_ledger"] != true;
    let check = overview && page == "v2" && o["no_page_check"] != true && o["no_codex"] != true;
    let audit = o["no_audit"] != true && o["no_codex"] != true;
    let lenses = o.get("lenses").cloned().unwrap_or_else(|| json!(LENSES));
    if q["regenerate"].is_string() {
        return Ok(json!({"format":5,"full":full,"page":"v2","overview":true,
            "regenerate":true,"ledger":ledger,"check":check}));
    }
    Ok(
        json!({"format":5,"full":full,"lenses":lenses,"page":page,"overview":overview,"ledger":ledger,"check":check,"audit":audit}),
    )
}

fn counts(plan: &V) -> BTreeMap<&'static str, u64> {
    let full = plan["full"] == true && plan["regenerate"] != true;
    let check = plan["check"] == true;
    let audit = plan["audit"] == true;
    let mut jobs = BTreeMap::new();
    // Aligning disputed findings takes at most one reviewer defence and one
    // auditor ruling. They run only when the audit contests or adds findings.
    // One reviewer placement runs only when a finding is off the changed lines.
    if plan["regenerate"] != true {
        jobs.insert(
            "reviewer",
            if full {
                plan["lenses"].as_array().unwrap().len() as u64
            } else {
                1
            } + u64::from(audit)
                + 1,
        );
    }
    if full {
        jobs.insert("critic", 1);
    }
    if audit {
        jobs.insert("auditor", 2);
    }
    if check || full {
        // The page check and, if the correction disputes it, one recheck.
        jobs.insert("verifier", u64::from(full) + 2 * u64::from(check));
    }
    if plan["overview"] == true {
        // Fresh reviews may need a ledger. Regeneration reuses that ledger
        // and instead reserves a single retry for page validation errors.
        // A separate correction requires an enabled page check.
        jobs.insert(
            "explainer",
            1 + u64::from(plan["ledger"] == true || plan["regenerate"] == true) + u64::from(check),
        );
    }
    jobs
}

/// Publish the checked default estimates from the exact admission plan. Older
/// clients may still display static defaults, but cannot bypass admission.
pub(in crate::workflows) fn estimates() -> Result<V> {
    let mut estimates = json!({"version":1});
    for depth in ["quick", "full"] {
        let plan = resolved(&json!({"program":depth,"input":{"review":{}}}))?;
        let jobs = counts(&plan);
        estimates[depth] = json!({"calls":jobs.values().sum::<u64>(),"roles":jobs});
    }
    Ok(estimates)
}

pub(in crate::workflows) fn roles(q: &V) -> Result<V> {
    Ok(json!(counts(&resolved(q)?).into_keys().collect::<Vec<_>>()))
}

pub(in crate::workflows) fn configure(run: &mut V, profile: &V) -> Result<()> {
    ensure!(
        run["fixture"] != true,
        "Choose a pull request for Trails Review"
    );
    let plan = resolved(run)?;
    ensure!(
        plan["regenerate"] == true || plan["audit"] == true || profile["require_diversity"] != true,
        "This profile requires an independent audit"
    );
    let mut planned = BTreeMap::new();
    let mut total = 0;
    for (role, n) in counts(&plan) {
        let provider = run["routes"][role]["provider"]
            .as_str()
            .context("Missing provider")?;
        *planned.entry(provider.to_owned()).or_insert(0u64) += n;
        total += n;
    }
    ensure!(
        total <= profile["calls"].as_u64().unwrap_or_default(),
        "Trails Review needs up to {total} calls including any dispute alignment, page correction and recheck. Increase the limit or reduce the review scope."
    );
    for (provider, count) in &planned {
        ensure!(
            profile["provider_calls"][provider]
                .as_u64()
                .is_none_or(|cap| cap >= *count),
            "Trails Review needs up to {count} {provider} calls. Check profile limits."
        );
    }
    if plan["regenerate"] == true {
        run["calls"] = json!(total);
        run["parallel"] = json!(1);
        run["provider_calls"] = json!(planned);
    }
    run["input"]["review_plan"] = plan;
    run["planned"] = json!(planned);
    run["expected_calls"] = json!(total);
    run["source"] = json!(SOURCE);
    run["definition"] = json!(definition(SOURCE));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reserve_the_correction_only_when_a_page_can_be_checked() {
        for (depth, options, calls) in [
            ("quick", json!({}), 10),
            ("full", json!({}), 16),
            ("quick", json!({"urgency":"hotfix"}), 5),
            (
                "full",
                json!({"lenses":["tests","design"],"no_audit":true,"page":"legacy"}),
                6,
            ),
            (
                "quick",
                json!({"no_page_check":true,"no_audit":true,"no_ledger":true}),
                3,
            ),
        ] {
            let plan = resolved(&json!({"program":depth,"input":{"review":options}})).unwrap();
            assert_eq!(counts(&plan).values().sum::<u64>(), calls);
        }
    }

    #[test]
    fn reserve_alignment_with_the_audit_placement_always_and_a_recheck_with_the_page_check() {
        let plan = |depth: &str, options: V| {
            counts(&resolved(&json!({"program":depth,"input":{"review":options}})).unwrap())
        };
        let quick = plan("quick", json!({}));
        assert_eq!(
            (quick["reviewer"], quick["auditor"], quick["verifier"]),
            (3, 2, 2)
        );
        let full = plan("full", json!({}));
        assert_eq!(
            (full["reviewer"], full["auditor"], full["verifier"]),
            (7, 2, 3)
        );
        let unaudited = plan("quick", json!({"no_audit":true}));
        assert_eq!(unaudited["reviewer"], 2);
        assert!(!unaudited.contains_key("auditor"));
        let unchecked = plan("full", json!({"no_page_check":true}));
        assert_eq!(unchecked["verifier"], 1);
        // Every default fits the default 32-call profile limit.
        assert!(full.values().sum::<u64>() <= 32);
    }

    #[test]
    fn regeneration_only_budgets_the_overview_and_enabled_checks() {
        for program in ["quick", "full"] {
            let jobs = |options: V| {
                counts(
                    &resolved(&json!({"regenerate":"source", "program":program,
                    "input":{"review":options}}))
                    .unwrap(),
                )
            };
            assert_eq!(
                jobs(json!({})),
                BTreeMap::from([("explainer", 3), ("verifier", 2)])
            );
            for disabled in ["no_page_check", "no_codex"] {
                assert_eq!(
                    jobs(json!({(disabled):true})),
                    BTreeMap::from([("explainer", 2)])
                );
            }
        }
    }

    #[test]
    fn scope_errors_fail_before_any_network_or_model_call() {
        for options in [
            json!({"lenses":["design","design"]}),
            json!({"urgent":true}),
            json!({"no_codex":true}),
            json!({"at_base":"a".repeat(40)}),
            json!({"max_comments":0}),
            json!({"at_base":"a".repeat(40),"at_head":"b".repeat(40),"prepare_draft":true}),
        ] {
            assert!(roles(&json!({"input":{"review":options}})).is_err());
        }
    }
}
