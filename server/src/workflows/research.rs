//! Host-side enforcement for editable investigations. Strategy belongs in
//! JavaScript. The host owns dispatch, deadlines, routes and provenance.
mod api;
pub(super) mod evidence;
pub(super) mod local;
pub(super) mod notebook;
mod timing;
use super::*;
use futures_util::{StreamExt, stream::FuturesUnordered};
use std::collections::{BTreeMap, HashSet};
pub(super) use timing::progress;
use tokio::{
    sync::Semaphore,
    time::{Instant, timeout_at},
};

pub(super) const DEFINITION: &str = include_str!("../../../workflows/research.js");
const PLAN: &str = "plan";
const WORK: &str = "investigate";
const CRITIC: &str = "challenge";
const FINAL: &str = "synthesis";

pub(super) fn title(job: &V) -> String {
    match job["lens"].as_str() {
        Some(PLAN) => "Plan investigation".into(),
        Some(CRITIC) => "Independent challenge".into(),
        Some(FINAL) => "Synthesize findings".into(),
        _ => job["task"]
            .as_str()
            .unwrap_or("Investigate")
            .chars()
            .take(100)
            .collect(),
    }
}

fn role(routes: &V, lens: &str) -> &'static str {
    let preferred = match lens {
        PLAN | FINAL => "planner",
        WORK => "researcher",
        _ => "critic",
    };
    if routes[preferred].is_object() {
        preferred
    } else {
        "reviewer"
    }
}

pub(super) fn roles(profile: &V) -> V {
    let mut roles = Vec::new();
    for lens in [PLAN, WORK, CRITIC] {
        let r = role(&profile["roles"], lens);
        if !roles.contains(&r) {
            roles.push(r)
        }
    }
    json!(roles)
}

fn fits(run: &V, steps: &[V], needed: &[&str]) -> bool {
    if steps.len() + needed.len() > run["calls"].as_u64().unwrap() as usize {
        return false;
    }
    let mut usage = BTreeMap::new();
    let routes = &run["routes"];
    for r in steps
        .iter()
        .filter_map(|s| s["role"].as_str())
        .chain(needed.iter().map(|lens| role(routes, lens)))
    {
        let provider = routes[r]["provider"].as_str().unwrap();
        let count = usage.entry(provider).or_insert(0u64);
        *count += 1;
        if run["provider_calls"][provider]
            .as_u64()
            .is_some_and(|limit| *count > limit)
        {
            return false;
        }
    }
    true
}

pub(super) fn configure(run: &mut V, q: &V, profile: &V) -> Result<()> {
    ensure!(
        run["target"] == "input"
            && q["evaluate"].is_null()
            && q["retry_of"].is_null()
            && q["reuse"] != true
            && run["focus"] == "",
        "Research needs an input objective. Use continue_from to continue a prior run."
    );
    let mut spec = run["input"].clone();
    let fields = spec.as_object_mut().context("Expected research settings")?;
    ensure!(
        fields.keys().all(|k| matches!(
            k.as_str(),
            "objective"
                | "context"
                | "mode"
                | "seconds"
                | "deadline"
                | "lead"
                | "web"
                | "continue_from"
                | "local"
                | "follow_up"
                | "refresh_revision"
        )),
        "Unknown research setting"
    );
    for (key, value) in [
        ("mode", json!("up_to")),
        ("lead", json!("fresh")),
        ("web", json!(false)),
        ("seconds", profile["seconds"].clone()),
    ] {
        fields.entry(key).or_insert(value);
    }
    ensure!(
        spec["objective"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 4096)
            && (spec["context"].is_null() || spec["context"].is_string()),
        "Supply a research objective up to 4096 bytes and optional text context"
    );
    ensure!(
        matches!(spec["lead"].as_str(), Some("fresh" | "resumed")) && spec["web"].is_boolean(),
        "Choose a fresh or resumed Lead and boolean web access"
    );
    ensure!(
        spec["seconds"]
            .as_u64()
            .is_some_and(|n| (30..=profile["seconds"].as_u64().unwrap()).contains(&n)),
        "Research requires at least 30 seconds within the profile limit"
    );
    match spec["mode"].as_str() {
        Some("for" | "up_to") => ensure!(
            spec["deadline"].is_null(),
            "Only by mode accepts a deadline"
        ),
        Some("by") => ensure!(
            spec["deadline"].as_i64().is_some_and(|d| d >= now() + 30),
            "Set a deadline at least 30 seconds ahead in Unix seconds"
        ),
        _ => bail!("Research timing must be for, up_to or by"),
    }
    ensure!(
        spec["continue_from"].is_null() || spec["continue_from"].as_str().is_some_and(valid),
        "Invalid prior research ID"
    );
    let minimum = api::lenses(run["manifest"].get("minimum"))?;
    ensure!(
        fits(run, &[], &minimum),
        "Profile cannot cover the declared minimum investigation calls"
    );
    ensure!(
        spec["lead"] != "resumed" || definitions::capability(run, "sessions"),
        "Lead continuity requires the sessions capability"
    );
    ensure!(
        (spec["web"] != true && spec["local"].is_null() && spec["continue_from"].is_null())
            || definitions::capability(run, "evidence"),
        "The selected scope requires the evidence capability"
    );
    if !spec["follow_up"].is_null() {
        ensure!(
            spec["continue_from"].is_string()
                && spec["follow_up"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty() && s.len() <= 2048),
            "A follow-up requires a prior run and a question up to 2048 bytes"
        );
    }
    if !spec["refresh_revision"].is_null() {
        ensure!(
            spec["refresh_revision"] == true
                && spec["local"]["repo"].is_string()
                && spec["continue_from"].is_string(),
            "Refreshing a revision needs a local continuation"
        );
    }
    if !spec["local"].is_null() {
        ensure!(
            spec["web"] != true,
            "Run local research separately from public web searches"
        );
        run["local"] = local::pin(&spec["local"])?;
    }
    let routes = &run["routes"];
    let diverse =
        routes[role(routes, CRITIC)]["provider"] != routes[role(routes, PLAN)]["provider"];
    ensure!(
        profile["require_diversity"] != true || diverse,
        "A different challenge provider is required"
    );
    run["diverse"] = json!(diverse);
    run["seconds"] = spec["seconds"].clone();
    run["research"] = spec;
    Ok(())
}

// Pin imported evidence to the preview. No process, authority, or provider
// session survives a continuation. Keep a bounded copy when the old run expires.
pub(super) fn attach_prior(c: &Connection, run: &mut V, starting: bool) -> Result<()> {
    let spec = run["research"].clone();
    let Some(id) = spec["continue_from"].as_str() else {
        return Ok(());
    };
    let old = read(c, id)?;
    ensure!(
        old["research"].is_object()
            && old["owner"] == run["owner"]
            && (run["local"] == old["local"]
                || (spec["refresh_revision"] == true
                    && old["local"]["repo"] == run["local"]["repo"]
                    && old["researchProject"] == run["researchProject"]
                    && old["local"]["commit"].is_string()))
            && ["objective", "context", "web", "local"]
                .iter()
                .all(|k| old["research"][*k] == spec[*k])
            && matches!(
                old["state"].as_str(),
                Some("complete" | "incomplete" | "interrupted" | "failed" | "cancelled")
            ),
        "Continue a stopped Research Trail with the same owner, objective, context, pinned files and web access"
    );
    let mut record = record(&old, true);
    ensure!(
        record["entries"].as_array().is_some_and(|e| !e.is_empty()),
        "No saved evidence to continue"
    );
    run["notebook"] = notebook::advance(&old);
    if spec["refresh_revision"] == true {
        ensure!(
            old["local"]["commit"] != run["local"]["commit"],
            "Revision unchanged. Use the ordinary continuation."
        );
        // Do not carry file excerpts, measurements or citations into a new revision.
        run["previousCommit"] = old["local"]["commit"].clone();
        record = json!({"entries":[],"omitted":0});
    }
    run["receipt"] = json!(hash(&json!([
        run["receipt"],
        record,
        run["notebook"],
        run["previousCommit"]
    ])));
    run["priorResearch"] = if starting {
        record
    } else {
        json!({"included":list(&record["entries"]).len(),"omitted":record["omitted"]})
    };
    Ok(())
}

fn list(v: &V) -> &[V] {
    v.as_array().map_or(&[], Vec::as_slice)
}

// Keep every full answer in steps. Prompt snapshots use the most recent
// bounded suffix and disclose omissions instead of truncating a claim.
fn record(run: &V, include_plans: bool) -> V {
    let prior = &run["priorResearch"];
    let mut omitted = prior["omitted"].as_u64().unwrap_or(0);
    let mut entries = Vec::new();
    let mut bytes = 0;
    let fresh = list(&run["steps"])
        .iter()
        .filter(|s| s["state"] == "complete")
        .map(|s| {
            json!({"run":run["id"],"lens":s["lens"],"at":s["finished"],
                "task":s["task"],"output":s["output"],"commit":run["local"]["commit"]})
        });
    for mut entry in list(&prior["entries"]).iter().cloned().chain(fresh).rev() {
        if !include_plans && entry["lens"] != WORK {
            if !entry["output"]["observations"].is_object() {
                continue;
            }
            // The independent reviewer can inspect the underlying measurement
            // without seeing the planner's recommendation.
            entry = json!({"lens":"observation","at":entry["at"],"observations":entry["output"]["observations"]});
        }
        let size = entry.to_string().len();
        if bytes + size > 128 * 1024 {
            omitted += 1;
            continue;
        }
        bytes += size;
        entries.push(entry);
    }
    entries.reverse();
    json!({"entries":entries,"omitted":omitted})
}

pub(super) struct Investigation<'a> {
    root: &'a Path,
    run: &'a V,
    slots: &'a Semaphore,
    lead: worker::Lead,
    end: Instant,
    seconds: u64,
    batch: u64,
}

impl Investigation<'_> {
    fn read(&self) -> Result<V> {
        read(&db(self.root)?, self.run["id"].as_str().unwrap())
    }
    async fn observe(&self, requests: &V, until: Instant) -> Result<V> {
        let observations =
            match timeout_at(until, local::collect(&self.run["local"], requests)).await {
                Ok(Ok(data)) => data,
                Ok(Err(e)) => json!({"error":e.to_string()}),
                Err(_) => json!({"error":"Local investigation time expired"}),
            };
        engine::active(self.root, self.run["id"].as_str().unwrap(), |v| {
            let step = v["steps"]
                .as_array_mut()
                .unwrap()
                .last_mut()
                .context("Missing investigation request")?;
            ensure!(
                step["state"] == "complete" && (step["lens"] == PLAN || step["lens"] == CRITIC),
                "Missing local request"
            );
            step["output"]["observations"] = observations.clone();
            Ok(())
        })?;
        Ok(observations)
    }

    async fn dispatch(
        &mut self,
        lens: &str,
        tasks: Vec<String>,
        data: V,
        until: Instant,
        reserve: &[&str],
        options: &V,
    ) -> Result<Vec<V>> {
        let keep_lead = options["keepLead"] == true;
        if Instant::now() >= until {
            return Ok(vec![]);
        }
        let Self {
            root,
            run,
            slots,
            lead,
            batch,
            ..
        } = self;
        let id = run["id"].as_str().unwrap();
        let role = role(&run["routes"], lens);
        *batch += 1;
        let route = routing::effective(run, &json!(*batch), role)?;
        let jobs: Vec<_> = tasks
            .into_iter()
            .map(|task| {
                let mut job =
                    json!({"role":role,"lens":lens,"task":task,"data":data,"keepLead":keep_lead});
                if let Some(format) = options.get("format") {
                    job["format"] = format.clone();
                }
                job
            })
            .collect();
        let mut start = 0;
        engine::active(root, id, |v| {
            let steps = v["steps"].as_array_mut().unwrap();
            let mut needed = reserve.to_vec();
            needed.extend(std::iter::repeat_n(lens, jobs.len()));
            ensure!(
                fits(run, steps, &needed)
                    && jobs.len() <= run["parallel"].as_u64().unwrap() as usize,
                "Research allowance exceeded"
            );
            start = steps.len();
            let depends = steps
                .iter()
                .enumerate()
                .filter(|(_, s)| s["batch"] == *batch - 1)
                .map(|(i, _)| format!("step-{i}"))
                .collect::<Vec<_>>();
            for job in &jobs {
                steps.push(json!({"role":role,"lens":lens,"task":job["task"],"input":hash(job),"route":route,
                "batch":*batch,"reserved":reserve,"keepLead":keep_lead,"queuedAt":now(),"state":"queued","dependsOn":depends,"reused":false}));
            }
            v["phase"] = json!(title(&jobs[0]));
            Ok(())
        })?;
        let mut results = vec![V::Null; jobs.len()];
        let mut pending = FuturesUnordered::new();
        for (i, job) in jobs.iter().enumerate() {
            let call = engine::attempt(root, id, run, job, &V::Null, start + i, None, slots, lead);
            pending.push(async move { (i, timeout_at(until, call).await) });
        }
        while let Some((i, result)) = pending.next().await {
            match result {
                Ok(answer) => results[i] = answer?,
                Err(_) => {
                    engine::active(root, id, |v| {
                        let step = &mut v["steps"][start + i];
                        step["state"] = json!("failed");
                        step["error"] = json!("Research time allocation expired");
                        step["finished"] = json!(now());
                        Ok(())
                    })?;
                }
            }
        }
        Ok(results)
    }
}

fn remaining(spec: &V, at: i64) -> u64 {
    let cap = spec["seconds"].as_u64().unwrap();
    spec["deadline"]
        .as_i64()
        .map_or(cap, |d| cap.min(d.saturating_sub(at).max(0) as u64))
}

pub(super) async fn execute(root: &Path, run: &V, slots: &Semaphore) -> Result<V> {
    let spec = &run["research"];
    let wall = jiff::Timestamp::now();
    let seconds = remaining(spec, wall.as_second());
    ensure!(
        seconds >= 5,
        "Delivery deadline too close after queueing. No research dispatched."
    );
    // Keep monotonic limits even if the wall clock changes during the run.
    let rounding = if spec["mode"] == "by" {
        Duration::from_nanos(wall.subsec_nanosecond().unsigned_abs().into())
    } else {
        Duration::ZERO
    };
    let end = Instant::now() + Duration::from_secs(seconds) - rounding - Duration::from_millis(500);

    let mut session = Investigation {
        root,
        run,
        slots,
        lead: worker::Lead::default(),
        end,
        seconds,
        batch: 0,
    };
    let id = run["id"]
        .as_str()
        .context("Missing investigation identity")?;
    let expiration = end + Duration::from_millis(250);
    let result = timeout_at(
        expiration,
        engine::vm(root, id, run, &V::Null, slots, Some(&mut session)),
    )
    .await;
    let output = match result {
        Ok(result) => result?,
        Err(_) => json!({"stop":"Investigation deadline reached"}),
    };
    report(&session.read()?, &output)
}

fn challenge_check(run: &V) -> V {
    let steps = list(&run["steps"]);
    let Some(i) = steps.iter().position(|s| s["lens"] == CRITIC) else {
        return V::Null;
    };
    let Some(q) = steps[i]["output"]["tasks"][0].as_str() else {
        return V::Null;
    };
    let status = match steps.get(i + 1) {
        Some(step)
            if step["lens"] == WORK
                && step["task"] == q
                && step["state"] == "complete"
                && steps
                    .get(i + 2)
                    .is_some_and(|s| s["lens"] == CRITIC && s["state"] == "complete") =>
        {
            "investigated"
        }
        Some(step) if step["lens"] == WORK && step["task"] == q => "failed",
        _ => "deferred",
    };
    json!({"question":q,"status":status})
}

fn report(run: &V, output: &V) -> Result<V> {
    ensure!(
        output
            .as_object()
            .is_some_and(|o| o.keys().all(|k| matches!(
                k.as_str(),
                "summary" | "plan" | "stop" | "changes" | "overturned" | "recommendations"
            )))
            && output.to_string().len() <= 48 * 1024,
        "Invalid investigation report"
    );
    for key in ["summary", "plan", "stop"] {
        ensure!(
            output[key].is_null() || output[key].is_string(),
            "Expected report text"
        );
    }
    for key in ["changes", "overturned", "recommendations"] {
        ensure!(
            output[key].is_null()
                || output[key].as_array().is_some_and(|items| items.len() <= 10
                    && items.iter().all(|item| if key == "recommendations" {
                        item["text"].is_string()
                            && item["evidence"]
                                .as_array()
                                .is_some_and(|ids| ids.iter().all(V::is_string))
                    } else {
                        item.is_string()
                    })),
            "Invalid investigation report items"
        );
    }
    let rounds = list(&run["steps"])
        .iter()
        .filter(|s| s["lens"] == WORK)
        .map(|s| &s["batch"])
        .collect::<HashSet<_>>()
        .len();
    let stop = output["stop"].as_str().unwrap_or("Program returned");
    let summary = output["summary"].as_str().filter(|s| !s.trim().is_empty());
    let findings = evidence::index(&record(run, false), run["research"]["web"] == true);
    let mut objections = vec![];
    let mut gaps = vec![];
    let mut challenged = false;
    let mut investigated = false;
    let history = record(run, true);
    if history["omitted"] != 0 {
        gaps.push(json!(
            "Some earlier entries exceeded the synthesis context. Inspect the saved steps."
        ))
    }
    for s in list(&run["steps"]) {
        if s["state"] != "complete" {
            gaps.push(json!(format!(
                "{}: {}",
                title(s),
                s["error"].as_str().unwrap_or("No result")
            )))
        }
    }
    for item in list(&history["entries"]) {
        let out = &item["output"];
        let current = item["run"] == run["id"];
        if item["lens"] != PLAN {
            gaps.extend(list(&out["gaps"]).iter().cloned());
        }
        if out["observations"]["error"].is_string()
            || list(&out["observations"]["results"])
                .iter()
                .any(|r| r["error"].is_string())
        {
            gaps.push(json!(
                "Some requested local observations were unavailable. Inspect the requesting step."
            ));
        }
        match item["lens"].as_str() {
            Some(WORK) => {
                investigated = true;
            }
            Some(CRITIC) => {
                challenged |= current;
                objections.push(out["summary"].clone());
                for f in list(&out["findings"]) {
                    objections.push(json!(format!(
                        "{} ({}) {}",
                        f["claim"].as_str().unwrap_or_default(),
                        f["source"].as_str().unwrap_or_default(),
                        f["evidence"].as_str().unwrap_or_default()
                    )));
                }
            }
            _ => (),
        }
    }
    let check = challenge_check(run);
    if check.is_object() && check["status"] != "investigated" {
        gaps.push(json!(format!("Independent check outstanding (duplicate, unavailable or outside remaining budget): {}", check["question"].as_str().unwrap_or_default())));
    }
    let mut unique = HashSet::new();
    gaps.retain(|gap| unique.insert(gap.clone()));
    if !investigated {
        gaps.push(json!("No investigator returned evidence."))
    }
    if !challenged
        && list(&run["manifest"]["minimum"])
            .iter()
            .any(|v| v == CRITIC)
    {
        gaps.push(json!("Independent challenge unavailable."))
    }
    if summary.is_none() {
        gaps.push(json!(
            "Synthesis unavailable. Review the individual findings."
        ))
    }
    let recommendations = evidence::recommendations(output, &findings, &mut gaps);
    Ok(
        json!({"challengeCheck":check,"changes":output["changes"],"overturned":output["overturned"],"plan":output["plan"],
       "recommendations":recommendations,"summary":summary.unwrap_or("Partial research record"),"rounds":rounds,"findings":findings,"gaps":gaps,"objections":objections,"stop":stop}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strategy_cannot_forge_evidence_or_claim_an_unrelated_check() {
        let run = json!({"steps":[
            {"lens":"challenge","state":"complete","output":{"tasks":["Check the premise"]}},
            {"lens":"investigate","state":"complete","task":"Something else"},
            {"lens":"challenge","state":"complete","output":{"tasks":[]}}
        ]});
        assert_eq!(challenge_check(&run)["status"], "deferred");
        for key in ["findings", "objections", "gaps", "rounds", "challengeCheck"] {
            let mut output = json!({"summary":"Claim"});
            output[key] = json!([]);
            assert!(report(&run, &output).is_err());
        }
    }

    #[test]
    fn every_round_reserves_both_final_routes() {
        let mut run = json!({"routes":{"planner":{"provider":"claude"},"researcher":{"provider":"codex"},
            "critic":{"provider":"codex"}},"calls":9,"provider_calls":{"claude":2,"codex":3}});
        assert!(fits(&run, &[], &[PLAN, WORK, WORK, CRITIC, FINAL]));
        assert!(!fits(&run, &[], &[PLAN, WORK, WORK, WORK, CRITIC, FINAL]));
        assert!(!fits(
            &run,
            &[json!({"role":"planner"})],
            &[PLAN, WORK, CRITIC, FINAL]
        ));
        run["calls"] = json!(4);
        assert!(!fits(&run, &[], &[PLAN, WORK, WORK, CRITIC, FINAL]));
    }

    #[test]
    fn delivery_respects_both_queue_delay_and_profile() {
        let spec = json!({"seconds":90,"deadline":300});
        assert_eq!(remaining(&spec, 100), 90);
        assert_eq!(remaining(&spec, 290), 10);
        assert_eq!(remaining(&spec, 310), 0);
    }

    #[test]
    fn critic_sees_evidence_without_planner_or_prior_verdicts() {
        let run = json!({"id":"current","priorResearch":{"entries":[
            {"lens":"synthesis","output":{"summary":"old verdict"}}]},
            "steps":[{"state":"complete","lens":"plan","output":{"summary":"bias"}},
                {"state":"complete","lens":"investigate","output":{"summary":"measurement"}},
                {"state":"complete","lens":"challenge","output":{"summary":"missed edge case"}},
                {"state":"failed","lens":"synthesis","error":"timeout"}]});
        let critic = record(&run, false);
        assert_eq!(list(&critic["entries"]).len(), 1);
        assert_eq!(critic["entries"][0]["output"]["summary"], "measurement");
        let result = report(&run, &json!({"stop":"deadline"})).unwrap();
        assert_eq!(result["objections"][0], "missed edge case");
        assert_eq!(result["summary"], "Partial research record");
        assert!(!list(&result["gaps"]).is_empty());
    }
}
