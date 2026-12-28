//! Normalize trusted input fields. A caller supplying a story can describe
//! its requirements, never claim that a prior build or review succeeded.
use super::*;
use std::collections::BTreeSet;

fn keys(items: &V) -> Result<Vec<String>> {
    if items.is_null() {
        return Ok(vec![]);
    }
    let mut keys = vec![];
    for item in items.as_array().context("Expected a list of story keys")? {
        let key = item
            .as_str()
            .and_then(epics::issue)
            .context("Invalid story key")?;
        if !keys.contains(&key) {
            keys.push(key)
        }
    }
    Ok(keys)
}

pub(super) fn normalize_stories(values: &V, branch: &str) -> Result<V> {
    let rows = values.as_array().context("Expected an array of stories")?;
    ensure!(
        (1..=500).contains(&rows.len()),
        "An epic needs 1 to 500 stories"
    );
    let mut stories = json!({});
    for (rank, row) in rows.iter().enumerate() {
        let key = epics::issue(text(row, "key")?).context("Invalid story key")?;
        ensure!(stories.get(&key).is_none(), "Duplicate story {key}");
        let title = text(row, "summary")?;
        let desc = row["description"].as_str().unwrap_or("");
        ensure!(
            title.len() <= 2048 && desc.chars().count() <= 8192,
            "Story {key} is too large"
        );
        let base = row["base"]
            .as_str()
            .or_else(|| tracker::field(desc, "Base branch:"));
        let reason = if row["type"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("spike"))
        {
            Some("Spike requires a human")
        } else if base.is_some_and(|b| b != branch) {
            Some("Uses a different base branch")
        } else if !matches!(row["label"].as_str(), Some("agent-auto" | "human-gate")) {
            Some("Human-only or missing automation label")
        } else {
            None
        };
        let jira_done = row["category"] == "done"
            || row["jiraStatus"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("done"));
        // Jira may have been closed by automation on merge. Only the owner
        // can confirm that a separate deploy or live check actually happened.
        let gate = jira_done && row["label"] == "human-gate";
        let reason = if gate {
            Some("Jira reports Done. Confirm the landing and human gate.")
        } else {
            reason
        };
        let done = jira_done && !gate;
        let deps = row
            .get("blockedBy")
            .or_else(|| row.get("blocked_by"))
            .unwrap_or(&V::Null);
        stories[&key] = json!({"key":key,"rank":row["rank"].as_u64().unwrap_or(rank as u64),
            "summary":title,"description":desc,"jiraStatus":if gate { V::Null } else { row["jiraStatus"].clone() },"jiraDone":jira_done,
            "label":if reason.is_some() && !gate{json!("human-only")}else{row["label"].clone()},
            "humanAction":row["humanAction"],"needsHuman":if done{None}else{reason},
            "state":if done{"done"}else if reason.is_some(){"needs-human"}else{"ready"},
            "blockedBy":keys(deps)?,"blocks":keys(&row["blocks"])?,"areas":row["areas"],
            "runs":[],"agentApproved":false,"continuations":0});
    }
    // Include links supplied only on the blocking issue in the exported
    // workspace. This also makes dependencies immutable across child runs.
    for source in names(&stories) {
        for target in keys(&stories[&source]["blocks"])? {
            if let Some(deps) = stories
                .get_mut(&target)
                .and_then(|s| s["blockedBy"].as_array_mut())
            {
                let dep = json!(source);
                if !deps.contains(&dep) {
                    deps.push(dep)
                }
            }
        }
    }
    Ok(stories)
}

pub(super) fn graph(run: &mut V) -> Result<()> {
    let graph = epics::flock_graph(run)?;
    ensure!(
        graph["cycle"] != true,
        "Epic has a dependency cycle. Resolve it before launching."
    );
    let mut ready = Vec::new();
    for key in names(&run["stories"]) {
        let decision = &graph["stories"][&key];
        let mut eligible =
            decision["status"] == "ready" || run["stack"] == true && decision["stackable"] == true;
        let allowed = (!run["only"].as_array().is_some_and(|s| !s.is_empty())
            || strings(&run["only"]).any(|s| s == key))
            && !strings(&run["skip"]).any(|s| s == key);
        eligible &= allowed;
        let story = &mut run["stories"][&key];
        story["status"] = if !allowed && story["state"] == "ready" {
            "excluded".into()
        } else if eligible && story["state"] == "ready" && decision["stackable"] == true {
            "stackable".into()
        } else {
            decision["status"].clone()
        };
        story["unblocks"] = decision["unblocks"].clone();
        story["blockedBy"] = decision["blockers"].clone();
        story["stackable"] = decision["stackable"].clone();
        story["why"] = if allowed {
            decision["words"].clone()
        } else {
            "Excluded by filter".into()
        };
        if story["state"] == "ready" && eligible && story["reviewSlug"].is_null() {
            ready.push(key);
        }
    }
    ready.sort_by_key(|k| {
        let story = &run["stories"][k];
        (
            std::cmp::Reverse(story["unblocks"].as_u64().unwrap_or(0)),
            story["rank"].as_u64(),
        )
    });
    run["ready"] = json!(ready);
    run["waves"] = graph["waves"].clone();
    run["edges"] = graph["edges"].clone();
    run["externalBlockers"] = graph["outside"].clone();
    run["counts"] = graph["counts"].clone();
    Ok(())
}

fn holder(root: &Path, owner: Option<&str>) -> Result<V> {
    let Some(owner) = owner else {
        return Ok(V::Null);
    };
    let c = crate::database::open(root, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let session: String = c.query_row(
        "SELECT session FROM agent_sessions WHERE id=?",
        [owner],
        |row| row.get(0),
    )?;
    Ok(json!({"session":session,"since":now()}))
}

fn legacy(key: &str) -> Result<Option<V>> {
    let path = epics::root()?.join(format!("epic-{key}")).join("epic.json");
    if !path.exists() {
        return Ok(None);
    }
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 2 * 1024 * 1024,
        "Invalid legacy epic evidence"
    );
    let data: V = serde_json::from_slice(&fs::read(&path)?)?;
    let held = data["holder"]["session"].is_string()
        && meta
            .modified()?
            .elapsed()
            .map_or(true, |age| age < Duration::from_secs(86400));
    let mut reserved = vec![];
    for id in names(&data["stories"]) {
        let row = &data["stories"][&id];
        if row["reviewSlug"].is_string()
            || matches!(
                row["state"].as_str(),
                Some("running" | "built" | "integrated" | "done")
            )
            || row["runs"].as_array().is_some_and(|a| !a.is_empty())
        {
            reserved.push(id);
        }
    }
    Ok(Some(
        json!({"held":held,"reserved":reserved,"digest":hash(&data)}),
    ))
}

pub(super) fn preview(root: &Path, q: &V) -> Result<V> {
    let epic = epics::issue(text(q, "epic")?).context("Invalid Jira epic key")?;
    let repo = git::repository(text(q, "repo")?)?;
    let dry = q["dry_run"] == true;
    let source = if q["stories"].is_null() {
        tracker::source(root, &epic)?
    } else {
        json!({"stories":q["stories"],"title":q["title"],"description":q["description"]})
    };
    let branch = q["branch"]
        .as_str()
        .or_else(|| source["branch"].as_str())
        .unwrap_or("main");
    let target = q["target"].as_str().unwrap_or("main");
    git::validate_branch(&repo, branch)?;
    git::validate_branch(&repo, target)?;
    for (key, max) in [("max_retries", 5), ("max_fix_rounds", 2)] {
        ensure!(
            q[key].is_null() || q[key].as_u64().is_some_and(|v| v <= max),
            "Choose 0 to {max} for {key}"
        );
    }
    let concurrency = q["concurrency"].as_u64().unwrap_or(2);
    ensure!(
        (1..=6).contains(&concurrency),
        "Choose 1 to 6 concurrent stories"
    );
    let jira_updates = q["jira_updates"] == true;
    ensure!(
        !jira_updates || source["origin"].is_string(),
        "Jira updates require a Jira-backed epic"
    );
    let mut stories = normalize_stories(&source["stories"], branch)?;
    ensure!(stories.get(&epic).is_none(), "Epic cannot be its own child");
    let only = keys(&q["only"])?;
    let skip = keys(&q["skip"])?;
    for key in only.iter().chain(skip.iter()) {
        ensure!(stories.get(key).is_some(), "Unknown story {key}");
    }
    let legacy = legacy(&epic)?;
    if let Some(previous) = &legacy {
        if previous["held"] == true && !dry {
            ensure!(
                q["takeover"] == true && q["unattended"] != true,
                "Active legacy epic. Confirm takeover before running."
            )
        }
        for key in strings(&previous["reserved"]) {
            if let Some(story) = stories.get_mut(key).filter(|s| s["state"] != "done") {
                story["state"] = "needs-human".into();
                story["needsHuman"] = "Existing legacy run. Review it in Epic.".into();
            }
        }
    }
    let title = source["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(&epic);
    let mut run = json!({"id":format!("epic-{}",uuid::Uuid::new_v4()),"epic":epic,"title":title,
        "repo":repo,"branch":branch,"target":target,"remote":"origin","description":source["description"],
        "owner":q["owner"],"holder":holder(root,q["owner"].as_str())?,
        "profile":q["profile"],"concurrency":concurrency,"only":only,"skip":skip,
        "stack":q["stack"]==true,"unattended":q["unattended"]==true,"dry_run":dry,
        "jira_updates":jira_updates,"jiraOrigin":source["origin"],"outside":source["outside"],
        "legacy":legacy,"stories":stories,"stage":"preview","state":if dry{"dry-run"}else{"preview"},
        "outbox":[],"decisions":[],"deliveries":[],"wave":[],"constraints":q["constraints"],
        "max_fix_rounds":q["max_fix_rounds"],"max_retries":q["max_retries"]});
    git::observe(&mut run, false)?;
    graph(&mut run)?;
    if !dry || q["profile"].is_string() || q["codex"] == true || q["codex_effort"].is_string() {
        let execution = flock::profile(root, &run)?;
        check_auditor(&execution, q)?;
        let count = run["stories"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, story)| {
                story["state"] == "ready"
                    && story["label"] != "human-only"
                    && (!run["only"].as_array().is_some_and(|keys| !keys.is_empty())
                        || strings(&run["only"]).any(|s| s == key.as_str()))
                    && !strings(&run["skip"]).any(|s| s == key.as_str())
            })
            .count() as u64;
        if count > 0 {
            let mut by_provider = json!({});
            for role in [
                "researcher",
                "planner",
                "builder",
                "critic",
                "reviewer",
                "auditor",
                "explainer",
            ] {
                let provider = text(&execution["roles"][role], "provider")?;
                let n = by_provider[provider].as_u64().unwrap_or_default() + 1;
                by_provider[provider] = n.into();
                if !dry && let Some(limit) = execution["provider_calls"][provider].as_u64() {
                    ensure!(
                        limit >= n,
                        "The {provider} call limit cannot cover research and one Feature"
                    );
                }
            }
            let calls = execution["epic_calls"].as_u64().unwrap_or_default();
            ensure!(
                dry || (calls >= 7 && execution["feature_calls"].as_u64().unwrap_or_default() >= 6),
                "Allow at least seven Epic calls and six Feature calls for one researched story"
            );
            run["minimumByProvider"] = by_provider;
            run["estimatedCalls"] = (count * 7).into();
            if calls < count * 7 {
                run["budgetWarning"]=format!("The cap of {calls} calls cannot cover all {count} stories. Narrow the selection or raise the profile limits before starting.").into();
            }
        }
        run["profile"] = execution["name"].clone();
        run["execution"] = execution;
    }
    if !dry || q["gate"].is_object() || !q["verify"].is_null() {
        run["gate"] = feature::gate_config(q)?;
    }
    if !dry {
        run["evidence"] = hash(&source).into();
    }
    run["summary"] = format!(
        "{} stories · {} ready · up to {concurrency} concurrent",
        names(&run["stories"]).len(),
        strings(&run["ready"]).count()
    )
    .into();
    ensure!(
        run.to_string().len() <= 1500000,
        "Epic evidence too large. Narrow the source."
    );
    Ok(run)
}

pub(super) fn confirm(root: &Path, run: &V) -> Result<()> {
    let key = text(run, "epic")?;
    ensure!(
        legacy(key)? == serde_json::from_value(run["legacy"].clone())?,
        "Legacy epic changed. Preview again."
    );
    if run["jiraOrigin"].is_string() {
        ensure!(
            hash(&tracker::source(root, key)?) == run["evidence"],
            "Jira changed. Preview the new wave."
        )
    }
    let mut current = run.clone();
    git::observe(&mut current, false)?;
    ensure!(
        current["tip"] == run["tip"] && current["targetTip"] == run["targetTip"],
        "Branch moved. Preview the epic again."
    );
    Ok(())
}

pub(super) fn select(run: &V, q: &V) -> Result<BTreeSet<String>> {
    let selected = if q["keys"].is_null() {
        keys(&run["wave"])?
    } else {
        keys(&q["keys"])?
    };
    for key in &selected {
        ensure!(
            strings(&run["wave"]).any(|s| s == key),
            "Story {key} is outside this wave"
        )
    }
    Ok(selected.into_iter().collect())
}

fn check_auditor(execution: &V, q: &V) -> Result<()> {
    let auditor = &execution["roles"]["auditor"];
    if q["codex"] == true || q["codex_effort"].is_string() {
        ensure!(
            auditor["provider"] == "codex",
            "Choose an execution profile with a Codex final reviewer"
        );
    }
    if let Some(effort) = q["codex_effort"].as_str() {
        ensure!(
            auditor["effort"] == effort,
            "Choose a profile with Codex final review at {effort} effort"
        );
    }

    Ok(())
}

// Inspect a copy of an active epic. Local fixtures stay offline, and no
// evidence, launch receipts or worktree references are persisted.
pub(super) fn snapshot(root: &Path, mut run: V, q: &V) -> Result<V> {
    check_auditor(&run["execution"], q)?;
    for k in ["only", "skip"] {
        if !q[k].is_null() {
            let selected = keys(&q[k])?;
            for key in &selected {
                ensure!(run["stories"].get(key).is_some(), "Unknown story {key}");
            }
            run[k] = json!(selected);
        }
    }
    if q["stack"].is_boolean() {
        run["stack"] = q["stack"].clone();
    }
    git::observe(&mut run, false)?;
    tracker::refresh(root, &mut run)?;
    graph(&mut run)?;
    run["dry_run"] = true.into();
    run["state"] = "dry-run".into();
    run["stage"] = "preview".into();
    run["summary"] = format!(
        "{} stories · {} ready · active epic unchanged",
        names(&run["stories"]).len(),
        strings(&run["ready"]).count()
    )
    .into();
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(rows: V) -> Result<V> {
        Ok(json!({"epic":"A-1","stories":normalize_stories(&rows,"main")?,"only":[],"skip":[]}))
    }
    #[test]
    fn filters_priority_and_human_gates() -> Result<()> {
        let mut run = fixture(json!([
            {"key":"A-2","label":"agent-auto","summary":"Unblocks","rank":6},
            {"key":"A-3","summary":"No label"},
            {"key":"A-4","label":"human-gate","summary":"Launch","blockedBy":["A-2"]},
            {"key":"A-5","label":"agent-auto","summary":"After","blockedBy":["A-4"]},
            {"key":"A-6","label":"agent-auto","summary":"First by rank","rank":0}]))?;
        graph(&mut run)?;
        assert_eq!(run["ready"], json!(["A-2", "A-6"]));
        run["stack"] = true.into();
        for key in ["A-2", "A-4"] {
            run["stories"][key]["state"] = "built".into();
            run["stories"][key]["agentApproved"] = true.into();
        }
        graph(&mut run)?;
        assert_eq!(run["ready"], json!(["A-6"]));
        run["stories"]["A-4"]["state"] = "done".into();
        run["only"] = json!(["A-5"]);
        graph(&mut run)?;
        assert_eq!(run["ready"], json!(["A-5"]));
        Ok(())
    }
    #[test]
    fn dependencies_and_cycles() -> Result<()> {
        let mut run = fixture(json!([
            {"key":"A-2","label":"agent-auto","summary":"One","blocks":["A-3"]},
            {"key":"A-3","label":"agent-auto","summary":"Two","blocks":["A-2"]}]))?;
        assert!(graph(&mut run).is_err());
        Ok(())
    }
}
