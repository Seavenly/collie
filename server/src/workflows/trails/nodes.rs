use super::*;

pub(super) struct Writer<'a> {
    pub c: &'a Connection,
    pub run: &'a V,
    pub id: &'a str,
    pub revision: i64,
    pub at: Option<i64>,
}

fn terminal(state: &str) -> bool {
    !matches!(state, "queued" | "running" | "waiting" | "cancelling" | "")
}

impl Writer<'_> {
    pub(super) fn checkpoint(&self, previous: &Open, summary: &V) -> Result<()> {
        let state = label(&summary["state"]);
        let stage = label(&summary["stage"]);
        let transition = match (previous.state.as_str(), state) {
            ("", _) => "Started",
            ("waiting", "queued" | "running") | ("interrupted", "queued" | "running") => "Resumed",
            (old, new) if old != new => new,
            _ if previous.name != stage => "Entered stage",
            _ => "",
        };
        let save = |suffix: &str, title: &str, child: &str, detail: &str| -> Result<()> {
            let key = format!("checkpoint-{}-{suffix}", self.revision);
            let body = json!({"kind":"checkpoint","stage":stage,"title":title,"state":state,
                "started":self.at,"finished":self.at,"revision":self.revision,"child":child,"summary":short(detail,480)});
            self.c.execute(
                "INSERT OR IGNORE INTO trail_history(run,key,body) VALUES(?,?,?)",
                params![self.id, key, body.to_string()],
            )?;
            Ok(())
        };
        if !transition.is_empty() {
            let title = if stage.is_empty() {
                transition.to_owned()
            } else {
                format!("{transition} · {stage}")
            };
            save("state", &title, "", label(&summary["summary"]))?;
        }
        if let Some(child) = self.run["assessment"]["id"].as_str()
            && previous.assessment != child
        {
            save(
                "assessment",
                label(&self.run["assessment"]["title"]),
                child,
                child,
            )?;
        }
        // Tracker drift lives in newStories. Only membership committed by the
        // controller changes execution scope. Never copy the ledger into History.
        if !previous.stories.is_empty()
            && let Some(stories) = self.run["stories"].as_object()
        {
            let added = stories
                .keys()
                .filter(|key| !previous.stories.contains_key(*key))
                .count();
            if added > 0 {
                save(
                    "scope",
                    "Scope expanded",
                    "",
                    &format!("{added} added to the execution scope. Open Epic for details."),
                )?;
            }
        }
        for (key, story) in self.run["stories"].as_object().into_iter().flatten() {
            if let Some(child) = story["child"].as_str()
                && previous.stories.get(key).is_none_or(|s| s.child != child)
            {
                let attempt = array(&story["runs"]).len().max(1);
                save(
                    key,
                    &format!("Child admitted · attempt {attempt}"),
                    child,
                    child,
                )?;
            }
        }
        if let Some(slice) = self.run["slice"].as_str()
            && let Some(n) = self.run["attempts"][slice]["number"].as_u64()
            && n > 1
            && self.run["step"] == "builder"
        {
            let key = format!("retry-{slice}-{n}");
            self.c.execute("INSERT OR IGNORE INTO trail_history(run,key,body) VALUES(?,?,?)",
                params![self.id,key,json!({"kind":"checkpoint","title":format!("Retry · {slice}"),"attempt":n,"started":self.at,"finished":self.at,"state":state,"stage":stage}).to_string()])?;
        }
        Ok(())
    }

    fn put(&self, key: &str, mut body: V) -> Result<()> {
        body["revision"] = self.revision.into();
        self.c.execute(
            "INSERT INTO trail_nodes(run,key,body) VALUES(?,?,?)
            ON CONFLICT(run,key) DO UPDATE SET body=excluded.body WHERE body!=excluded.body",
            params![self.id, key, body.to_string()],
        )?;
        Ok(())
    }

    fn close(&self, key: &mut String, state: &str) -> Result<()> {
        if !key.is_empty() {
            self.c.execute("UPDATE trail_nodes SET body=json_set(body,'$.state',?,'$.finished',?) WHERE run=? AND key=?
                AND (json_extract(body,'$.child') IS NULL OR json_extract(body,'$.state') IN ('running','waiting','queued'))",
                params![state,self.at,self.id,*key])?;
            key.clear();
        }
        Ok(())
    }

    pub(super) fn update(&self, o: &mut Open, summary: &V, change: Change) -> Result<()> {
        let r = self.run;
        let state = label(&summary["state"]);
        let native = matches!(summary["kind"].as_str(), Some("feature" | "epic"));
        let steps = array(&r["steps"]);
        // The legacy phase label tracks individual parallel workers.
        // Only the host's explicit stage transition changes their parent.
        let name = first(&[&r["stage"], &summary["stage"]]).to_owned();
        let new_stage =
            name != o.name || (terminal(&o.state) || o.state == "waiting") && state == "queued";
        let end = if terminal(state) { state } else { "complete" };
        if state != "waiting" && !o.decision.is_empty() {
            let choice = match r["verification"].as_bool() {
                Some(true) => "Verification requested",
                Some(false) => "Verification skipped",
                None if state == "cancelled" => "Cancelled",
                None if self.id.starts_with("feature-") && state == "queued" => {
                    if o.name == name {
                        "Revision requested"
                    } else {
                        "Approved"
                    }
                }
                _ => "",
            };
            self.c.execute(
                "UPDATE trail_nodes SET body=json_set(body,'$.summary',?) WHERE run=? AND key=?",
                params![choice, self.id, o.decision],
            )?;
            self.close(&mut o.decision, end)?;
        }
        if new_stage {
            self.close(&mut o.step, "complete")?;
            self.close(&mut o.attempt, "complete")?;
            let status = match label(&r["stageStatus"][&o.name]["status"]) {
                "failed" => "failed",
                "skipped" => "skipped",
                "partial" => "incomplete",
                _ => "complete",
            };
            // Verification can start while the walkthrough is still in the
            // critique stage. Keep that stage open until both workers settle.
            if o.walkthrough_stage.is_empty()
                && steps.iter().any(|s| {
                    s["branch"] == "walkthrough"
                        && s["batch"] == o.batch
                        && !terminal(label(&s["state"]))
                })
            {
                o.walkthrough_stage = std::mem::take(&mut o.stage);
            } else {
                self.close(&mut o.stage, status)?;
            }
            o.name = name;
        }
        if !o.name.is_empty() && !(terminal(&o.state) && terminal(state) && !new_stage) {
            if o.stage.is_empty() {
                o.stage = format!("stage-{}", self.revision);
                self.put(
                    &o.stage,
                    json!({"kind":"stage","title":o.name,"stage":o.name,"state":state,
                    "started":if state=="queued"{None}else{self.at}}),
                )?;
            } else if state != o.state && !terminal(state) {
                self.c.execute("UPDATE trail_nodes SET body=json_set(body,'$.state',?,'$.started',coalesce(json_extract(body,'$.started'),?)) WHERE run=? AND key=?",
                    params![state,self.at,self.id,o.stage])?;
            }
        }
        if native {
            if summary["kind"] == "feature" {
                self.feature(o, change)?;
            } else {
                self.epic(o)?;
            }
        } else {
            self.steps(o, steps)?;
        }
        if state == "waiting" && o.decision.is_empty() {
            self.close(&mut o.step, "complete")?;
            o.decision = format!("decision-{}", self.revision);
            let title = first(&[&r["question"], &summary["stage"]]);
            let plan = (o.name == "plan" && r["plan"].is_object()).then(|| hash(&r["plan"]));
            let interview = r["question"].is_array().then(|| hash(&r["question"]));
            self.put(
                &o.decision,
                json!({"kind":"decision","stage":o.name,"title":short(title,256),
                "state":"waiting","parent":o.stage,"started":self.at,
                "evidence":plan.is_some()||interview.is_some(),"plan":plan,"interview":interview,
                "summary":short(label(&r["summary"]),384)}),
            )?;
        }
        if terminal(state) {
            self.close(&mut o.step, end)?;
            self.close(&mut o.attempt, end)?;
            self.close(&mut o.stage, end)?;
            let partial = summary["kind"] == "feature" && r["partialReport"].is_string();
            if partial || !r["report"].is_null() || r["error"].is_string() {
                self.put("report",json!({"kind":"step","title":if partial {"Partial report"}else if r["error"].is_string() {"Run error"}else{"Report"},
                    "state":state,"stage":o.name,"finished":r["finished"].as_i64().or(self.at),"evidence":true,
                    "summary":summary["summary"]}))?;
            }
        }
        o.assessment = label(&r["assessment"]["id"]).to_owned();
        o.state = state.to_owned();
        Ok(())
    }

    fn feature(&self, o: &mut Open, change: Change) -> Result<()> {
        let r = self.run;
        let slice = label(&r["slice"]);
        let number = r["attempts"][slice]["number"].as_u64();
        let parent = if !slice.is_empty() && number.is_some() {
            format!("slice-{slice}-{}", number.unwrap_or_default())
        } else {
            String::new()
        };
        if change == Change::Checkpoint {
            self.close(&mut o.step, "complete")?;
            if !parent.is_empty() && o.attempt != parent {
                self.close(&mut o.attempt, "incomplete")?;
                o.attempt = parent;
                let title = array(&r["plannedSlices"])
                    .iter()
                    .find(|s| s["id"] == slice)
                    .map(|s| label(&s["title"]))
                    .unwrap_or(slice);
                self.put(
                    &o.attempt,
                    json!({"kind":"step","title":short(title,256),"parent":o.stage,"stage":o.name,
                    "state":"running","slice":slice,"attempt":number,"started":self.at}),
                )?;
            }
            let title = label(&r["step"]);
            o.step = format!("checkpoint-{}", self.revision);
            self.put(&o.step,json!({"kind":if title.starts_with("Check "){"check"}else{"step"},
                "title":short(title,256),"stage":o.name,"state":"running","slice":slice,"attempt":number,
                "parent":if o.attempt.is_empty(){&o.stage}else{&o.attempt},"started":self.at}))?;
        }
        for (i, item) in array(&r["ledger"]).iter().enumerate().skip(o.ledger) {
            // A focused red check must fail before applying a change.
            let red = item["label"] == "red";
            let expected = if red {
                item["exit"].as_i64().is_some_and(|v| (1..126).contains(&v))
            } else {
                item["exit"] == 0
            };
            let status = if item["timedOut"] == true || !expected {
                "failed"
            } else {
                "complete"
            };
            let summary = if let Some(i) = item["reusedFrom"].as_u64() {
                format!("Reused passing check #{} on the same tree", i + 1)
            } else if item["retryOf"].is_number() && expected {
                "Passed on retry".to_owned()
            } else if item["timedOut"] == true {
                "Timed out".to_string()
            } else if red && expected {
                "Failed as expected before implementation".to_string()
            } else if red && item["exit"] == 0 {
                "Passed before implementation".to_string()
            } else {
                item["exit"]
                    .as_i64()
                    .map(|v| format!("Exit {v}"))
                    .unwrap_or_default()
            };
            if !o.step.is_empty() {
                self.c.execute("UPDATE trail_nodes SET body=json_set(body,'$.state',?,'$.finished',?,'$.ledger',?,'$.summary',?,'$.evidence',json('true')) WHERE run=? AND key=?",
                    params![status,item["at"].as_i64().or(self.at),i,summary,self.id,o.step])?;
                o.step.clear();
            } else {
                self.put(
                    &format!("check-{i}"),
                    json!({"kind":"check","title":short(label(&item["label"]),128),"state":status,
                    "slice":item["slice"],"summary":summary,"finished":item["at"],"ledger":i,"evidence":true}),
                )?;
            }
            o.ledger = i + 1;
        }
        for (i, item) in array(&r["journal"]).iter().enumerate().skip(o.journal) {
            let status = if item["error"].is_string() {
                "failed"
            } else {
                "complete"
            };
            self.close(&mut o.step, status)?;
            if o.attempt.is_empty() {
                self.put(&format!("journal-{i}"),json!({"kind":"step","title":short(first(&[&item["title"],&item["slice"]]),256),
                    "state":status,"slice":item["slice"],"attempt":item["attempt"],"journal":i,"evidence":true}))?;
            } else {
                self.c.execute("UPDATE trail_nodes SET body=json_set(body,'$.journal',?,'$.evidence',json('true')) WHERE run=? AND key=?",
                    params![i,self.id,o.attempt])?;
                self.close(&mut o.attempt, status)?;
            }
            o.journal = i + 1;
        }
        Ok(())
    }

    fn epic(&self, o: &mut Open) -> Result<()> {
        let r = self.run;
        for (key, s) in r["stories"].as_object().into_iter().flatten() {
            let wave = array(&r["wave"]).iter().any(|v| v == key);
            let state = if wave {
                "proposed"
            } else if array(&r["admitted"]).iter().any(|v| v == key) {
                "approved"
            } else {
                label(&s["state"])
            };
            let child = label(&s["child"]);
            let story = o.stories.entry(key.to_owned()).or_default();
            // Bind a proposed slot to its eventual child without moving it
            // when concurrent siblings finish. A rebuild gets a fresh slot.
            if story.key.is_empty() || (!story.child.is_empty() && story.child != child) {
                *story = Story {
                    key: format!("story-{key}-{}", self.revision),
                    parent: o.stage.clone(),
                    stage: o.name.clone(),
                    ..Story::default()
                };
            }
            // Remember unadmitted keys for scope changes, but only insert
            // the display row when it enters execution. Existing snapshots
            // retain their original sequence and link identity.
            if story.fingerprint.is_empty()
                && child.is_empty()
                && (matches!(state, "ready" | "blocked" | "pending" | "done")
                    || state == "needs-human"
                        && s["label"] == "human-only"
                        && s["retryResearch"] != true)
            {
                continue;
            }
            // The admitted child inherits the proposal's stage and batch.
            // A later dispatch stage must not become an earlier slot's parent.
            if story.fingerprint.is_empty() {
                story.parent = o.stage.clone();
                story.stage = o.name.clone();
            }
            if story.batch.is_none() && (wave || state == "approved" || state == "running") {
                story.batch = Some(self.revision);
            }
            story.child = child.to_string();
            if state == "running" {
                story.started = story.started.or(self.at);
                story.finished = None;
            } else if story.started.is_some() && story.finished.is_none() {
                story.finished = self.at;
            }
            let body = json!({"kind":"story","story":key,
                "attempt":(!child.is_empty()).then(|| array(&s["runs"]).len().max(1)),
                "title":short(&format!("{key} {}",first(&[&s["title"],&s["summary"]])),256),
                "stage":story.stage,"batch":story.batch,"parent":story.parent,"state":state,"child":s["child"],
                "started":story.started,"finished":story.finished,
                "summary":short(first(&[&s["needsHuman"],&s["deferred"],&s["summary"]]),384),
                "blockedBy":array(&s["blockedBy"]).iter().take(16).map(|v|short(label(v),96)).collect::<Vec<_>>(),
                "localReviewId":s["localReviewId"],"evidence":true});
            let fingerprint = hash(&body);
            if story.fingerprint != fingerprint {
                self.put(&story.key, body)?;
                story.fingerprint = fingerprint;
            }
        }
        for (i, item) in array(&r["deliveries"])
            .iter()
            .enumerate()
            .skip(o.deliveries)
        {
            self.put(&format!("delivery-{i}"),json!({"kind":"step","title":format!("{} · {}",label(&item["story"]),label(&item["kind"])),
                "stage":o.name,"parent":o.stage,"finished":item["at"],"state":"complete","receipt":i,"evidence":true}))?;
            o.deliveries = i + 1;
        }
        for (i, item) in array(&r["decisions"]).iter().enumerate().skip(o.decisions) {
            self.put(&format!("choice-{i}"),json!({"kind":"decision","title":if item["wave"].is_array(){"Wave decision"}else{"Epic decision"},
                "stage":o.name,"parent":o.stage,"finished":item["at"],"state":"complete","choice":i,"evidence":true}))?;
            o.decisions = i + 1;
        }
        Ok(())
    }

    fn steps(&self, o: &mut Open, steps: &[V]) -> Result<()> {
        for (i, s) in steps.iter().enumerate() {
            let batch = s["batch"].as_u64().unwrap_or_default();
            if s["branch"] == "walkthrough" {
                let state = label(&s["state"]);
                if terminal(state) {
                    self.close(&mut o.walkthrough_stage, state)?;
                }
            } else if batch < o.batch {
                continue;
            }
            o.batch = o.batch.max(batch);
            let route = &s["route"];
            let role = label(&s["role"]);
            let evidence = s["error"].is_string() || !s["output"].is_null();
            let body = json!({"kind":"step","title":if self.run["research"].is_object() { research::title(s) } else { short(first(&[&s["lens"],&s["role"]]),256) },
                "batch":batch,"parent":o.stage,"stage":o.name,"state":s["state"],"role":role,"dependsOn":s["dependsOn"],
                "started":s["started"],"finished":s["finished"],"reused":s["reused"],"evidence":evidence,"index":i,
                "summary":short(first(&[&s["output"]["summary"],&s["output"]["posture"]]),384),
                "model":route["model"],"provider":route["provider"],"effort":route["effort"],
                "input":s["usage"]["input"],"output":s["usage"]["output"],"fallback":fallback(&self.run["switched"][role])});
            self.c.execute(
                "INSERT INTO trail_nodes(run,key,body) VALUES(?,?,?)
                ON CONFLICT(run,key) DO UPDATE SET body=json_set(excluded.body,
                    '$.parent',json_extract(body,'$.parent'),'$.stage',json_extract(body,'$.stage'))
                WHERE json_extract(body,'$.state') IS NOT json_extract(excluded.body,'$.state')",
                params![self.id, format!("step-{i}"), body.to_string()],
            )?;
        }
        let delivery = &self.run["review_delivery"];
        if delivery["state"].is_string() {
            self.put("draft",json!({"kind":"step","title":"Draft review","stage":"Delivery","state":delivery["state"],
                "started":delivery["started"],"evidence":true}))?;
        }
        Ok(())
    }
}
