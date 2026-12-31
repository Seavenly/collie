use super::*;

const PAGE: usize = 64;
const MAX_BYTES: usize = 2 * 1024 * 1024;

pub(in crate::workflows) fn query(c: &mut Connection, q: &V) -> Result<V> {
    let tx = c.transaction()?;
    let stream: String = tx.query_row(
        "SELECT body FROM settings WHERE id='event_stream'",
        [],
        |r| r.get(0),
    )?;
    let id = label(&q["id"]);
    let mut response = match label(&q["action"]) {
        "trails_list" => list(&tx, q)?,
        "trails_inspect" => inspect(&tx, q, id, &stream)?,
        "trails_evidence" => evidence(&tx, id, label(&q["key"]))?,
        _ => bail!("Unknown Trails request"),
    };
    if q["action"] == "trails_inspect" && response["run"]["id"] == id {
        response["resultToken"] = json!(
            tx.query_row(
                "SELECT token FROM trail_handoffs WHERE run=? AND seen=0",
                [id],
                |row| row.get::<_, String>(0)
            )
            .optional()?
        );
    }
    response["stream"] = json!(stream);
    tx.commit()?;
    Ok(response)
}

fn list(c: &Connection, q: &V) -> Result<V> {
    let query = label(&q["query"]);
    ensure!(query.len() <= 256, "Search too long");
    let waiting: i64 = c.query_row(
        "SELECT count(*) FROM trail_runs WHERE state='waiting'",
        [],
        |r| r.get(0),
    )?;
    // Three disjoint, exactly representable cursor ranges keep pending
    // decisions ahead of active and historical runs across page boundaries.
    // Group before filtering and paging so a busy report moves its review
    // into Running exactly once. Direct references to jobs remain valid.
    let mut statement=c.prepare("WITH reviews AS (
        SELECT t.id,max(t.seq,coalesce(j.seq,0)) AS seq,
            coalesce(j.state,t.state) AS state,
            CASE WHEN j.id IS NULL THEN t.body ELSE json_set(t.body,
                '$.state',j.state,'$.stage','Regenerating report',
                '$.created',json_extract(j.body,'$.created'),
                '$.updated',json_extract(j.body,'$.updated')) END AS body
        FROM trail_runs t LEFT JOIN trail_runs j ON j.seq=(
            SELECT seq FROM trail_runs WHERE ?8 AND json_extract(body,'$.regenerate')=t.id
            AND state IN ('running','queued','cancelling') ORDER BY seq DESC LIMIT 1)
        WHERE NOT ?8 OR json_extract(t.body,'$.regenerate') IS NULL
            OR NOT EXISTS (SELECT 1 FROM trail_runs p WHERE p.id=json_extract(t.body,'$.regenerate'))
    ) SELECT seq + CASE WHEN state='waiting' THEN (2<<50)
        WHEN state IN ('queued','running','cancelling') THEN (1<<50) ELSE 0 END AS position,body
        FROM reviews WHERE position<?1 AND (?9 OR id NOT LIKE 'assessment-%')
        AND (?2='' OR state=?2 OR (?2='active' AND state IN ('running','queued','cancelling')))
        AND (?3='' OR json_extract(body,'$.kind')=?3)
        AND (?4='' OR json_extract(body,'$.repo')=?4)
        AND (?5='' OR json_extract(body,'$.profile')=?5)
        AND (?6='' OR instr(lower(id||' '||json_extract(body,'$.program')||' '||json_extract(body,'$.target')
            ||' '||json_extract(body,'$.repo')||' '||ifnull(json_extract(body,'$.profile'),'')
            ||' '||ifnull(json_extract(body,'$.story'),'')||' '||ifnull(json_extract(body,'$.epic'),'')
            ||' '||json_extract(body,'$.head')),lower(?6))>0)
        ORDER BY position DESC LIMIT ?7")?;
    let mut rows = statement.query(params![
        q["before"].as_i64().unwrap_or(i64::MAX),
        label(&q["filter"]),
        label(&q["kind"]),
        label(&q["repo"]),
        label(&q["profile"]),
        query,
        PAGE + 1,
        q["groupReports"] == true,
        q["junction"] == true
    ])?;
    let (mut runs, next) = page(&mut rows, false)?;
    if q["junction"] == true {
        let mut lookup = c.prepare(WAITING_CHILDREN)?;
        for run in &mut runs {
            waiting_children(&mut lookup, run)?;
        }
    }
    Ok(json!({"runs":runs,"next":next,"waiting":waiting}))
}

// Traverse indexed ownership edges independently of Runs pagination and
// filters. Bound recursion even if a legacy store contains a cycle.
const WAITING_CHILDREN: &str = "WITH RECURSIVE family(id,depth) AS (
    SELECT ?1,0 UNION ALL
    SELECT r.id, f.depth+1 FROM family f JOIN trail_runs r
    ON json_extract(r.body,'$.parent')=f.id WHERE f.depth<8 AND r.id!=?1)
    SELECT DISTINCT r.id FROM family f JOIN trail_runs r ON r.id=f.id
    WHERE f.depth>0 AND r.state='waiting' AND r.id NOT LIKE 'assessment-%'
    ORDER BY r.id LIMIT 9";

fn waiting_children(stmt: &mut rusqlite::Statement<'_>, run: &mut V) -> Result<()> {
    let owners = stmt
        .query_map([run["id"].as_str()], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !owners.is_empty() {
        run["waitingChildren"] = json!(owners);
    }
    Ok(())
}

fn inspect(c: &Connection, q: &V, id: &str, stream: &str) -> Result<V> {
    let (version, legacy, body): (i64, bool, String) = c
        .query_row(
            "SELECT version,legacy,body FROM trail_runs WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .context("Unknown trail")?;
    // A shared step may be older than the latest page. Include it as the newest
    // row on a stable page, returning the cursor for normal page navigation.
    let junction = q["junction"] == true;
    let history = junction && q["history"] == true;
    let anchor = q["step"]
        .as_str()
        .map(|key| {
            c.query_row(
                if history {
                    "SELECT seq+1 FROM trail_history WHERE run=? AND key=?"
                } else {
                    "SELECT seq+1 FROM trail_nodes WHERE run=? AND key=?"
                },
                params![
                    id,
                    if history {
                        key.strip_prefix("history-").context("Invalid checkpoint")?
                    } else {
                        key
                    }
                ],
                |r| r.get::<_, i64>(0),
            )
            .context("Unknown trail step")
        })
        .transpose()?;
    let before = anchor.or_else(|| q["before"].as_i64()).unwrap_or(i64::MAX);
    // Include job progress in the cursor without changing review approval revisions.
    let job_seq: i64 = c.query_row(
        "SELECT coalesce(max(seq),0) FROM trail_runs WHERE json_extract(body,'$.regenerate')=?",
        [id],
        |r| r.get(0),
    )?;
    let grouped = q["groupReports"] == true;
    let expanded = q["completed"] == true || anchor.is_some();
    let preview = if junction && !history {
        q["expand"].as_str().map(|key|c.query_row("SELECT child.id,child.version FROM trail_nodes n
            JOIN trail_runs child ON child.id=json_extract(n.body,'$.child')
            WHERE n.run=? AND n.key=? AND json_extract(child.body,'$.parent')=n.run AND child.id!=n.run",
            params![id,key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))).optional()).transpose()?.flatten()
    } else {
        None
    };
    let mut run: V = serde_json::from_str(&body)?;
    if junction {
        waiting_children(&mut *c.prepare_cached(WAITING_CHILDREN)?, &mut run)?;
    }
    if junction {
        run["junction"] = json!(true);
        run["ownerControlled"] = json!(super::assessment(id));
        let feature = if super::assessment(id) {
            label(&run["parent"])
        } else {
            id
        };
        if feature.starts_with("feature-") && run["story"].is_string() {
            let binding=c.query_row("SELECT p.epic,p.id FROM feature_runs f JOIN flock_epics p
                ON json_extract(f.body,'$.parent')=p.id, json_each(p.body,'$.stories') s, json_each(s.value,'$.runs') a
                WHERE f.id=? AND s.key=? AND s.key=json_extract(f.body,'$.story') AND a.value=f.id",
                params![feature,run["story"].as_str()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
            if let Some((key, source)) = binding {
                run["epic"] = json!(key);
                run["epicSource"] = json!(source);
            }
        }
    }
    let progress = if junction && !history {
        live::inspect(c, id, q, &mut run)?
    } else {
        String::new()
    };
    let source = &run["epicSource"];
    let waiting = &run["waitingChildren"];
    let selected = if junction && !history {
        q["selected"].as_str().filter(|s| s.len() <= 512)
    } else {
        None
    };
    let cursor = format!(
        "{stream}:{id}:{before}:{version}:{job_seq}:{grouped}:{junction}:{history}:{expanded}:{preview:?}:{waiting}:{source}:{progress}:{selected:?}"
    );
    if q["since"] == cursor {
        return Ok(json!({"id":id,"cursor":cursor,"unchanged":true}));
    }
    if super::assessment(id) {
        run["callsUsed"] = json!(c.query_row(
            "SELECT count(call_id) FROM trail_nodes WHERE run=?",
            [id],
            |r| r.get::<_, i64>(0)
        )?);
    }
    if run["callsUsed"].is_null() {
        let used: i64 = c.query_row(
            "SELECT count(*) FROM flock_calls WHERE run=?1 OR parent=?1",
            [id],
            |r| r.get(0),
        )?;
        if used != 0 || !legacy {
            run["callsUsed"] = json!(used);
        }
    }
    if junction {
        run["historyAvailable"] = json!(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM trail_history WHERE run=?)",
            [id],
            |r| r.get::<_, bool>(0)
        )?);
    }
    if history {
        let mut stmt=c.prepare("SELECT seq,body,'history-'||key FROM trail_history WHERE run=? AND seq<? ORDER BY seq DESC LIMIT ?")?;
        let mut rows = stmt.query(params![id, before, PAGE + 1])?;
        let (mut events, next) = page(&mut rows, true)?;
        events.reverse();
        return Ok(
            json!({"id":id,"run":run,"events":events,"next":next,"cursor":cursor,"legacy":legacy,"history":true,"anchor":anchor}),
        );
    }
    // Small groups fit naturally. Keep large groups collapsed without changing
    // the underlying ordering, and keep unresolved attempts in the live view.
    let completed = if junction {
        c.query_row("SELECT count(*) FROM trail_nodes n JOIN trail_runs child
            ON child.id=json_extract(n.body,'$.child') AND json_extract(child.body,'$.parent')=n.run
            WHERE n.run=? AND child.state='complete' AND json_extract(child.body,'$.needsReview') IS NOT 1 AND json_extract(n.body,'$.state') IN ('built','complete','done','landed','reviewed')",[id],|r|r.get::<_,i64>(0))?
    } else {
        0
    };
    let collapse = completed > 6 && !expanded;
    if completed > 6 {
        run["completedChildren"] = json!(completed);
    }
    let mut statement=c.prepare("SELECT n.seq,CASE WHEN c.seq IS NULL THEN n.body ELSE
        json_set(n.body,'$.state',c.state,'$.provider',c.provider,'$.model',c.model,'$.effort',c.effort,
        '$.started',c.started,'$.finished',c.finished,'$.input',json_extract(c.usage,'$.input_tokens'),
        '$.output',json_extract(c.usage,'$.output_tokens')) END,n.key
        FROM trail_nodes n LEFT JOIN flock_calls c ON c.seq=n.call_id AND (c.run=n.run OR (n.run LIKE 'assessment-%' AND c.run=(SELECT json_extract(body,'$.parent') FROM trail_runs WHERE id=n.run)))
        WHERE n.run=? AND n.seq<? AND (NOT ? OR n.key=? OR json_extract(n.body,'$.kind')!='story'
        OR json_extract(n.body,'$.child') IS NOT NULL
        OR json_extract(n.body,'$.state') IN ('proposed','approved','running','waiting','needs-human','failed'))
        AND (NOT ? OR n.key=? OR NOT EXISTS(SELECT 1 FROM trail_runs child
          WHERE child.id=json_extract(n.body,'$.child') AND json_extract(child.body,'$.parent')=n.run
          AND child.state='complete' AND json_extract(child.body,'$.needsReview') IS NOT 1 AND json_extract(n.body,'$.state') IN ('built','complete','done','landed','reviewed')))
        ORDER BY n.seq DESC LIMIT ?")?;
    let mut rows = statement.query(params![
        id,
        before,
        junction,
        q["step"].as_str().or(selected),
        collapse,
        selected,
        PAGE + 1
    ])?;
    let (mut events, next) = page(&mut rows, true)?;
    events.reverse();
    live::decorate(&run, &mut events);
    if let Some((child, _)) = preview
        && let Some(node) = events
            .iter_mut()
            .find(|event| event["key"] == q["expand"] && event["child"] == child)
    {
        let mut stmt=c.prepare("SELECT n.key,json_extract(n.body,'$.title'),coalesce(c.state,json_extract(n.body,'$.state'),'')
            FROM trail_nodes n LEFT JOIN flock_calls c ON c.seq=n.call_id WHERE n.run=?
            AND json_extract(n.body,'$.kind')!='story'
            AND (n.run NOT LIKE 'feature-%' OR json_extract(n.body,'$.kind') IN ('stage','decision'))
            ORDER BY n.seq DESC LIMIT 6")?;
        let mut steps=stmt.query_map([child],|r|Ok(json!({"key":r.get::<_,String>(0)?,"title":r.get::<_,Option<String>>(1)?,"state":r.get::<_,String>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        steps.reverse();
        node["preview"] = json!(steps);
    }
    if job_seq > 0 {
        let history = report_history(c, id)?;
        if grouped && let Some(report) = events.iter_mut().find(|n| n["key"] == "report") {
            let latest = &history[0];
            match label(&latest["state"]) {
                "running" | "queued" | "cancelling" => {
                    report["title"] = json!("Regenerate report");
                    report["state"] = latest["state"].clone();
                    report["started"] = latest["created"].clone();
                    report["finished"] = V::Null;
                }
                "failed" | "interrupted" => {
                    report["title"] = json!("Report update failed");
                    report["state"] = latest["state"].clone();
                }
                _ => {}
            }
        }
        run["reportHistory"] = json!(history);
    }
    Ok(
        json!({"id":id,"run":run,"events":events,"anchor":anchor,"next":next,"cursor":cursor,"legacy":legacy}),
    )
}

fn report_history(c: &Connection, id: &str) -> Result<Vec<V>> {
    // Read compact snapshots, loading diagnostics only for failed attempts.
    let mut stmt = c.prepare(
        "SELECT id,state,json_extract(body,'$.created'),
            CASE WHEN state IN ('failed','interrupted') THEN coalesce(
                (SELECT json_extract(s.value,'$.error') FROM runs r, json_each(r.body,'$.steps') s
                 WHERE r.id=t.id AND json_extract(s.value,'$.state')='failed'
                 ORDER BY s.key DESC LIMIT 1), json_extract(body,'$.summary')) END
         FROM trail_runs t WHERE json_extract(body,'$.regenerate')=?
         ORDER BY state IN ('queued','running','cancelling') DESC, seq DESC LIMIT 64",
    )?;
    let mut history = stmt.query_map([id], |row| {
        let reason = row.get::<_,Option<String>>(3)?.unwrap_or_default();
        let message = if reason.contains("claims an absence") && reason.starts_with("Review page:") {
            "The walkthrough claimed something was missing without evidence. The previous report is unchanged."
        } else {&reason};
        Ok(json!({"id":row.get::<_,String>(0)?,"state":row.get::<_,String>(1)?,
            "created":row.get::<_,Option<i64>>(2)?,"error":short(message,200)}))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    let first = c.query_row(
        "SELECT id,created FROM trail_report_versions WHERE source=?", [id],
        |r|Ok(json!({"id":r.get::<_,String>(0)?,"state":"original","created":r.get::<_,i64>(1)?}))
    ).optional()?;
    history.extend(first);
    Ok(history)
}

fn page(rows: &mut rusqlite::Rows<'_>, events: bool) -> Result<(Vec<V>, Option<i64>)> {
    let mut values = Vec::new();
    let mut last = None;
    let mut total = 0;
    while let Some(row) = rows.next()? {
        let seq: i64 = row.get(0)?;
        let data: String = row.get(1)?;
        total += data.len();
        if values.len() == PAGE || total > MAX_BYTES {
            ensure!(last.is_some(), "Trail entry exceeds display limit");
            return Ok((values, last));
        }
        let mut value: V = serde_json::from_str(&data)?;
        value["seq"] = seq.into();
        if events {
            value["key"] = row.get::<_, String>(2)?.into();
        }
        values.push(value);
        last = Some(seq);
    }
    Ok((values, None))
}

// Only dereference an indexed output owned by this run. Never accept a
// client-provided JSON path or read from the filesystem.
fn evidence(c: &Connection, id: &str, key: &str) -> Result<V> {
    let raw: String = c
        .query_row(
            "SELECT body FROM trail_nodes WHERE run=? AND key=?",
            params![id, key],
            |r| r.get(0),
        )
        .context("Unknown trail step")?;
    let node: V = serde_json::from_str(&raw)?;
    ensure!(node["evidence"] == true, "No evidence for this step");
    let table = if id.starts_with("feature-") {
        "feature_runs"
    } else if id.starts_with("epic-") {
        "flock_epics"
    } else {
        "runs"
    };
    let raw: String = c
        .query_row(&format!("SELECT body FROM {table} WHERE id=?"), [id], |r| {
            r.get(0)
        })
        .context("Source run unavailable")?;
    let run: V = serde_json::from_str(&raw)?;
    let value = if let Some(plan) = node["plan"].as_str() {
        [&run["plan"], &run["priorPlan"]]
            .into_iter()
            .find(|v| hash(v) == plan)
            .context("This plan was superseded and is no longer available")?
    } else if let Some(interview) = node["interview"].as_str() {
        ensure!(
            hash(&run["question"]) == interview,
            "These questions have already been answered"
        );
        &run["question"]
    } else if let Some(i) = node["index"].as_u64() {
        let step = &run["steps"][i as usize];
        if step["error"].is_string() {
            &step["error"]
        } else {
            &step["output"]
        }
    } else if let Some(i) = node["ledger"].as_u64() {
        &run["ledger"][i as usize]
    } else if let Some(i) = node["journal"].as_u64() {
        &run["journal"][i as usize]
    } else if let Some(i) = node["receipt"].as_u64() {
        &run["deliveries"][i as usize]
    } else if let Some(i) = node["choice"].as_u64() {
        &run["decisions"][i as usize]
    } else if let Some(story) = node["story"].as_str() {
        let s = &run["stories"][story];
        if s["child"] != node["child"]
            && let Some(child) = node["child"].as_str()
        {
            ensure!(
                array(&s["runs"]).contains(&node["child"]),
                "Attempt unavailable"
            );
            let state:String=c.query_row("SELECT state FROM feature_runs WHERE id=? AND json_extract(body,'$.parent')=? AND json_extract(body,'$.story')=?",
                params![child,id,story],|r|r.get(0)).context("Attempt unavailable")?;
            return Ok(
                json!({"id":id,"key":key,"text":serde_json::to_string_pretty(&json!({"child":child,"state":state,"story":story}))?,"truncated":false}),
            );
        }
        ensure!(
            s["child"] == node["child"],
            "Story has moved to a different attempt"
        );
        &json!({"state":s["state"],"blockedBy":s["blockedBy"],"child":s["child"],
            "summary":s["summary"],"needsHuman":s["needsHuman"],"humanAction":s["humanAction"]})
    } else if key == "report" {
        if table == "feature_runs" && run["partialReport"].is_string() {
            &run["partialReport"]
        } else if table == "feature_runs"
            && matches!(label(&run["state"]), "failed" | "interrupted" | "cancelled")
        {
            // Older runs only stored an error. Render without altering history.
            &json!(feature::partial_report(&run))
        } else if run["error"].is_string() {
            &run["error"]
        } else {
            &run["report"]
        }
    } else if key == "draft" {
        let d = &run["review_delivery"];
        &json!({"state":d["state"],"url":d["url"],"id":d["id"]})
    } else {
        bail!("Evidence unavailable")
    };
    ensure!(!value.is_null(), "Evidence no longer available");
    let text = match value.as_str() {
        Some(s) => s.to_owned(),
        None => serde_json::to_string_pretty(value)?,
    };
    let limit = 256 * 1024;
    Ok(json!({"id":id,"key":key,"text":short(&text,limit),"truncated":text.len()>limit}))
}
