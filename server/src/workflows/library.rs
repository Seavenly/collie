//! Compact projections for Chat, background notifications and run history.
use super::*;
pub(super) fn templates() -> V {
    json!({"Investigate":{"roles":["reviewer","verifier"],"source":include_str!("../../../workflows/investigate.js")},
      "Perspectives":{"roles":["reviewer","critic"],"source":include_str!("../../../workflows/perspectives.js")}})
}
pub(super) fn finished(c: &Connection, r: &V) -> Result<()> {
    let mut item = evaluation::summary(r);
    item.as_object_mut().unwrap().remove("gaps");
    for k in ["program", "target", "owner", "created", "regenerate"] {
        item[k] = r[k].clone()
    }
    c.execute(
        "INSERT OR IGNORE INTO workflow_events(id,body) VALUES(?,?)",
        params![r["id"].as_str(), item.to_string()],
    )?;
    Ok(())
}
// Extract just the fields needed by a run row. In particular the home view
// can use run_recent in reverse order without parsing every stored report.
const ROW: &str = "SELECT rowid, json_object(
    'id',id, 'state',state, 'program',json_extract(body,'$.program'),
    'regenerate',json_extract(body,'$.regenerate'), 'target',json_extract(body,'$.target'), 'profile',json_extract(body,'$.profile'),
    'owner',json_extract(body,'$.owner'), 'created',json_extract(body,'$.created'),
    'head',json_extract(body,'$.pin.head'))
    FROM runs WHERE state!='invalid'";

fn item(row: &rusqlite::Row<'_>) -> Result<V> {
    Ok(serde_json::from_str(&row.get::<_, String>(1)?)?)
}

pub(super) fn recent(c: &Connection) -> Result<V> {
    let mut stmt = c.prepare(&format!(
        "{ROW} AND json_valid(body)
        ORDER BY state IN ('running','queued','cancelling') DESC, updated DESC,rowid DESC LIMIT 30"
    ))?;
    let mut rows = stmt.query([])?;
    let mut items = vec![];
    while let Some(row) = rows.next()? {
        items.push(item(row)?)
    }
    // Return the same catalog after edits and dismissals as on initial load.
    // A freshly initialized store can precede native engine setup.
    let native = c.table_exists(None, "feature_runs")? && c.table_exists(None, "flock_epics")?;
    let mut catalog = json!({
        "runs":items,"feed":events(c,&V::Null)?,"trailApi":definitions::contract(),"definitions":definitions::catalog(),"templates":templates(),"proposals":proposals::list(c)?,
        "quota":routing::quota(c)?,"config":settings(c)?,"version":1,
        "research":settings(c)?["programs"]["research"].is_null(),"dynamic":cfg!(all(target_os="linux",any(target_arch="x86_64",target_arch="aarch64")))
    });
    if native {
        catalog["reviewEstimates"] = review::estimates()?;
        catalog["features"] = feature::list(c, &V::Null)?["runs"].take();
        catalog["epics"] = V::Array(epic::store::list(c, false)?);
    }
    Ok(catalog)
}

/// A cursor is local to a single store. After a host replacement or a
/// database restore, establish a baseline without replaying old notices.
fn events(c: &Connection, q: &V) -> Result<V> {
    let after = q["after"].as_i64().unwrap_or(-1);
    let (stream, latest, waiting): (String, i64, i64) = c.query_row(
        "SELECT body,(SELECT coalesce(max(seq),0) FROM workflow_events),
            (SELECT count(*) FROM trail_runs WHERE state='waiting')
         FROM settings WHERE id='event_stream'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let mut seq = latest;
    let mut events = vec![];
    if (0..latest).contains(&after) && (q["stream"].is_null() || q["stream"] == stream) {
        let mut s =
            c.prepare("SELECT seq,body FROM workflow_events WHERE seq>? ORDER BY seq LIMIT 40")?;
        let mut rows = s.query([after])?;
        while let Some(r) = rows.next()? {
            seq = r.get(0)?;
            events.push(serde_json::from_str::<V>(&r.get::<_, String>(1)?)?);
        }
    }
    Ok(json!({"events":events,"cursor":seq,"stream":stream,"waiting":waiting}))
}

pub(super) fn browse(c: &Connection, q: &V) -> Result<V> {
    if q["action"] == "events" {
        return events(c, q);
    }
    if q["flock"] == true {
        return flock::activity::history(c, q);
    }
    let query = q["query"].as_str().unwrap_or("");
    let state = q["filter"].as_str().unwrap_or("");
    let before = q["before"].as_i64().unwrap_or(i64::MAX);
    ensure!(query.len() <= 256, "Search too long");
    // Include a state predicate only when requested so SQLite can use
    // run_queue. The query is literal text, including '%' and '_'.
    let predicate = if state.is_empty() { "" } else { "AND state=?3" };
    let mut s=c.prepare(&format!("{ROW} AND rowid<?1 {predicate} AND json_valid(body)
        AND (?2='' OR instr(lower(id||' '||coalesce(json_extract(body,'$.target'),'')
        ||' '||coalesce(json_extract(body,'$.program'),'')||' '||coalesce(json_extract(body,'$.profile'),'')
        ||' '||coalesce(json_extract(body,'$.pin.head'),'')),lower(?2))>0)
        ORDER BY rowid DESC LIMIT 51"))?;
    let mut rows = if state.is_empty() {
        s.query(params![before, query])?
    } else {
        s.query(params![before, query, state])?
    };
    let mut items = vec![];
    let mut next = None;
    while let Some(row) = rows.next()? {
        if items.len() == 50 {
            next = Some(row.get::<_, i64>(0)? + 1);
            break;
        }
        items.push(item(row)?);
    }
    let mut totals = vec![];
    let mut agg=c.prepare("SELECT json_extract(body,'$.profile'),count(*),total(json_extract(body,'$.input')),total(json_extract(body,'$.output')),total(json_extract(body,'$.unknown')),total(json_extract(body,'$.calls')) FROM workflow_events WHERE id NOT LIKE 'native:%' AND json_extract(body,'$.created')>=? GROUP BY 1 ORDER BY 2 DESC LIMIT 100")?;
    let mut rows = agg.query([now() - 30 * 86400])?;
    while let Some(r) = rows.next()? {
        totals.push(json!({"profile":r.get::<_,String>(0)?,"runs":r.get::<_,i64>(1)?,"input":r.get::<_,f64>(2)? as u64,"output":r.get::<_,f64>(3)? as u64,"unknown":r.get::<_,f64>(4)? as u64,"calls":r.get::<_,f64>(5)? as u64}));
    }
    Ok(json!({"matches":items,"next":next,"totals":totals}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resume_is_bounded_and_scoped_to_one_store() -> Result<()> {
        let root = tempfile::tempdir()?;
        initialize(root.path())?;
        let c = db(root.path())?;
        let start = events(&c, &V::Null)?;
        assert_eq!(start["waiting"], 0);
        for n in 1..=43 {
            c.execute(
                "INSERT INTO workflow_events(id,body) VALUES(?1,?2)",
                params![n, json!({"id":n}).to_string()],
            )?;
        }
        initialize(root.path())?;
        let page = events(
            &c,
            &json!({"stream":start["stream"],"after":start["cursor"]}),
        )?;
        assert_eq!(page["events"].as_array().unwrap().len(), 40);
        assert_eq!(page["cursor"], 40);
        let last = events(&c, &json!({"stream":start["stream"],"after":40}))?;
        assert_eq!(last["events"][2]["id"], 43);
        for q in [
            json!({"stream":"other","after":0}),
            json!({"after":500}),
            V::Null,
        ] {
            let result = events(&c, &q)?;
            assert_eq!(result["events"], json!([]));
            assert_eq!(result["cursor"], 43);
        }
        Ok(())
    }

    #[test]
    fn pages_are_stable_across_newer_results_and_invalid_rows() -> Result<()> {
        let root = tempfile::tempdir()?;
        initialize(root.path())?;
        let c = db(root.path())?;
        let insert = |n, state: &str| -> Result<()> {
            let id = format!("run-{n}");
            let body = json!({"program":"quick","target":"sample/tool#3","profile":"Work_100%","created":20,"pin":{"head":"abc123"}});
            c.execute(
                "INSERT INTO runs VALUES(?1,?1,'',?2,20,?3)",
                params![id, state, body.to_string()],
            )?;
            Ok(())
        };
        insert(0, "running")?;
        for n in 1..=101 {
            insert(n, "complete")?
        }
        c.execute(
            "INSERT INTO runs VALUES('bad','bad','','invalid',21,'{')",
            [],
        )?;
        let home = recent(&c)?;
        assert_eq!(home["runs"][0]["id"], "run-0");
        assert_eq!(home["runs"][1]["id"], "run-101");
        let mut q = json!({"action":"search","filter":"complete","query":"WORK_100%"});
        let first = browse(&c, &q)?;
        assert_eq!(first["matches"][0], home["runs"][1]);
        assert_eq!(first["matches"][49]["id"], "run-52");
        insert(102, "complete")?;
        q["before"] = first["next"].clone();
        let second = browse(&c, &q)?;
        assert_eq!(second["matches"][0]["id"], "run-51");
        q["before"] = second["next"].clone();
        let last = browse(&c, &q)?;
        assert_eq!(last["matches"][0]["id"], "run-1");
        assert_eq!(last["matches"].as_array().unwrap().len(), 1);
        assert!(last["next"].is_null());
        Ok(())
    }
}
