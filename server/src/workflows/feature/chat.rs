//! Chat uses the authenticated app path. A terminal cannot grant itself
//! permission by supplying a transcript, agent ID or approval flag.
use super::*;

fn targets(root: &Path, q: &V) -> Result<V> {
    ensure!(q["host"] == host::reference_id(root)?, "Trail host changed");
    owner_live(root, text(q, "conversation")?)?;
    ensure!(
        matches!(text(q, "verb")?, "resume" | "retry" | "retry baseline"),
        "Unknown Chat action"
    );
    let names = q["names"].as_array().context("Missing Trail targets")?;
    ensure!(
        (1..=2).contains(&names.len()),
        "Name one or two Feature Trails"
    );
    let c = store(root)?;
    let mut targets = Vec::new();
    for name in names {
        let key = name.as_str().context("Invalid Trail target")?;
        // Never substitute the latest run for a story with several attempts.
        let mut matches = c.prepare(
            "SELECT id FROM feature_runs WHERE id=?1 OR json_extract(body,'$.story')=?1 LIMIT 2",
        )?;
        let ids = matches
            .query_map([key], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(
            ids.len() == 1,
            "No unique Feature for {key}. Use the exact Trail reference."
        );
        let run = Run::load(root, &ids[0])?;
        ensure!(
            run["parent"].is_null()
                && run["question"].is_null()
                && matches!(text(&run, "state")?, "failed" | "interrupted"),
            "{key} is not a failed or interrupted standalone Feature"
        );
        ensure!(
            q["verb"] != "retry baseline" || failed_baseline(&run),
            "{key} has no failed baseline"
        );
        ensure!(
            !targets.iter().any(|v: &V| v["id"] == run.id()),
            "Duplicate Trail"
        );
        run.check_profile()?;
        targets.push(json!({"id":run.id(),"revision":run["revision"],"name":key}));
    }
    Ok(json!(targets))
}

pub(super) fn handle(root: &Path, q: &V) -> Result<V> {
    let c = store(root)?;
    if q["action"] == "feature_chat_targets" {
        let current = targets(root, q)?;
        let receipt = uuid::Uuid::new_v4().to_string();
        let body = json!({"host":q["host"],"conversation":q["conversation"],"verb":q["verb"],
            "names":q["names"],"targets":current});
        c.execute(
            "DELETE FROM feature_chat_receipts WHERE expires<=?",
            [now()],
        )?;
        c.execute(
            "INSERT INTO feature_chat_receipts VALUES(?,?,?)",
            params![receipt, now() + 30, body.to_string()],
        )?;
        return Ok(json!({"receipt":receipt}));
    }
    let body: String = c
        .query_row(
            "DELETE FROM feature_chat_receipts WHERE receipt=? AND expires>? RETURNING body",
            params![text(q, "receipt")?, now()],
            |row| row.get(0),
        )
        .context("Chat request expired or already used. Check Trails.")?;
    let q: V = serde_json::from_str(&body)?;
    let current = targets(root, &q)?;
    ensure!(
        current == q["targets"],
        "Trail changed. Check Trails before retrying."
    );
    // Run the same revision-checked path as the button, with no ability to
    // detach an owner, answer a question or override the approved settings.
    let mut results = Vec::new();
    for target in array(&current) {
        let source = json!({"conversation":q["conversation"],"action":q["verb"],
            "revision":target["revision"],"at":now()});
        let result = match control(root, target, "feature_resume", Some(source)) {
            Ok(_) => json!({"name":target["name"],"queued":true}),
            Err(e) => json!({"name":target["name"],"error":format!("{e:#}")}),
        };
        results.push(result);
    }
    Ok(json!({"results":results}))
}
