//! Trusted, read-only child stages. The Feature's writer lease owns dispatch.
//! Calls keep the Feature/Epic accounting identity and cancellation checks.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Assessment {
    Implementation,
    Final,
}

impl Assessment {
    fn title(self) -> &'static str {
        match self {
            Self::Implementation => "Implementation review",
            Self::Final => "Final audit",
        }
    }

    pub(super) fn admit(self, run: &mut Run) -> Result<()> {
        if run["composition"] != 1 {
            return Ok(());
        }
        let mut pin = hash(&json!([
            1,
            self.title(),
            run["head"],
            run["reviewCycle"],
            run["execution"],
            run["profile"]
        ]));
        if run["strategy"].is_object() {
            pin = hash(&json!([pin, run["strategy"], run["program_version"]]));
        }
        if run["assessment"]["state"] == "running" {
            ensure!(
                run["assessment"]["pin"] == pin,
                "Review input changed. Request a new review."
            );
            return Ok(());
        }
        let id = format!("assessment-{}", uuid::Uuid::new_v4());
        run["assessment"] = json!({"id":id,"pin":pin,"state":"running","title":self.title(),
            "created":now(),"head":run["head"],"version":1,"owner":run["id"]});
        run.checkpoint(self.title())
    }
}

// Commit each bounded read-only result separately. A restart between siblings
// reuses only the exact pinned request. No worker permit is held while waiting.
pub(super) fn invoke(run: &Run, role: &str, prompt: &str, cwd: &Path) -> Result<V> {
    let Some(id) = run["assessment"]["id"].as_str() else {
        return build::invoke(run, role, prompt, cwd, false);
    };
    ensure!(
        run["assessment"]["owner"] == run["id"]
            && run["assessment"]["head"] == run["head"]
            && run["assessment"]["state"] == "running"
            && matches!(role, "critic" | "reviewer" | "auditor"),
        "Invalid review invocation"
    );
    run.active()?;
    let fingerprint = hash(&json!([
        run["assessment"]["pin"],
        role,
        prompt,
        run["brief"]
    ]));
    let c = db(&run.root)?;
    if let Some(saved) = c
        .query_row(
            "SELECT body FROM trail_results WHERE child=? AND request=?",
            params![id, fingerprint],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(serde_json::from_str(&saved)?);
    }
    let slot = flock::Slot {
        child: id,
        request: &fingerprint,
        parse: build::parse,
    };
    let raw = flock::assessment(&run.root, run, role, &build::task(run, prompt), cwd, slot)?;
    build::parse(role, &raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn junction_resume_reuses_only_owned_saved_result() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        crate::workflows::initialize(root)?;
        let c = store(root)?;
        let mut run = Run {
            root: root.into(),
            value: json!({"id":"feature-x","runDir":root,"composition":1,
            "revision":1,"state":"running","stage":"review","head":"abc","brief":"acceptance"}),
        };
        c.execute(
            "INSERT INTO feature_runs VALUES('feature-x','x','x','running',1,1,?)",
            [run.to_string()],
        )?;
        trails::record(&c, &run, trails::Change::Start)?;
        Assessment::Implementation.admit(&mut run)?;
        let id = text(&run["assessment"], "id")?.to_string();
        let key = hash(&json!([
            run["assessment"]["pin"],
            "critic",
            "inspect",
            run["brief"]
        ]));
        c.execute(
            "INSERT INTO trail_results VALUES(?,?,?)",
            params![id, key, json!({"findings":[]}).to_string()],
        )?;
        let mut recovered = Run::load(root, "feature-x")?;
        Assessment::Implementation.admit(&mut recovered)?;
        assert_eq!(recovered["assessment"]["id"], id);
        assert_eq!(
            invoke(&recovered, "critic", "inspect", root)?,
            json!({"findings":[]})
        );
        assert!(invoke(&recovered, "builder", "inspect", root).is_err());
        recovered["head"] = json!("other");
        assert!(Assessment::Implementation.admit(&mut recovered).is_err());
        recovered["head"] = json!("abc");
        recovered["state"] = json!("cancelled");
        recovered.save()?;
        assert!(invoke(&recovered, "critic", "inspect", root).is_err());
        Ok(())
    }
}
