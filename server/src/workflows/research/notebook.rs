//! Notebook entries are carried by the run, never a provider session. A fork
//! inherits only its chosen parent. A recurring grant follows its own branch.
use super::*;

const DAY: i64 = 86400;

pub(in crate::workflows) fn seed(run: &mut V) {
    if run["research"].is_object() && run["notebook"].is_null() {
        run["notebook"] = json!({"root":run["id"],"priorRuns":0,"history":[],"updated":now()});
    }
}

fn topic(run: &V) -> Result<&str> {
    run["notebook"]["root"]
        .as_str()
        .or_else(|| run["id"].as_str())
        .context("Missing notebook ID")
}

fn excerpt(v: &V) -> String {
    v.as_str().unwrap_or_default().chars().take(640).collect()
}

pub(super) fn advance(parent: &V) -> V {
    let old = &parent["notebook"];
    let report = &parent["report"];
    let mut history = list(&old["history"]).to_vec();
    let mut note = json!({"run":parent["id"],"at":parent["finished"],"commit":parent["local"]["commit"],
       "state":parent["state"],"summary":excerpt(&report["summary"])});
    for key in ["changes", "overturned", "gaps", "objections"] {
        note[key] = json!(
            list(&report[key])
                .iter()
                .take(2)
                .map(excerpt)
                .collect::<Vec<_>>()
        );
    }
    note["findings"]=json!(list(&report["findings"]).iter().take(4).map(|f|json!({
        "id":f["id"],"claim":excerpt(&f["claim"]),"confidence":f["confidence"],"source":excerpt(&f["source"])
    })).collect::<Vec<_>>());
    history.push(note);
    while history.len() > 8
        || (history.len() > 1 && serde_json::to_vec(&history).unwrap().len() > 32768)
    {
        history.remove(0);
    }
    json!({"root":topic(parent).unwrap_or_default(),"priorRuns":old["priorRuns"].as_u64().unwrap_or(0)+1,
        "updated":parent["finished"],"summary":excerpt(&report["summary"]),"history":history})
}

pub(crate) fn latest_notebook_research(root: &Path, notebook: &str, since: i64) -> Result<V> {
    ensure!(
        uuid::Uuid::parse_str(notebook)?.to_string() == notebook,
        "Invalid notebook ID"
    );
    let c = Connection::open_with_flags(
        root.join("workflows.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let id: String = c.query_row(
        "SELECT id FROM runs WHERE state='complete' AND updated>=?
        AND json_valid(body) AND coalesce(json_extract(body,'$.notebook.root'),id)=?
        AND json_extract(body,'$.research.web')=1 AND json_extract(body,'$.finished')>=?
        ORDER BY json_extract(body,'$.finished') DESC,rowid DESC LIMIT 1",
        params![since, notebook, since],
        |r| r.get(0),
    )?;
    read(&c, &id)
}

pub(in crate::workflows) fn decorate(c: &Connection, run: &mut V) -> Result<()> {
    if !run["research"].is_object() {
        return Ok(());
    }
    if let Some(preview) = crate::brief::research::preview(run, now()) {
        run["briefPreview"] = preview;
    }
    let row: Option<V> = c
        .query_row(
            "SELECT source,latest,remaining,due,status FROM research_schedules WHERE topic=?",
            [topic(run)?],
            |r| {
                Ok(
                    json!({"source":r.get::<_,String>(0)?,"latest":r.get::<_,String>(1)?,
        "remaining":r.get::<_,i64>(2)?,"next":r.get::<_,i64>(3)?,"status":r.get::<_,String>(4)?}),
                )
            },
        )
        .optional()?;
    if let Some(mut schedule) = row {
        schedule["consumed"] = json!(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM research_grants WHERE source=?)",
            [run["id"].as_str()],
            |r| r.get::<_, bool>(0)
        )?);
        if schedule["status"] == "paused" {
            schedule["reason"] = json!(
                "Check the latest run and its scope, provider availability, host permissions and grant expiry before starting again."
            );
        }
        run["schedule"] = schedule;
    }
    Ok(())
}

fn scope(run: &V) -> V {
    let mut value = json!({});
    for k in [
        "definition",
        "program",
        "program_version",
        "manifest",
        "declaredRoles",
        "decisions",
        "source",
        "profile",
        "owner",
        "routes",
        "phases",
        "models",
        "switched",
        "provider_calls",
        "parallel",
        "calls",
        "seconds",
    ] {
        value[k] = run[k].clone();
    }
    value
}

fn refresh(root: &Path, c: &Connection, parent: &V) -> Result<V> {
    ensure!(
        !root.join("workflows.disabled").exists() && !shutdown::draining(),
        "Research disabled"
    );
    ensure!(
        parent["state"] == "complete"
            && parent["research"]["web"] == true
            && parent["research"]["local"].is_null(),
        "Choose a completed web investigation"
    );
    if let Some(owner) = parent["owner"].as_str() {
        owner_live(root, owner)?;
    }
    let mut spec = parent["research"].clone();
    spec["continue_from"] = parent["id"].clone();
    spec["lead"] = json!("fresh");
    spec["mode"] = json!("up_to");
    spec.as_object_mut().unwrap().remove("deadline");
    let mut q = json!({"program":parent["program"],"action":"start","profile":parent["profile"],"owner":parent["owner"],
        "target":"input","input":spec});
    if parent["program"] == "adhoc" {
        for key in ["source", "manifest", "decisions"] {
            q[key] = parent[key].clone();
        }
        q["roles"] = parent["declaredRoles"].clone();
    }
    let mut run = routed(c, &settings(c)?, &q)?;
    ensure!(
        scope(&run) == scope(parent),
        "Research definition, routes or limits changed. Review a new run first."
    );
    verify_providers(&run)?;
    // Historical notes are leads. Only evidence obtained in the new run can
    // count as confirmation or qualify a citation for the next brief.
    run["priorResearch"] = json!({"entries":[],"omitted":0});
    Ok(run)
}

pub(in crate::workflows) fn manage(root: &Path, c: &mut Connection, q: &V) -> Result<V> {
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let id = q["id"].as_str().context("Choose a run")?;
    let mut run = read(&tx, id)?;
    ensure!(run["research"].is_object(), "Choose a Research run");
    let key = topic(&run)?;
    if q["action"] == "research_unschedule" {
        tx.execute("UPDATE research_schedules SET status='stopped' WHERE topic=? AND status IN ('active','paused')",[key])?;
    } else {
        ensure!(
            q["intervalHours"] == 24 && q["count"] == 7,
            "Confirm seven daily refreshes"
        );
        let _ = refresh(root, &tx, &run)?;
        let time = now();
        // A replay of a consumed grant must never reset or extend it.
        let fresh = tx.execute(
            "INSERT OR IGNORE INTO research_grants(source,created) VALUES(?,?)",
            params![id, time],
        )?;
        if fresh == 1 {
            let changed=tx.execute("INSERT INTO research_schedules(topic,source,latest,remaining,due,expires,status)
                VALUES(?1,?2,?2,7,?3,?4,'active')
                ON CONFLICT(topic) DO UPDATE SET source=excluded.source,latest=excluded.latest,remaining=7,
                due=excluded.due,expires=excluded.expires,status='active' WHERE status!='active'",
                params![key,id,time+DAY,time+8*DAY])?;
            ensure!(
                changed == 1,
                "A daily refresh is already active for this notebook"
            );
        } else {
            ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM research_schedules WHERE topic=? AND source=? AND status='active')",params![key,id],|r|r.get::<_,bool>(0))?,
                "Grant already used. Choose a new completed run.");
        }
    }
    decorate(&tx, &mut run)?;
    tx.commit()?;
    Ok(run)
}

pub(in crate::workflows) fn finished(c: &Connection, run: &V) -> Result<()> {
    if run["scheduledFrom"].is_string() {
        c.execute(
            "UPDATE research_schedules SET status=CASE WHEN ?!='complete' THEN 'paused'
           WHEN remaining=0 THEN 'complete' ELSE 'active' END WHERE latest=? AND status='active'",
            params![run["state"].as_str(), run["id"].as_str()],
        )?;
    }
    Ok(())
}

// One admission and decrement in the same transaction. A missed interval
// never queues a burst. A failed or interrupted child requires fresh consent.
pub(in crate::workflows) fn tick(root: &Path) -> Result<()> {
    let mut c = db(root)?;
    let time = now();
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM research_schedules WHERE status='active' AND due<=?)",
        [time],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(());
    }
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let next=tx.query_row("SELECT topic,source,latest,remaining,expires FROM research_schedules
        WHERE status='active' AND due<=? AND latest NOT IN (SELECT id FROM runs WHERE state IN ('running','queued','cancelling')) ORDER BY due LIMIT 1",[time],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?))).optional()?;
    let Some((key, source, latest, left, expires)) = next else {
        return Ok(());
    };
    let parent = read(&tx, &latest);
    let next = parent.and_then(|p| {
        ensure!(
            time < expires && left > 0 && topic(&p)? == key,
            "Grant expired"
        );
        refresh(root, &tx, &p)
    });
    if let Ok(mut run) = next {
        let request = format!("scheduled-{source}-{left}");
        run["scheduledFrom"] = json!(source);
        let fingerprint = hash(&run);
        enqueue(&tx, &mut run, &request, &fingerprint)?;
        tx.execute(
            "UPDATE research_schedules SET remaining=remaining-1,due=?,latest=? WHERE topic=?",
            params![time + DAY, run["id"].as_str(), key],
        )?;
    } else {
        tx.execute(
            "UPDATE research_schedules SET status='paused' WHERE topic=?",
            [key],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notebooks_retain_a_bounded_branch_without_sessions_or_raw_records() {
        let mut run = json!({"id":"root","research":{},"state":"complete","finished":1,
           "steps":[{"session":"private"}],"report":{"summary":"Conclusion","gaps":["Unresolved"],
           "findings":[{"id":"F1","claim":"Fact","evidence":"raw evidence"}]}});
        seed(&mut run);
        for i in 1..=12 {
            run["notebook"] = advance(&run);
            run["id"] = json!(format!("child-{i}"));
        }
        let notes = &run["notebook"];
        assert_eq!(notes["root"], "root");
        assert_eq!(notes["priorRuns"], 12);
        assert_eq!(list(&notes["history"]).len(), 8);
        assert_eq!(notes["history"][7]["run"], "child-11");
        assert_eq!(notes["history"][7]["gaps"][0], "Unresolved");
        assert!(!notes.to_string().contains("private"));
        assert!(!notes.to_string().contains("raw evidence"));
    }

    #[test]
    fn schedule_success_is_terminal_at_zero_and_interruptions_pause() -> Result<()> {
        let dir = tempfile::tempdir()?;
        initialize(dir.path())?;
        let c = db(dir.path())?;
        c.execute(
            "INSERT INTO research_schedules VALUES('root','seed','child',0,1,2,'active')",
            [],
        )?;
        let mut run = json!({"id":"child","scheduledFrom":"seed","state":"complete"});
        let status = || {
            c.query_row("SELECT status FROM research_schedules", [], |r| {
                r.get::<_, String>(0)
            })
        };
        finished(&c, &run)?;
        assert_eq!(status()?, "complete");
        c.execute(
            "UPDATE research_schedules SET status='active',remaining=1",
            [],
        )?;
        run["state"] = json!("interrupted");
        finished(&c, &run)?;
        assert_eq!(status()?, "paused");
        c.execute("UPDATE research_schedules SET status='stopped'", [])?;
        finished(&c, &run)?;
        assert_eq!(status()?, "stopped");
        Ok(())
    }
}
