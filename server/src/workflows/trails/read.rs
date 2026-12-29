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
    let mut statement=c.prepare("SELECT seq + CASE WHEN state='waiting' THEN (2<<50)
        WHEN state IN ('queued','running','cancelling') THEN (1<<50) ELSE 0 END AS position,body
        FROM trail_runs WHERE position<?1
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
        PAGE + 1
    ])?;
    let (runs, next) = page(&mut rows, false)?;
    Ok(json!({"runs":runs,"next":next,"waiting":waiting}))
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
    let anchor = q["step"]
        .as_str()
        .map(|key| {
            c.query_row(
                "SELECT seq+1 FROM trail_nodes WHERE run=? AND key=?",
                params![id, key],
                |r| r.get::<_, i64>(0),
            )
            .context("Unknown trail step")
        })
        .transpose()?;
    let before = anchor.or_else(|| q["before"].as_i64()).unwrap_or(i64::MAX);
    let cursor = format!("{stream}:{id}:{before}:{version}");
    if q["since"] == cursor {
        return Ok(json!({"id":id,"cursor":cursor,"unchanged":true}));
    }
    let mut run: V = serde_json::from_str(&body)?;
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
    let mut statement=c.prepare("SELECT n.seq,CASE WHEN c.seq IS NULL THEN n.body ELSE
        json_set(n.body,'$.state',c.state,'$.provider',c.provider,'$.model',c.model,'$.effort',c.effort,
        '$.started',c.started,'$.finished',c.finished,'$.input',json_extract(c.usage,'$.input_tokens'),
        '$.output',json_extract(c.usage,'$.output_tokens')) END,n.key
        FROM trail_nodes n LEFT JOIN flock_calls c ON c.seq=n.call_id AND c.run=n.run
        WHERE n.run=? AND n.seq<? ORDER BY n.seq DESC LIMIT ?")?;
    let mut rows = statement.query(params![id, before, PAGE + 1])?;
    let (mut events, next) = page(&mut rows, true)?;
    events.reverse();
    Ok(
        json!({"id":id,"run":run,"events":events,"anchor":anchor,"next":next,"cursor":cursor,"legacy":legacy}),
    )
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
        ensure!(
            s["child"] == node["child"],
            "Story has moved to a different attempt"
        );
        &json!({"state":s["state"],"blockedBy":s["blockedBy"],"child":s["child"],
            "summary":s["summary"],"needsHuman":s["needsHuman"],"humanAction":s["humanAction"]})
    } else if key == "report" {
        if run["error"].is_string() {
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
