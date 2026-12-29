//! Keep the task projection small. Record notices in the same transaction as
//! each checkpoint so a restart cannot lose or duplicate a decision.
use super::*;

pub(in crate::workflows) fn install(c: &Connection) -> Result<()> {
    history_index(c)?;
    for (table, program) in [("feature_runs", "Feature"), ("flock_epics", "Epic")] {
        c.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS notify_{table}
            AFTER UPDATE OF state ON {table}
            WHEN new.state != old.state AND new.state NOT IN ('running','queued','cancelling')
            BEGIN
              INSERT OR IGNORE INTO workflow_events(id,body) VALUES(
                'native:'||new.id||':'||new.revision,
                json_object('id',new.id,'revision',new.revision,'created',new.updated,
                  'state',new.state,'program','{program}','owner',json_extract(new.body,'$.owner'),
                  'target',substr(coalesce(nullif(json_extract(new.body,'$.story'),''),
                  json_extract(new.body,'$.epic'),json_extract(new.body,'$.goal'),new.id),1,120)));
            END;"
        ))?;
    }
    Ok(())
}

pub(in crate::workflows) fn progress(c: &Connection, snapshot: &mut V) -> Result<()> {
    let mut stmt=c.prepare("SELECT id,state,json_extract(body,'$.owner'),json_extract(body,'$.stage') FROM (
        SELECT id,state,updated,body FROM feature_runs WHERE state IN ('waiting','running','queued')
        UNION ALL SELECT id,state,updated,body FROM flock_epics WHERE state IN ('waiting','running','queued')
    ) ORDER BY state='waiting' DESC,updated DESC LIMIT 64")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let Some(owner) = row.get::<_, Option<String>>(2)? else {
            continue;
        };
        let Some(agent) = snapshot["agents"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .find(|v| v["id"] == owner)
        else {
            continue;
        };
        let id: String = row.get(0)?;
        let state: String = row.get(1)?;
        let stage = row
            .get::<_, Option<String>>(3)?
            .unwrap_or_else(|| state.clone());
        let kind = if id.starts_with("feature-") {
            "Feature"
        } else {
            "Epic"
        };
        let waiting = state == "waiting";
        let w = &mut agent["workflow"];
        let count = w["count"].as_u64().unwrap_or(0) + 1;
        if w.is_null() || waiting && w["waiting"] != true {
            let title = if waiting {
                format!("{kind} · {stage} needs you")
            } else {
                format!("{kind} · {stage}")
            };
            *w = json!({"id":id,"title":title,"waiting":waiting});
        }
        w["count"] = json!(count);
    }
    Ok(())
}

// Keep an unresolved result visible after inspection and reconnect. A new
// run replaces the old result, even when that newer run has already finished.
pub(in crate::workflows) fn failures(c: &Connection, snapshot: &mut V) -> Result<()> {
    let mut query = c.prepare(
        "SELECT h.id,h.state,coalesce(f.revision,e.revision,json_extract(r.body,'$.revision'),0),
                json_extract(f.body,'$.stage'),json_extract(f.body,'$.story'),
                substr(json_extract(f.body,'$.error'),1,8192)
         FROM flock_history h
         LEFT JOIN feature_runs f ON f.id=h.id
         LEFT JOIN flock_epics e ON e.id=h.id
         LEFT JOIN runs r ON r.id=h.id
         WHERE h.seq=(SELECT latest.seq FROM flock_history latest
              LEFT JOIN feature_runs child ON child.id=latest.id
              WHERE latest.owner=? AND json_extract(child.body,'$.parent') IS NULL
              ORDER BY latest.seq DESC LIMIT 1)
           AND h.state IN ('failed','interrupted')",
    )?;
    for agent in snapshot["agents"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .filter(|a| a["workflow"].is_null())
    {
        let mut rows = query.query([agent["id"].as_str()])?;
        if let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let interrupted = row.get::<_, String>(1)? == "interrupted";
            let stage = row.get::<_, Option<String>>(3)?.unwrap_or_default();
            let mut title = if interrupted {
                let step = match stage.as_str() {
                    "setup" => "Setup",
                    "build" => "Build",
                    "plan" => "Planning",
                    "review" | "final-review" => "Review",
                    _ if id.starts_with("epic-") => "Epic",
                    _ => "Trail",
                };
                if id.starts_with("feature-") || id.starts_with("epic-") {
                    format!("{step} interrupted · Review and resume")
                } else {
                    "Trail interrupted · Inspect run".into()
                }
            } else if id.starts_with("feature-") {
                let error: Option<String> = row.get(5)?;
                feature::failure_title(&stage, error.as_deref().unwrap_or_default())
            } else if id.starts_with("epic-") {
                "Epic failed · Inspect run".into()
            } else {
                "Trail failed · Inspect run".into()
            };
            if let Some(story) = row.get::<_, Option<String>>(4)?.filter(|s| !s.is_empty()) {
                title = format!("{story} · {title}");
            }
            let mut issue = json!({"id":id,"revision":row.get::<_,u64>(2)?,"title":title});
            if interrupted {
                issue["interrupted"] = true.into();
            }
            // Older clients understand only the existing feature failure field.
            let key = if !interrupted && id.starts_with("feature-") {
                "feature_failure"
            } else {
                "trail_issue"
            };
            agent[key] = issue;
        }
    }
    Ok(())
}

// Use a shared insertion sequence so page cursors stay stable when a long
// running Feature or Epic receives new checkpoints. Never page over reports.
fn history_index(c: &Connection) -> Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(c, rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS flock_history(
        seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,state TEXT NOT NULL,
        program TEXT,target TEXT,profile TEXT,owner TEXT,created INTEGER,head TEXT);
        CREATE INDEX IF NOT EXISTS flock_history_state ON flock_history(state,seq);
        CREATE INDEX IF NOT EXISTS flock_history_by_owner ON flock_history(owner,seq);",
    )?;
    let mut seed = Vec::new();
    for (table, head) in [
        ("runs", "$.pin.head"),
        ("feature_runs", "$.head"),
        ("flock_epics", "$.tip"),
    ] {
        let projection = |prefix: &str| {
            let field = |name: &str| format!("json_extract({prefix}body,'$.{name}')");
            let (program, target) = match table {
                "feature_runs" => (
                    "'Feature'".to_owned(),
                    format!("coalesce(nullif({},''),{})", field("story"), field("goal")),
                ),
                "flock_epics" => ("'Epic'".to_owned(), field("epic")),
                _ => (field("program"), field("target")),
            };
            format!(
                "{prefix}id,{prefix}state,{program},substr({target},1,512),
                {},{},coalesce({},{prefix}updated),json_extract({prefix}body,'{head}')",
                field("profile"),
                field("owner"),
                field("created")
            )
        };
        let columns = projection("");
        let inserted = projection("new.");
        tx.execute_batch(&format!(
            "
            CREATE TRIGGER IF NOT EXISTS index_{table} AFTER INSERT ON {table}
            WHEN json_valid(new.body) AND new.state!='invalid'
            BEGIN
                INSERT INTO flock_history(id,state,program,target,profile,owner,created,head)
                VALUES({inserted});
            END;
            CREATE TRIGGER IF NOT EXISTS update_{table} AFTER UPDATE ON {table}
            WHEN json_valid(new.body)
            BEGIN
                UPDATE flock_history SET state=new.state,owner=json_extract(new.body,'$.owner'),
                  head=json_extract(new.body,'{head}') WHERE id=new.id;
            END;
            CREATE TRIGGER IF NOT EXISTS delete_{table} AFTER DELETE ON {table}
            BEGIN DELETE FROM flock_history WHERE id=old.id; END;"
        ))?;
        seed.push(format!(
            "SELECT {columns} FROM {table} WHERE state!='invalid' AND json_valid(body)
            AND NOT EXISTS (SELECT 1 FROM flock_history h WHERE h.id={table}.id)"
        ));
    }
    tx.execute_batch(&format!(
        "INSERT INTO flock_history(id,state,program,target,profile,owner,created,head)
        {} ORDER BY 7",
        seed.join(" UNION ALL ")
    ))?;
    tx.commit()?;
    Ok(())
}

pub(in crate::workflows) fn history(c: &Connection, q: &V) -> Result<V> {
    let query = q["query"].as_str().unwrap_or_default();
    ensure!(query.len() <= 256, "Search too long");
    let before = q["before"].as_i64().unwrap_or(i64::MAX);
    let state = q["filter"].as_str().unwrap_or_default();
    let mut stmt = c.prepare(
        "SELECT seq,json_object('id',id,'state',state,'program',program,
        'target',target,'profile',profile,'owner',owner,'created',created,'head',head)
        FROM flock_history WHERE seq<?1 AND state!='invalid' AND (?2='' OR state=?2)
        AND (?3='' OR instr(lower(id||' '||program||' '||coalesce(target,'')||' '||
           coalesce(profile,'')||' '||coalesce(head,'')),lower(?3))>0)
        ORDER BY seq DESC LIMIT 51",
    )?;
    let mut rows = stmt.query(params![before, state, query])?;
    let mut items = Vec::new();
    let mut next = None;
    while let Some(row) = rows.next()? {
        if items.len() == 50 {
            next = Some(row.get::<_, i64>(0)? + 1);
            break;
        }
        items.push(serde_json::from_str::<V>(&row.get::<_, String>(1)?)?);
    }
    // Attribute every call to its immediate run, once, including child work.
    let mut totals = vec![];
    let mut agg=c.prepare("WITH usage AS (
        SELECT json_extract(body,'$.profile') AS profile,id AS run,json_extract(body,'$.input') AS i,
            json_extract(body,'$.output') AS o,json_extract(body,'$.unknown') AS u,json_extract(body,'$.calls') AS n
        FROM workflow_events WHERE id NOT LIKE 'native:%' AND json_extract(body,'$.created')>=?1
        UNION ALL SELECT h.profile,f.run,json_extract(f.usage,'$.input_tokens'),
            json_extract(f.usage,'$.output_tokens'),f.usage IS NULL,1
        FROM flock_calls f JOIN flock_history h ON h.id=f.run WHERE f.started>=?1)
        SELECT coalesce(profile,'Default'),count(DISTINCT run),total(i),total(o),total(u),total(n)
        FROM usage GROUP BY 1 ORDER BY 2 DESC LIMIT 100")?;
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
    fn latest_issues_survive_refresh_and_clear_after_recovery() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        initialize(root)?;
        feature::store(root)?;
        epic::recover(root)?;
        let c = db(root)?;
        install(&c)?;
        for (id, owner, state) in [
            ("feature-a", "a", "interrupted"),
            ("feature-b", "b", "failed"),
        ] {
            let body =
                json!({"owner":owner,"stage":"build","error":"private log","story":"TEST-1"});
            c.execute(
                "INSERT INTO feature_runs VALUES(?1,?1,?1,?2,7,?3,?4)",
                params![id, state, now(), body.to_string()],
            )?;
        }
        c.execute(
            "INSERT INTO runs VALUES('generic','generic','','interrupted',1,?)",
            [json!({"program":"quick","owner":"c"}).to_string()],
        )?;
        c.execute(
            "INSERT INTO flock_epics VALUES('epic-demo','TEST-1','interrupted',1,'receipt',4,?)",
            [json!({"owner":"d"}).to_string()],
        )?;
        let load = || -> Result<V> {
            let mut snapshot = json!({"agents":[{"id":"a"},{"id":"b"},{"id":"c"},{"id":"d"}]});
            failures(&c, &mut snapshot)?;
            Ok(snapshot["agents"].take())
        };
        let rows = load()?;
        assert_eq!(rows, load()?);
        assert_eq!(rows[0]["trail_issue"]["interrupted"], true);
        assert_eq!(rows[1]["feature_failure"]["id"], "feature-b");
        assert_eq!(rows[2]["trail_issue"]["id"], "generic");
        assert_eq!(rows[3]["trail_issue"]["id"], "epic-demo");
        assert!(!rows.to_string().contains("private log"));
        c.execute(
            "UPDATE feature_runs SET state='running' WHERE id='feature-a'",
            [],
        )?;
        c.execute(
            "INSERT INTO feature_runs VALUES('feature-c','c','c','complete',1,3,?)",
            [json!({"owner":"b"}).to_string()],
        )?;
        let after = load()?;
        assert!(after[0]["trail_issue"].is_null() && after[1]["feature_failure"].is_null());
        Ok(())
    }

    #[test]
    fn upgrades_keep_waits_and_page_cursors_stable() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        initialize(root)?;
        feature::recover(root)?;
        epic::recover(root)?;
        let c = db(root)?;
        c.execute(
            "INSERT INTO runs VALUES('old','old','','complete',1,?)",
            [json!({"program":"quick","target":"demo/app#42","created":1}).to_string()],
        )?;
        install(&c)?;
        for n in 0..51 {
            let id = format!("feature-{n}");
            let body = json!({"goal":format!("Fix {n}%_"),"profile":"Work","owner":"task","stage":"plan","created":n+2});
            c.execute(
                "INSERT INTO feature_runs VALUES(?1,?1,?1,'running',1,?2,?3)",
                params![id, now(), body.to_string()],
            )?;
        }
        let first = history(&c, &json!({}))?;
        assert_eq!(first["matches"][0]["id"], "feature-50");
        assert_eq!(first["matches"].as_array().unwrap().len(), 50);
        c.execute(
            "UPDATE feature_runs SET state='waiting',revision=2 WHERE id='feature-0'",
            [],
        )?;
        c.execute(
            "UPDATE feature_runs SET state='waiting',revision=3 WHERE id='feature-0'",
            [],
        )?;
        install(&c)?;
        let catalog = library::recent(&c)?;
        assert_eq!(catalog["features"][0]["id"], "feature-0");
        assert_eq!(catalog["features"][0]["state"], "waiting");
        assert_eq!(catalog["epics"], json!([]));
        let page = history(&c, &json!({"before":first["next"]}))?;
        assert_eq!(page["matches"].as_array().unwrap().len(), 2);
        assert_eq!(page["matches"][1]["id"], "old");
        let mut snapshot = json!({"agents":[{"id":"task"}]});
        progress(&c, &mut snapshot)?;
        assert_eq!(snapshot["agents"][0]["workflow"]["id"], "feature-0");
        assert_eq!(snapshot["agents"][0]["workflow"]["waiting"], true);
        let selected = history(&c, &json!({"query":"0%_","filter":"waiting"}))?;
        assert_eq!(selected["matches"].as_array().unwrap().len(), 1);
        let events = library::browse(&c, &json!({"action":"events","after":0}))?;
        assert_eq!(events["events"].as_array().unwrap().len(), 1);
        c.execute("DELETE FROM runs WHERE id='old'", [])?;
        assert!(
            history(&c, &json!({"query":"demo/app"}))?["matches"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        Ok(())
    }
}
