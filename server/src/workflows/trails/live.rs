//! Independent of the event page. Read compact snapshots under the inspector's
//! transaction, without advancing an Epic, changing a revision or acknowledging it.
use super::*;

const LIMIT: usize = 64;

pub(super) fn inspect(c: &Connection, id: &str, q: &V, run: &mut V) -> Result<String> {
    // These sequences are local to this database. A replaced stream must
    // never interpret viewing positions from the old database.
    let after = &q["visited"];
    let seq = after[0].as_i64();
    let history = after[1].as_i64();
    let position: (i64, i64) = c.query_row(
        "SELECT max(seq), (SELECT coalesce(max(seq),0) FROM trail_history WHERE run=?1)
        FROM trail_runs WHERE id=?1 OR json_extract(body,'$.parent')=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    run["position"] = json!(position);

    let mut changed = vec![];
    let mut live = vec![];
    if run["kind"] == "epic" {
        // A previous failed attempt is still available by key in History.
        // Only the controller's current slot belongs in Now. Bind both the
        // owning run and story before using any child facts or destinations.
        let mut stmt = c.prepare_cached(
            "WITH current AS (
                SELECT n.key,n.body, json_extract(n.body,'$.state') AS slot,
                    child.id,child.version,child.state,child.body AS summary,n.seq
                FROM trail_runs p, json_each(p.active,'$.stories') s
                JOIN trail_nodes n ON n.run=p.id AND n.key=json_extract(s.value,'$.key')
                LEFT JOIN trail_runs child ON child.id=json_extract(n.body,'$.child')
                    AND json_extract(child.body,'$.parent')=p.id
                    AND json_extract(child.body,'$.story')=s.key
                WHERE p.id=?1 AND json_extract(n.body,'$.story')=s.key)
            SELECT key,body,id,version,state,json_extract(summary,'$.stage'),json_extract(summary,'$.outcome')
            FROM current WHERE slot IN ('running','proposed','approved','waiting','needs-human','failed','interrupted','incomplete')
                OR (slot='built' AND json_extract(summary,'$.needsReview')=1)
            ORDER BY CASE WHEN slot IN ('proposed','approved') THEN 0
                WHEN slot='running' OR state='waiting' THEN 1 ELSE 2 END,seq DESC LIMIT ?2")?;
        let mut rows = stmt.query(params![id, LIMIT + 1])?;
        while let Some(row) = rows.next()? {
            let node: V = serde_json::from_str(&row.get::<_, String>(1)?)?;
            let mut item = json!({"key":row.get::<_,String>(0)?,"story":node["story"],
                "title":node["title"],"attempt":node["attempt"],"state":node["state"]});
            item["child"] = json!(row.get::<_, Option<String>>(2)?);
            item["childVersion"] = json!(row.get::<_, Option<i64>>(3)?);
            item["childState"] = json!(row.get::<_, Option<String>>(4)?);
            item["childStage"] = json!(row.get::<_, Option<String>>(5)?);
            if let Some(outcome) = row.get::<_, Option<String>>(6)? {
                item["outcome"] = serde_json::from_str(&outcome)?;
            }
            live.push(item);
        }
    }
    if let Some(since) = seq.filter(|&x| x < position.0) {
        // Include replaced attempts by their exact child ID, even when
        // finished slots have folded away. One summary per attempt.
        let mut stmt = c.prepare_cached(
            "SELECT n.key,n.body,r.id,r.state,json_extract(r.body,'$.stage')
            FROM trail_runs r JOIN trail_nodes n ON n.run=?1
                AND json_extract(n.body,'$.child')=r.id
            WHERE json_extract(r.body,'$.parent')=?1 AND r.seq>?2
                AND (json_extract(n.body,'$.kind')!='story'
                OR json_extract(n.body,'$.story')=json_extract(r.body,'$.story'))
            ORDER BY r.seq DESC LIMIT ?3",
        )?;
        let mut rows = stmt.query(params![id, since, LIMIT + 1])?;
        while let Some(row) = rows.next()? {
            let node: V = serde_json::from_str(&row.get::<_, String>(1)?)?;
            changed.push(
                json!({"key":row.get::<_,String>(0)?,"child":row.get::<_,String>(2)?,
                "title":node["title"],"story":node["story"],"attempt":node["attempt"],
                "state":row.get::<_,String>(3)?,"stage":row.get::<_,Option<String>>(4)?}),
            );
        }
    }
    if let Some(since) = history.filter(|&x| x < position.1) {
        let mut stmt = c.prepare_cached(
            "SELECT key,body FROM trail_history WHERE run=? AND seq>? AND
                coalesce(json_extract(body,'$.child'),'')='' ORDER BY seq DESC LIMIT ?",
        )?;
        let mut rows = stmt.query(params![id, since, LIMIT + 1])?;
        while let Some(row) = rows.next()? {
            let node: V = serde_json::from_str(&row.get::<_, String>(1)?)?;
            changed.push(json!({"key":format!("history-{}",row.get::<_,String>(0)?),
                "kind":"checkpoint","title":node["title"],"state":node["state"],"attempt":node["attempt"]}));
        }
    }
    run["liveMore"] = json!(live.len() > LIMIT);
    run["changesMore"] = json!(changed.len() > LIMIT);
    live.truncate(LIMIT);
    changed.truncate(LIMIT);
    run["live"] = V::Array(live);
    run["changes"] = V::Array(changed);
    Ok(hash(&json!([position, seq, history, run["live"]])))
}

pub(super) fn decorate(run: &V, events: &mut [V]) {
    for event in events.iter_mut().filter(|n| n["kind"] == "story") {
        if let Some(slot) = array(&run["live"])
            .iter()
            .find(|s| s["key"] == event["key"])
        {
            for field in ["child", "childState", "childStage", "outcome"] {
                event[field] = slot[field].clone();
            }
        }
    }
}
