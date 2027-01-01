//! Advisory cost of a wave, then a fresh admission check. The transactional
//! call ledger remains the hard stop for retries, extra slices and repairs.
use super::*;
use crate::workflows::routing;
use std::collections::{BTreeMap, BTreeSet};

type Calls = BTreeMap<String, u64>;

fn add(cost: &mut Calls, provider: &str, n: u64) {
    *cost.entry(provider.to_owned()).or_default() += n;
}

fn total(calls: &Calls) -> u64 {
    calls.values().sum()
}

struct Estimate {
    spent: Calls,
    held: Calls,
    feature: Calls,
    researcher: String,
    quota: V,
}

impl Estimate {
    fn empty(run: &V) -> Result<Self> {
        let p = &run["execution"];
        let mut feature = Calls::new();
        if writable::includes(run, "delegate") {
            for role in flock::FEATURE_ROLES {
                add(&mut feature, text(&p["roles"][role], "provider")?, 1);
            }
        }
        Ok(Self {
            spent: Calls::new(),
            held: Calls::new(),
            feature,
            researcher: text(&p["roles"]["researcher"], "provider")?.into(),
            quota: V::Null,
        })
    }

    fn load(root: &Path, run: &V) -> Result<Self> {
        let mut estimate = Self::empty(run)?;
        let c = db(root)?;
        estimate.quota = json!({"quota":routing::quota(&c)?});
        // Include every reservation once, even failed or in flight. A role
        // still owed to a running child is protected against optional research.
        let mut covered = BTreeSet::new();
        let mut stmt = c.prepare(
            "SELECT run, role, provider, state FROM flock_calls WHERE run=?1 OR parent=?1",
        )?;
        let mut rows = stmt.query([text(run, "id")?])?;
        while let Some(row) = rows.next()? {
            add(&mut estimate.spent, &row.get::<_, String>(2)?, 1);
            if matches!(row.get::<_, String>(3)?.as_str(), "complete" | "running") {
                covered.insert((row.get::<_, String>(0)?, row.get::<_, String>(1)?));
            }
        }
        for story in run["stories"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
        {
            if story["state"] != "running" {
                continue;
            }
            for role in flock::FEATURE_ROLES {
                if !covered.contains(&(story["child"].as_str().unwrap_or("").into(), role.into())) {
                    add(
                        &mut estimate.held,
                        text(&run["execution"]["roles"][role], "provider")?,
                        1,
                    );
                }
            }
        }
        Ok(estimate)
    }

    fn needed(&self, features: u64, research: u64) -> Calls {
        let mut next = self.feature.clone();
        for n in next.values_mut() {
            *n *= features;
        }
        if research > 0 {
            add(&mut next, &self.researcher, research);
        }
        next
    }

    fn quote(&self, run: &V, count: u64, research: bool) -> V {
        let p = &run["execution"];
        let mut each = self.needed(1, u64::from(research));
        let mut requested = self.needed(count, if research { count } else { 0 });
        let providers = each.clone();
        let mut limits = json!({});
        let mut left = json!({});
        let mut next = run["allowance"].clone();
        let mut changes = vec![];
        let mut warnings = vec![];
        let mut fit = count;
        let mut blocked = false;
        let mut impossible = false;
        each.insert("total".into(), total(&each));
        requested.insert("total".into(), total(&requested));
        for (name, unit) in &each {
            let all = name == "total";
            let hard = p["epic_calls"].as_u64().unwrap_or_default();
            let cap = run["allowance"][name].as_u64().unwrap_or_else(|| {
                if all {
                    hard
                } else {
                    p["provider_calls"][name]
                        .as_u64()
                        .unwrap_or_else(|| run["allowance"]["total"].as_u64().unwrap_or(hard))
                }
            });
            let child_cost = if all {
                total(&self.feature)
            } else {
                self.feature.get(name).copied().unwrap_or_default()
            };
            let child_cap = if all {
                p["feature_calls"].as_u64()
            } else {
                p["provider_calls"][name].as_u64()
            };
            if count > 0 && child_cap.is_some_and(|cap| cap < child_cost) {
                impossible = true;
                warnings.push(format!(
                    "Each Feature needs {child_cost} {name} calls. Check its individual limit."
                ));
            }
            let sum = |cost: &Calls| {
                if all {
                    total(cost)
                } else {
                    cost.get(name).copied().unwrap_or_default()
                }
            };
            let reserved = sum(&self.spent) + sum(&self.held);
            let available = cap.saturating_sub(reserved);
            let need = requested[name];
            limits[name] = cap.into();
            left[name] = available.into();
            if *unit > 0 {
                fit = fit.min(available / unit);
            }
            if need > 0 && !all && routing::exhausted(&self.quota, &json!({"provider":name})) {
                blocked = true;
                warnings.push(format!(
                    "{name} reports an exhausted account. Recheck after reset."
                ));
            }
            if need > available {
                let label = if all { "Epic" } else { name.as_str() };
                warnings.push(format!(
                    "{label} needs {need} calls with {available} available."
                ));
                // Uncapped providers already share the total. Never introduce
                // a new provider ceiling just because that total was raised.
                if all || p["provider_calls"][name].is_number() {
                    let raised = reserved + need;
                    next[name] = raised.into();
                    changes.push(format!("{label} {cap} → {raised}"));
                }
            }
        }
        if blocked || impossible {
            fit = 0;
        }
        let mut result = json!({"version":1,"fit":fit,"stories":count,"perStory":providers,
            "minimum":requested,"limits":limits,"available":left,"spent":self.spent,"held":self.held,
            "spentCalls":total(&self.spent),"heldCalls":total(&self.held),"research":research,"quotaBlocked":blocked});
        if !warnings.is_empty() {
            result["warning"] = warnings.join(" ").into();
        }
        if count > 0
            && !blocked
            && !impossible
            && !changes.is_empty()
            && next
                .as_object()
                .is_some_and(|m| m.values().all(|n| n.as_u64().is_some_and(|n| n <= 2048)))
        {
            result["grant"] = json!({"limits":next,"summary":changes.join(" · "),"spent":self.spent,"previous":limits});
        }
        result
    }
}

pub(super) fn preview(root: &Path, run: &mut V, count: u64) -> Result<()> {
    let mut estimate = Estimate::empty(run)?;
    let mut quote = estimate.quote(run, count, true);
    if run["dry_run"] != true && count > 0 {
        ensure!(
            quote["fit"] != 0
                && run["execution"]["feature_calls"]
                    .as_u64()
                    .unwrap_or_default()
                    >= total(&estimate.feature),
            "Allow at least seven Epic calls and six Feature calls for one researched story. {}",
            quote["warning"].as_str().unwrap_or("")
        );
    }
    // A subscription reset can unblock a sound plan. Report fresh readings
    // separately from hard configuration errors and recheck before dispatch.
    if count > 0 {
        estimate.quota = json!({"quota":routing::quota(&db(root)?)?});
        quote = estimate.quote(run, count, true);
    }
    quote.as_object_mut().unwrap().remove("grant");
    run["minimumByProvider"] = quote["perStory"].clone();
    run["estimatedCalls"] = quote["minimum"]["total"].clone();
    run["budgetWarning"] = quote["warning"].clone();
    run["waveBudget"] = quote;
    Ok(())
}

pub(super) fn additional(root: &Path, run: &V, count: u64) -> Result<V> {
    let mut estimate = Estimate::load(root, run)?.quote(run, count, true);
    estimate.as_object_mut().unwrap().remove("grant");
    Ok(estimate)
}

pub(super) fn refresh(root: &Path, run: &mut V) -> Result<()> {
    let count = strings(&run["wave"])
        .count()
        .max(strings(&run["admitted"]).count()) as u64;
    // Only request the cost of a new brief when research actually stopped.
    // A completed or idle run has no implicit next story to pay for.
    let research = count == 0
        && (run["stage"] == "allowance"
            || run["stage"] == "research" && run["researchHeld"] == true);
    run["waveBudget"] =
        Estimate::load(root, run)?.quote(run, count + u64::from(research), research);
    run["budgetWarning"] = run["waveBudget"]["warning"].clone();
    Ok(())
}

pub(super) fn admit(root: &Path, run: &V, count: usize) -> Result<()> {
    if count == 0 {
        return Ok(());
    }
    let quote = Estimate::load(root, run)?.quote(run, count as u64, false);
    ensure!(
        quote["fit"] == count as u64,
        "Only {} of {count} stories fit. {} Refresh before approving.",
        quote["fit"],
        quote["warning"].as_str().unwrap_or_default()
    );
    Ok(())
}

pub(super) fn research_slots(
    root: &Path,
    run: &V,
    selected: usize,
    wanted: usize,
) -> Result<usize> {
    let estimate = Estimate::load(root, run)?;
    let quote = estimate.quote(run, (selected + wanted) as u64, false);
    let fits = quote["fit"].as_u64().unwrap_or_default() as usize;
    if fits <= selected
        || routing::exhausted(&estimate.quota, &json!({"provider":estimate.researcher}))
    {
        return Ok(0);
    }
    let researcher = estimate.researcher.as_str();
    let available = quote["available"][researcher].as_u64().unwrap_or_else(|| {
        run["allowance"][researcher]
            .as_u64()
            .or_else(|| run["execution"]["provider_calls"][researcher].as_u64())
            .unwrap_or(2048)
            .saturating_sub(estimate.spent.get(researcher).copied().unwrap_or_default())
    });
    // Preserve the largest viable wave before probing for extra disjoint
    // candidates. With 14 calls, researching a third story would cost us
    // the second build even though two complete stories fit.
    for builds in (selected + 1..=fits).rev() {
        let cost = estimate.needed(builds as u64, 0);
        let spare = available
            .saturating_sub(cost.get(researcher).copied().unwrap_or_default())
            .min(
                quote["available"]["total"]
                    .as_u64()
                    .unwrap_or_default()
                    .saturating_sub(total(&cost)),
            );
        if spare as usize >= builds - selected {
            return Ok(wanted.min(spare as usize));
        }
    }
    Ok(0)
}

// A parent waiting on a wave can still say "running" after a sibling
// finishes. Read the actual Feature before requiring the operator to wait.
fn active_children(root: &Path, run: &V) -> Result<bool> {
    if !scheduler::has_children(run) {
        return Ok(false);
    }
    let c = db(root)?;
    let mut status =
        c.prepare("SELECT state FROM feature_runs WHERE id=? AND json_extract(body,'$.parent')=?")?;
    for row in run["stories"]
        .as_object()
        .into_iter()
        .flat_map(|stories| stories.values())
    {
        if row["state"] != "running" {
            continue;
        }
        let current: Option<String> = status
            .query_row(params![row["child"].as_str(), run["id"].as_str()], |r| {
                r.get(0)
            })
            .optional()?;
        if !matches!(
            current.as_deref(),
            Some("complete" | "cancelled" | "failed" | "interrupted")
        ) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn increased(run: &V, live: &V) -> Option<String> {
    flock::cap_increase(&run["execution"], live, false)
}

pub(super) fn inspect(root: &Path, run: &mut V) -> Result<()> {
    refresh(root, run)?;
    let mut proposal = run["waveBudget"]["grant"].take();
    if run["delivery"].is_object() || run["ownerExpired"] == true {
        return Ok(());
    }
    // Inspect must still open when credentials, a profile or a provider
    // executable have disappeared. Revalidate authority on confirmation.
    let Ok(live) = flock::live_profile(root, run) else {
        run["waveBudget"]["policyBlocked"] = true.into();
        run["waveBudget"]["policyWarning"]="The approved execution profile is unavailable. Check project policy and provider availability.".into();
        return Ok(());
    };
    if live != run["execution"] {
        if let Some(summary) = increased(run, &live) {
            if active_children(root, run)? {
                run["waveBudget"]["policyWarning"] = "Existing children keep their approved limits. Recheck after they settle to adopt higher profile limits.".into();
                return Ok(());
            }
            proposal = json!({"profile":true,"summary":summary,"spent":run["waveBudget"]["spent"],"limits":hash(&live)});
        } else {
            run["waveBudget"]["policyBlocked"] = true.into();
            run["waveBudget"]["policyWarning"] =
                "Execution profile changed. Restore the approved settings to continue.".into();
            return Ok(());
        }
    } else if !matches!(
        run["stage"].as_str(),
        Some("allowance" | "wave" | "research" | "dispatch" | "review")
    ) {
        return Ok(());
    }
    if proposal.is_object() {
        proposal["revision"] = run["revision"].clone();
        proposal["id"] = run["id"].clone();
        run["waveBudget"]["grant"] = proposal;
    }
    Ok(())
}

pub(super) fn approve(root: &Path, mut run: V, q: &V) -> Result<V> {
    ensure!(
        q["revision"] == run["revision"] && run["state"] != "running" && run["delivery"].is_null(),
        "Reopen this paused Epic before changing its allowance"
    );
    inspect(root, &mut run)?;
    let grant = run["waveBudget"]["grant"].clone();
    ensure!(
        grant.is_object() && grant == q["grant"],
        "Allowance or usage changed. Reopen the Epic before confirming."
    );
    if grant["profile"] == true {
        let live = flock::live_profile(root, &run)?;
        ensure!(
            increased(&run, &live).is_some() && hash(&live) == grant["limits"],
            "Profile changed"
        );
        run["execution"] = live;
        // Keep any larger previously approved scope, but never let an old
        // override shadow a newly approved higher profile ceiling.
        for name in names(&run["allowance"]) {
            let base = if name == "total" {
                &run["execution"]["epic_calls"]
            } else {
                &run["execution"]["provider_calls"][&name]
            };
            if base.as_u64() >= run["allowance"][&name].as_u64() {
                run["allowance"].as_object_mut().unwrap().remove(&name);
            }
        }
    } else {
        run["allowance"] = grant["limits"].clone();
    }
    check(root, &run)?;
    let spent = run["waveBudget"]["spentCalls"]
        .as_u64()
        .context("Missing ledger count")?;
    store::decision(&mut run, json!({"allowance":grant}));
    refresh(root, &mut run)?;
    store::save_at_usage(root, &mut run, Some(spent))?;
    inspect(root, &mut run)?;
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> V {
        let mut run = json!({"id":"epic-accounting","wave":["K-1","K-2","K-3"],
            "execution":{"name":"Work","calls":30,"feature_calls":10,"epic_calls":30,
                "provider_calls":{"claude":2,"codex":30},"roles":{"researcher":{"provider":"codex"}}}});
        for role in flock::FEATURE_ROLES {
            run["execution"]["roles"][role] =
                json!({"provider":if role=="auditor" {"claude"}else{"codex"}});
        }
        run
    }

    #[test]
    fn account_for_in_flight_calls_and_hold_only_unstarted_roles() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        crate::workflows::initialize(root)?;
        let mut run = fixture();
        run["stories"] = json!({"K-0":{"state":"running","child":"feature-0"}});
        let c = db(root)?;
        for (role, state) in [
            ("planner", "complete"),
            ("builder", "failed"),
            ("builder", "running"),
        ] {
            c.execute(
                "INSERT INTO flock_calls(run,parent,role,provider,model,effort,started,state)
                VALUES('feature-0','epic-accounting',?1,'codex','fixture','high',0,?2)",
                params![role, state],
            )?;
        }
        refresh(root, &mut run)?;
        let budget = &run["waveBudget"];
        assert_eq!(budget["spentCalls"], 3);
        assert_eq!(budget["heldCalls"], 4);
        assert_eq!(budget["available"]["total"], 23);
        assert_eq!(budget["available"]["claude"], 1);
        assert_eq!(budget["fit"], 1);
        admit(root, &run, 1)?;
        assert!(admit(root, &run, 2).is_err());
        Ok(())
    }

    #[test]
    fn reserve_feature_minimum_before_optional_research() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        crate::workflows::initialize(root)?;
        let mut run = fixture();
        run["execution"]["epic_calls"] = json!(7);
        assert_eq!(research_slots(root, &run, 0, 6)?, 1);
        run["execution"]["epic_calls"] = json!(14);
        assert_eq!(research_slots(root, &run, 0, 3)?, 2);
        run["execution"]["roles"]["researcher"]["provider"] = json!("claude");
        assert_eq!(research_slots(root, &run, 0, 6)?, 1);
        assert_eq!(research_slots(root, &run, 1, 6)?, 0);
        assert_eq!(research_slots(root, &run, 2, 6)?, 0);
        Ok(())
    }

    #[test]
    fn an_idle_epic_never_suggests_spending_on_an_unrequested_story() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        crate::workflows::initialize(root)?;
        let mut run = fixture();
        run["wave"] = json!([]);
        run["stage"] = "review".into();
        run["execution"]["epic_calls"] = 6.into();
        refresh(root, &mut run)?;
        assert!(run["waveBudget"]["grant"].is_null());
        assert_eq!(run["waveBudget"]["minimum"]["total"], 0);
        run["stage"] = "allowance".into();
        refresh(root, &mut run)?;
        assert_eq!(run["waveBudget"]["grant"]["limits"]["total"], 7);
        Ok(())
    }

    #[test]
    fn fresh_exhaustion_pauses_dispatch_and_never_offers_a_cap_increase() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        crate::workflows::initialize(root)?;
        let mut run = fixture();
        routing::record_quota(
            root,
            &[(
                "claude",
                json!({"windows":[{"used":100,"account_wide":true,"resets_at":now()+300}]}),
            )],
        )?;
        refresh(root, &mut run)?;
        assert_eq!(run["waveBudget"]["fit"], 0);
        assert_eq!(run["waveBudget"]["quotaBlocked"], true);
        assert!(run["waveBudget"]["grant"].is_null());
        assert!(admit(root, &run, 1).is_err());
        assert_eq!(research_slots(root, &run, 0, 2)?, 0);
        routing::record_quota(root, &[])?;
        admit(root, &run, 1)?;
        Ok(())
    }

    #[test]
    fn changed_routes_or_reduced_policy_cannot_be_reapproved_as_caps() {
        let run = fixture();
        let mut live = run["execution"].clone();
        live["provider_calls"]["claude"] = json!(3);
        assert!(increased(&run, &live).is_some());
        live["provider_calls"]["codex"] = json!(28);
        assert!(increased(&run, &live).is_none());
        live["provider_calls"]["codex"] = json!(30);
        live["roles"]["planner"]["provider"] = json!("claude");
        assert!(increased(&run, &live).is_none());
    }
}
