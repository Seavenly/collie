//! One investigation's capability boundary. All requests, including raw VM
//! messages that bypass ctx helpers, are checked against the admitted run.
use super::*;

fn fields(value: &V, allowed: &[&str]) -> Result<()> {
    ensure!(
        value
            .as_object()
            .is_some_and(|o| o.keys().all(|k| allowed.contains(&k.as_str()))),
        "Invalid investigation fields"
    );
    Ok(())
}

fn lens(value: &V) -> Result<&str> {
    match value.as_str() {
        Some(name @ (PLAN | WORK | CRITIC | FINAL)) => Ok(name),
        _ => bail!("Choose plan, investigate, challenge or synthesis"),
    }
}

pub(super) fn lenses(value: Option<&V>) -> Result<Vec<&str>> {
    let Some(value) = value else {
        return Ok(vec![]);
    };
    value
        .as_array()
        .filter(|a| a.len() <= 32)
        .context("Expected a bounded list of worker contracts")?
        .iter()
        .map(lens)
        .collect()
}

impl Investigation<'_> {
    fn require(&self, capability: &str) -> Result<()> {
        ensure!(
            definitions::capability(self.run, capability),
            "Missing {capability} capability"
        );
        Ok(())
    }

    fn capacity(&self, steps: &[V], worker: &str, before: &[&str], reserve: &[&str]) -> usize {
        let mut needed = before.to_vec();
        needed.extend_from_slice(reserve);
        let mut width = 0;
        for n in 1..=self.run["parallel"].as_u64().unwrap() as usize {
            needed.push(worker);
            if !fits(self.run, steps, &needed) {
                break;
            }
            width = n;
        }
        width
    }

    // Use observed wall time including queueing. One reserved worker keeps a
    // synthesis-sized window, two keep the normal final window. Further
    // sequential calls each reserve one estimate.
    fn until(&self, allocation: &timing::Allocation, count: usize) -> Instant {
        match count {
            0 => self.end,
            1 => {
                let left = self.end.saturating_duration_since(Instant::now());
                allocation
                    .challenge_until
                    .max(self.end - left.mul_f32(0.65))
            }
            2 => allocation.work_until,
            _ => allocation.work_until - allocation.estimate * (count - 2) as u32,
        }
    }

    pub(in crate::workflows) async fn request(&mut self, message: &V) -> Result<Option<V>> {
        let command = message
            .as_object()
            .context("Expected an investigation command")?;
        let (key, arg) = command
            .iter()
            .next()
            .context("Missing investigation command")?;
        if matches!(
            key.as_str(),
            "phase" | "decision" | "artifact" | "done" | "error"
        ) {
            return Ok(None);
        }
        ensure!(
            command.len() == 1,
            "Only one investigation command at a time"
        );
        let saved = self.read()?;
        let steps = list(&saved["steps"]);
        let allocation = timing::Allocation::new(steps, self.end, self.seconds);
        let reply = match key.as_str() {
            "budget" => {
                self.require("budget")?;
                fields(arg, &["lens", "options"])?;
                let options = &arg["options"];
                fields(options, &["reserve", "before"])?;
                let before = lenses(options.get("before"))?;
                let reserve = lenses(options.get("reserve"))?;
                let width = self.capacity(steps, lens(&arg["lens"])?, &before, &reserve);
                let until = self.until(&allocation, reserve.len());
                let left = until.saturating_duration_since(Instant::now());
                json!({"width":width,
                    "calls":self.run["calls"].as_u64().unwrap().saturating_sub(steps.len() as u64),
                    "seconds":left.as_secs(),"estimatedSeconds":allocation.estimate.as_secs(),
                    "enough":left>=allocation.estimate})
            }
            "evidence" => {
                self.require("evidence")?;
                match arg.as_str() {
                    Some("scope") => {
                        json!({"notebook":saved["notebook"],"refresh":saved["scheduledFrom"].is_string(),
                        "previousCommit":saved["previousCommit"],"investigationDate":now(),
                        "challengeCheck":challenge_check(&saved),
                        "local":saved["local"].is_object().then(||local::describe(&saved["local"]))})
                    }
                    Some("facts") => record(&saved, false),
                    Some("record") => record(&saved, true),
                    Some("citations") => {
                        let findings = evidence::index(
                            &record(&saved, false),
                            self.run["research"]["web"] == true,
                        );
                        json!(findings.iter().map(|f|json!({"id":f["id"],"claim":f["claim"],"confidence":f["confidence"]})).collect::<Vec<_>>())
                    }
                    _ => bail!("Unknown evidence view"),
                }
            }
            "observe" => {
                self.require("evidence")?;
                fields(arg, &["requests", "options"])?;
                fields(&arg["options"], &["reserve"])?;
                let reserve = lenses(arg["options"].get("reserve"))?;
                if !reserve.is_empty() {
                    self.require("budget")?
                }
                let last = steps.last().context("Missing observation request")?;
                ensure!(
                    self.run["local"].is_object()
                        && self.run["research"]["web"] != true
                        && last["state"] == "complete"
                        && matches!(last["lens"].as_str(), Some(PLAN | CRITIC))
                        && last["output"]["observations"].is_null()
                        && fits(self.run, steps, &reserve),
                    "Local observations require an approved scope and an unused plan or challenge step"
                );
                self.observe(&arg["requests"], self.until(&allocation, reserve.len()))
                    .await?
            }
            "agents" => {
                fields(arg, &["lens", "tasks", "data", "options"])?;
                let worker = lens(&arg["lens"])?;
                let options = &arg["options"];
                fields(options, &["reserve", "keepLead", "format"])?;
                let reserve = lenses(options.get("reserve"))?;
                if !reserve.is_empty() {
                    self.require("budget")?
                }
                ensure!(
                    options.get("keepLead").is_none_or(V::is_boolean),
                    "Invalid continuity choice"
                );
                let keep = options["keepLead"] == true;
                let tasks = arg["tasks"]
                    .as_array()
                    .filter(|a| !a.is_empty() && a.len() <= 6)
                    .context("Choose a nonempty batch within the parallel limit")?;
                ensure!(
                    options.get("format").is_none()
                        || (options["format"] == "edition" && worker == FINAL && tasks.len() == 1),
                    "Choose edition format for a single synthesis"
                );
                if keep {
                    self.require("sessions")?;
                    ensure!(
                        self.run["research"]["lead"] == "resumed"
                            && matches!(worker, PLAN | FINAL)
                            && tasks.len() == 1,
                        "Lead continuity is unavailable for this call"
                    );
                }
                let tasks = tasks
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .filter(|s| !s.trim().is_empty() && s.len() <= 8192)
                            .map(str::to_owned)
                            .context("Invalid investigation task")
                    })
                    .collect::<Result<Vec<_>>>()?;
                let mut data = arg["data"].clone();
                ensure!(
                    data.is_object() && data.to_string().len() <= 256 * 1024,
                    "Expected bounded investigation data"
                );
                if worker == WORK && self.run["research"]["web"] == true {
                    self.require("evidence")?;
                    // No record, local evidence or caller-supplied metadata
                    // travels with the public question.
                    data = json!({"citeOrigins":true});
                }
                ensure!(
                    tasks.len() <= self.capacity(steps, worker, &[], &reserve),
                    "Research allowance exceeded"
                );
                let until = self.until(&allocation, reserve.len());
                V::Array(
                    self.dispatch(worker, tasks, data, until, &reserve, options)
                        .await?,
                )
            }
            _ => bail!("Unknown investigation command"),
        };
        Ok(Some(reply))
    }
}
