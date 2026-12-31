//! Read complete launch evidence separately from the display cache. A story
//! description is context, never permission to execute a command.
use super::*;
use epics::jira::Jira;

pub(super) fn description(v: &V) -> String {
    fn walk(v: &V, s: &mut String) {
        if s.len() > 32768 {
            return;
        }
        if let Some(t) = v.as_str().or_else(|| v["text"].as_str()) {
            s.push_str(t);
        }
        for part in v["content"].as_array().into_iter().flatten() {
            walk(part, s)
        }
        if matches!(
            v["type"].as_str(),
            Some("paragraph" | "hardBreak" | "heading")
        ) {
            s.push('\n')
        }
    }
    let mut out = String::new();
    walk(v, &mut out);
    out.trim().chars().take(8192).collect()
}

pub(super) fn field<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix(prefix))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn normalize(parent: &V, rows: &[V], origin: &str) -> Result<V> {
    let mut stories = vec![];
    let mut outside = json!({});
    for row in rows {
        let fields = &row["fields"];
        let mut blockers = vec![];
        let mut blocks = vec![];
        for link in fields["issuelinks"]
            .as_array()
            .context("Missing issue links")?
        {
            if !link["type"]["name"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("blocks"))
            {
                continue;
            }
            for (name, keys) in [
                ("inwardIssue", &mut blockers),
                ("outwardIssue", &mut blocks),
            ] {
                let other = &link[name];
                if other.is_null() {
                    continue;
                }
                let key = epics::issue(text(other, "key")?).context("Invalid linked issue")?;
                outside[&key] = json!({"category":other["fields"]["status"]["statusCategory"]["key"],
                    "title":other["fields"]["summary"],"status":other["fields"]["status"]["name"]});
                keys.push(key);
            }
        }
        let labels = &fields["labels"];
        let label = ["human-only", "human-gate", "agent-auto"]
            .into_iter()
            .find(|l| strings(labels).any(|s| s == *l))
            .unwrap_or("human-only");
        let body = description(&fields["description"]);
        stories.push(
            json!({"key":row["key"],"summary":fields["summary"],"description":body,
            "rank":row["position"],"category":fields["status"]["statusCategory"]["key"],
            "type":fields["issuetype"]["name"],"jiraStatus":fields["status"]["name"],
            "label":label,"humanAction":field(&body,"Human action:"),"blockedBy":blockers,"blocks":blocks,"base":field(&body,"Base branch:")}),
        );
    }
    let body = description(&parent["fields"]["description"]);
    Ok(
        json!({"title":parent["fields"]["summary"],"description":body,"origin":origin,
        "branch":field(&body,"Integration branch:"),"stories":stories,"outside":outside}),
    )
}

pub(super) fn source(root: &Path, epic: &str) -> Result<V> {
    service(async {
        let client = Jira::configured(root)
            .await?
            .context("Configure Jira Cloud or sign in with acli and enable it in Epic settings")?;
        let (parent, stories) = client.launch_rows(epic).await?;
        normalize(&parent, &stories, &client.origin)
    })
}

pub(super) fn refresh(root: &Path, run: &mut V) -> Result<()> {
    if run["jiraOrigin"].is_null() {
        return Ok(());
    }
    let data = match source(root, text(run, "epic")?) {
        Ok(data) => data,
        Err(e) => {
            run["jiraReadWarning"] =
                format!("New launches paused until Jira can confirm eligibility. {e}").into();
            return Ok(());
        }
    };
    apply(run, &data)
}

fn apply(run: &mut V, data: &V) -> Result<()> {
    run["jiraReadWarning"] = V::Null;
    ensure!(data["origin"] == run["jiraOrigin"], "Jira site changed");
    // The epic description is part of every researched brief. A changed
    // constraint must invalidate its pin as surely as a changed Git tip.
    run["description"] = data["description"].clone();
    let new = planning::normalize_stories(&data["stories"], text(run, "branch")?)?;
    // New or reparented stories cannot silently enlarge the approved scope.
    run["newStories"] = json!(
        names(&new)
            .into_iter()
            .filter(|k| run["stories"].get(k).is_none())
            .collect::<Vec<_>>()
    );
    run["outside"] = data["outside"].clone();
    for key in names(&run["stories"]) {
        let queued = run["outbox"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|e| e["key"] == key && e["status"] == "Done");
        let old = &mut run["stories"][&key];
        if old["state"] == "running" {
            continue;
        }
        let row = &new[&key];
        if row.is_null() {
            old["state"] = "follow-up".into();
            old["needsHuman"] = "No longer a child of this epic".into();
            continue;
        }
        let reopened = old["jiraDone"] == true && row["jiraDone"] != true;
        for k in ["jiraStatus", "jiraDone", "rank", "blockedBy", "blocks"] {
            old[k] = row[k].clone()
        }
        if row["jiraDone"] == true
            && (old["label"] == "human-gate" || row["label"] == "human-gate")
            && old["humanDone"] != true
        {
            // The shared dependency model also recognizes Done by tracker
            // status, so keep that evidence separate until confirmation.
            old["jiraStatus"] = V::Null;
            if old["label"] != "human-gate" || old["state"] == "ready" {
                old["label"] = "human-gate".into();
                old["humanAction"] = row["humanAction"].clone();
                old["state"] = "needs-human".into();
                old["needsHuman"] = "Jira reports Done. Confirm the landing and human gate.".into();
            }
            continue;
        }
        if row["state"] == "done" {
            old["state"] = "done".into();
            old["needsHuman"] = V::Null;
        } else if old["state"] == "done" && reopened && !queued {
            old["state"] = "needs-human".into();
            old["needsHuman"] = "Story was reopened in Jira".into();
            old["humanDone"] = false.into();
            old["agentApproved"] = false.into();
        } else if old["state"] != "done"
            && (old["label"] != row["label"]
                || old["summary"] != row["summary"]
                || old["description"] != row["description"])
        {
            old["state"] = "needs-human".into();
            old["agentApproved"] = false.into();
            for k in ["label", "summary", "description", "humanAction"] {
                old[k] = row[k].clone();
            }
            old["needsHuman"] = "Story changed in Jira. Review the new scope.".into();
        }
    }
    Ok(())
}

// A new Feature attempt must recheck its own eligibility even if its
// predecessor is still recorded as running. Do not mutate other live slots.
pub(super) fn retry_allowed(root: &Path, run: &mut V, key: &str) -> Result<bool> {
    if run["jiraOrigin"].is_null() {
        return Ok(true);
    }
    let mut view = run.clone();
    view["stories"][key]["state"] = "ready".into();
    view["stories"][key]["needsHuman"] = V::Null;
    view["stories"][key]["reviewSlug"] = V::Null;
    refresh(root, &mut view)?;
    run["jiraReadWarning"] = view["jiraReadWarning"].clone();
    if run["jiraReadWarning"].is_string() {
        return Ok(false);
    }
    planning::graph(&mut view)?;
    let allowed = strings(&view["ready"]).any(|k| k == key)
        && view["stories"][key]["jiraDone"] != true
        && research::bases(&view, key).is_ok_and(|heads| {
            run["stories"][key]["brief"]["pin"] == research::pin(&view, key, &heads)
        });
    if !allowed {
        let row = &mut run["stories"][key];
        row["state"] = "needs-human".into();
        row["platformFailure"] = false.into();
        row["retryPlatform"] = false.into();
        row["pendingRetry"] = V::Null;
        row["agentApproved"] = false.into();
        row["needsHuman"] = "Jira eligibility changed. Review the story before rebuilding.".into();
        store::decision(
            run,
            json!({"withdrawnRetry":key,"reason":"Jira eligibility changed"}),
        );
    }
    Ok(allowed)
}

// A scope change has its own receipt. Confirming it never starts work.
pub(super) fn amend(root: &Path, mut run: V, q: &V) -> Result<V> {
    ensure!(
        q["revision"] == run["revision"]
            && run["jiraOrigin"].is_string()
            && run["state"] == "waiting"
            && !scheduler::has_children(&run)
            && strings(&run["wave"]).next().is_none()
            && strings(&run["admitted"]).next().is_none(),
        "Reopen an idle Jira Epic before reviewing additions"
    );
    let data = source(root, text(&run, "epic")?)?;
    apply(&mut run, &data)?;
    let rows = planning::normalize_stories(&data["stories"], text(&run, "branch")?)?;
    let extra: Vec<_> = strings(&run["newStories"]).map(str::to_owned).collect();
    ensure!(!extra.is_empty(), "No new stories in Jira");
    let items:Vec<_>=extra.iter().map(|k| {
        let row=&rows[k];
        json!({"story":k,"summary":row["summary"],"label":row["label"],"blockedBy":row["blockedBy"],"state":row["state"]})
    }).collect();
    let plan = json!({"kind":"scope","id":run["id"],"revision":run["revision"],"epic":run["epic"],
        "items":items,"evidence":hash(&data)});
    let Some(receipt) = q["receipt"].as_str() else {
        let mut preview = plan;
        let count = extra
            .iter()
            .filter(|k| rows[*k]["state"] == "ready")
            .count();
        let estimate = allowance::additional(root, &run, count as u64)?;
        preview["minimum"] = estimate["perStory"].clone();
        preview["available"] = estimate["available"].clone();
        preview["budgetWarning"] = estimate["warning"].clone();
        return store::seal(root, "epic_amend", preview);
    };
    let prior = store::plan(root, receipt, "epic_amend")?;
    ensure!(
        prior["evidence"] == plan["evidence"]
            && prior["revision"] == run["revision"]
            && prior["id"] == run["id"],
        "Epic scope changed. Review additions again."
    );
    let selected = planning::keys(&q["keys"])?;
    ensure!(
        !selected.is_empty() && selected.iter().all(|k| extra.contains(k)),
        "Select new stories from the preview"
    );
    ensure!(
        names(&run["stories"]).len() + selected.len() <= 500,
        "Epic scope exceeds 500 stories"
    );
    for key in &selected {
        run["stories"][key] = rows[key].clone();
        if let Some(only) = run["only"].as_array_mut().filter(|a| !a.is_empty()) {
            only.push(json!(key));
        }
    }
    run["newStories"] = json!(
        extra
            .iter()
            .filter(|k| !selected.contains(k))
            .collect::<Vec<_>>()
    );
    run["unattended"] = false.into();
    run["retryTarget"] = V::Null;
    planning::graph(&mut run)?;
    allowance::refresh(root, &mut run)?;
    store::decision(
        &mut run,
        json!({"added":selected,"evidence":prior["evidence"]}),
    );
    run["summary"] = format!(
        "Added {} stories. Resume with approvals to research eligible work.",
        selected.len()
    )
    .into();
    run["stage"] = "review".into();
    run["report"] = scheduler::report(&run).into();
    store::save(root, &mut run)?;
    Ok(run)
}

fn enqueue(run: &mut V, key: &str, status: Option<&str>, body: Option<&str>) {
    if run["jira_updates"] != true {
        return;
    }
    let marker = format!(
        "Flock {}",
        &hash(&json!([run["id"], key, status, body, run["revision"]]))[..20]
    );
    if let Some(items) = run["outbox"].as_array_mut() {
        items.push(json!({"marker":marker,"key":key,"status":status,"body":body}));
    }
}

pub(super) fn transition(run: &mut V, key: &str, status: &str) {
    enqueue(run, key, Some(status), None)
}

pub(super) fn report_story(run: &mut V, key: &str) {
    let s = &run["stories"][key];
    // Keep Jira automation isolated from IDs mentioned in model prose.
    let mut lines = vec![format!(
        "Flock {} · {}",
        key,
        s["state"].as_str().unwrap_or("")
    )];
    if let Some(branch) = s["branch"].as_str() {
        lines.push(format!("Branch {branch}"));
    }
    for field in [
        "uncoveredAcceptance",
        "stuck",
        "openFindings",
        "deferredProof",
    ] {
        let count = s["outcome"][field].as_array().map_or(0, Vec::len);
        if count > 0 {
            lines.push(format!("{field} · {count}"))
        }
    }
    let summary = lines.join("\n");
    let re = regex::Regex::new(r"\b[A-Z][A-Z0-9_]*-[0-9]+\b").unwrap();
    let safe = re.replace_all(&summary, |c: &regex::Captures<'_>| {
        if &c[0] == key {
            key.to_owned()
        } else {
            "[related story]".to_owned()
        }
    });
    enqueue(run, key, None, Some(&safe.replace('#', "")))
}

pub(super) fn report_epic(run: &mut V) {
    let mut rows = vec!["Story | State | Review | Needs human | Live on merge".to_string()];
    for key in names(&run["stories"]) {
        let s = &run["stories"][&key];
        rows.push(format!(
            "{key} | {} | {} | {} | {}",
            s["state"].as_str().unwrap_or(""),
            s["reviewSlug"].as_str().unwrap_or("-"),
            if s["needsHuman"].is_string() {
                "yes"
            } else {
                "-"
            },
            s["liveOnMerge"]
                .as_bool()
                .map(|b| if b { "yes" } else { "no" })
                .unwrap_or("?")
        ));
    }
    rows.push(format!("Drift · {}", run["behind"]));
    let body = rows.join("\n");
    let digest = hash(&json!(body));
    if run["statusDigest"] != digest {
        run["statusDigest"] = digest.into();
        let key = run["epic"].as_str().unwrap().to_owned();
        enqueue(run, &key, None, Some(&body))
    }
}

pub(super) fn flush(root: &Path, run: &mut V) -> Result<()> {
    if run["outbox"].as_array().is_none_or(Vec::is_empty) {
        return Ok(());
    }
    // Persist intent first. A retry reads status or a unique comment marker.
    store::save(root, run)?;
    let result: Result<()> = service(async {
        let jira = Jira::configured(root).await?.context("Jira unavailable")?;
        ensure!(run["jiraOrigin"] == jira.origin, "Jira site changed");
        while let Some(entry) = run["outbox"].as_array().and_then(|v| v.first()).cloned() {
            let comment = entry["marker"].as_str().zip(entry["body"].as_str());
            jira.reconcile(text(&entry, "key")?, entry["status"].as_str(), comment)
                .await?;
            run["outbox"].as_array_mut().unwrap().remove(0);
            store::save(root, run)?;
        }
        Ok(())
    });
    run["jiraWarning"] = result
        .err()
        .map(|e| format!("Jira updates queued. {e}"))
        .into();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_evidence_has_rank_and_dependencies() -> Result<()> {
        let parent = json!({"fields":{"description":{"content":[{"type":"paragraph","content":[{"text":"Integration branch: epic/demo"}]}]}}});
        let story = json!({"key":"T-1","position":5,"fields":{"labels":["agent-auto","human-gate"],"issuelinks":[
            {"type":{"name":"Blocks"},"inwardIssue":{"key":"D-2","fields":{"status":{"statusCategory":{"key":"done"}}}}}]}});
        let p = normalize(&parent, &[story], "https://example.atlassian.net")?;
        assert_eq!(p["branch"], "epic/demo");
        assert_eq!(p["stories"][0]["rank"], 5);
        assert_eq!(p["stories"][0]["label"], "human-gate");
        assert_eq!(p["stories"][0]["blockedBy"], json!(["D-2"]));
        assert_eq!(p["outside"]["D-2"]["category"], "done");
        Ok(())
    }
}
