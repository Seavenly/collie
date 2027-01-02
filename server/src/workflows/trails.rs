//! Durable, compact execution index. A write runs in the transaction that
//! owns the source change. No observer advances an approval revision.
use super::*;
use serde::{Deserialize, Serialize};
mod children;
mod live;
mod nodes;
mod read;
pub(super) use read::query;

pub(super) fn initialize(c: &Connection) -> Result<()> {
    c.execute_batch("
    CREATE TABLE IF NOT EXISTS trail_runs(
        seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL,
        state TEXT NOT NULL, revision INTEGER NOT NULL, version INTEGER NOT NULL,
        legacy INTEGER NOT NULL, body TEXT NOT NULL, active TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS engineering_source ON trail_runs(json_extract(body,'$.engineeringEdition'))
        WHERE json_extract(body,'$.engineeringEdition') IS NOT NULL;
    CREATE INDEX IF NOT EXISTS report_source ON trail_runs(json_extract(body,'$.regenerate'),seq);
    CREATE TABLE IF NOT EXISTS trail_report_versions(
        id TEXT PRIMARY KEY, source TEXT NOT NULL, created INTEGER NOT NULL, html TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS report_versions_source ON trail_report_versions(source);
    CREATE TRIGGER IF NOT EXISTS expire_report_versions AFTER DELETE ON trail_runs
    BEGIN DELETE FROM trail_report_versions WHERE source=old.id OR id=old.id; END;
    CREATE INDEX IF NOT EXISTS trail_owner ON trail_runs(json_extract(body,'$.parent'));
    CREATE INDEX IF NOT EXISTS trail_state ON trail_runs(state,seq);
    CREATE INDEX IF NOT EXISTS trail_position ON trail_runs(seq + CASE WHEN state='waiting' THEN (2<<50)
        WHEN state IN ('queued','running','cancelling') THEN (1<<50) ELSE 0 END);
    CREATE TABLE IF NOT EXISTS trail_nodes(
        seq INTEGER PRIMARY KEY AUTOINCREMENT, run TEXT NOT NULL, key TEXT NOT NULL,
        body TEXT NOT NULL, call_id INTEGER, UNIQUE(run,key));
    CREATE TABLE IF NOT EXISTS trail_results(child TEXT NOT NULL,request TEXT NOT NULL,body TEXT NOT NULL,PRIMARY KEY(child,request));
    CREATE TRIGGER IF NOT EXISTS trail_results_expire AFTER DELETE ON trail_runs
    BEGIN DELETE FROM trail_results WHERE child=old.id; END;
    CREATE TRIGGER IF NOT EXISTS trail_nested_progress AFTER UPDATE OF state,finished,usage ON flock_calls
    BEGIN UPDATE trail_runs SET version=version+1 WHERE id IN (SELECT run FROM trail_nodes WHERE call_id=new.seq AND run!=new.run); END;
    CREATE INDEX IF NOT EXISTS trail_call_node ON trail_nodes(call_id) WHERE call_id IS NOT NULL;
    CREATE TABLE IF NOT EXISTS trail_history(
        seq INTEGER PRIMARY KEY AUTOINCREMENT, run TEXT NOT NULL, key TEXT NOT NULL,
        body TEXT NOT NULL, UNIQUE(run,key));
    CREATE INDEX IF NOT EXISTS trail_history_page ON trail_history(run,seq);
    CREATE TRIGGER IF NOT EXISTS trail_history_expire AFTER DELETE ON trail_runs
    BEGIN DELETE FROM trail_history WHERE run=old.id; END;
    CREATE INDEX IF NOT EXISTS trail_page ON trail_nodes(run,seq);
    CREATE TRIGGER IF NOT EXISTS trail_call_change AFTER UPDATE OF state,finished,usage ON flock_calls
    BEGIN
        UPDATE trail_runs SET version=version+1 WHERE id=new.run OR id=new.parent;
    END;
    CREATE TRIGGER IF NOT EXISTS trail_expire AFTER DELETE ON runs
    BEGIN DELETE FROM trail_nodes WHERE run=old.id; DELETE FROM trail_runs WHERE id=old.id; END;
    CREATE TRIGGER IF NOT EXISTS trail_invalid AFTER UPDATE OF state ON runs WHEN new.state='invalid'
    BEGIN DELETE FROM trail_nodes WHERE run=old.id; DELETE FROM trail_runs WHERE id=old.id; END;")?;
    handoffs::install(c)
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum Change {
    Start,
    Save,
    Checkpoint,
    Legacy,
}

// Reconcile older stores, including changes made during rollback. Keep each
// transaction to one run. Never hold all the historical reports in memory.
pub(super) fn seed(c: &Connection) -> Result<()> {
    let mut missing = Vec::new();
    for table in ["runs", "feature_runs", "flock_epics"] {
        let revision = if table == "runs" {
            "coalesce(json_extract(r.body,'$.revision'),0)"
        } else {
            "r.revision"
        };
        let sql=format!("SELECT r.updated,r.id FROM {table} r LEFT JOIN trail_runs t ON t.id=r.id
            WHERE r.state!='invalid' AND CASE WHEN json_valid(r.body) THEN t.id IS NULL OR t.revision!={revision} END");
        let mut stmt = c.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            missing.push((row.get::<_, i64>(0)?, table, row.get::<_, String>(1)?));
        }
    }
    missing.sort_unstable();
    for (_, table, id) in missing {
        let tx = rusqlite::Transaction::new_unchecked(c, rusqlite::TransactionBehavior::Immediate)?;
        let raw: Option<(String, i64)> = tx
            .query_row(
                &format!("SELECT body,updated FROM {table} WHERE id=? AND state!='invalid'"),
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((body, updated)) = raw
            && let Ok(mut run) = serde_json::from_str::<V>(&body)
            && run["id"] == id
            && run["state"].is_string()
        {
            run["updated"] = updated.into();
            record(&tx, &run, Change::Legacy)?;
        }
        tx.commit()?;
    }
    Ok(())
}

fn short(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_owned();
    }
    format!("{}…", &s[..s.floor_char_boundary(limit)])
}
fn label(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
fn array(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn first<'a>(values: &[&'a V]) -> &'a str {
    values
        .iter()
        .map(|v| label(v))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn fallback(switched: &V) -> Option<String> {
    let from = switched["from"].as_str()?;
    let profile = switched["profile"].as_str()?;
    Some(short(
        &format!("Quota exhausted for {from} · {profile}"),
        256,
    ))
}

pub(super) fn assessment(id: &str) -> bool {
    id.starts_with("assessment-")
}

fn summary(run: &V) -> V {
    let id = label(&run["id"]);
    let program = label(&run["program"]);
    let (kind, program, target) = if id.starts_with("feature-") {
        (
            "feature",
            if program.is_empty() || program == "feature" {
                "Feature"
            } else {
                program
            },
            first(&[&run["goal"], &run["story"]]),
        )
    } else if run["research"].is_object() {
        ("research", program, label(&run["research"]["objective"]))
    } else if id.starts_with("epic-") {
        (
            "epic",
            if program.is_empty() || program == "epic" {
                "Epic"
            } else {
                program
            },
            first(&[&run["title"], &run["epic"]]),
        )
    } else {
        let kind = if review::is_review(run) || (program == "assessment" && assessment(id)) {
            "review"
        } else {
            "script"
        };
        (kind, program, label(&run["target"]))
    };
    let repo = run["repo"]
        .as_str()
        .or_else(|| target.split_once('#').map(|(repo, _)| repo))
        .unwrap_or_default();
    // Only the trusted decision handler sets this marker. A JS phase
    // label is user-authored and cannot create a pending decision.
    let state = if run["state"] == "running" && run["pendingVerification"] == true {
        "waiting"
    } else {
        label(&run["state"])
    };
    let stage = if matches!(kind, "script" | "review" | "research")
        && !matches!(state, "running" | "waiting" | "queued" | "cancelling")
        && !run["report"].is_null()
    {
        "Report"
    } else {
        first(&[&run["phase"], &run["stage"]])
    };
    let mut out = json!({"id":id,"ownerControlled":assessment(id),"kind":kind,"program":short(program,128),"target":short(target,512),
        "state":state,"stage":short(stage,160),
        "step":short(label(&run["step"]),160),"repo":short(repo,1024),
        "head":short(first(&[&run["head"],&run["tip"],&run["pin"]["head"]]),128),
        "base":short(first(&[&run["base"],&run["pin"]["base"]]),256),
        "comparison":run["pin"]["comparison"],"replay":run["pin"]["replay"]==true,
        "summary":short(first(&[&run["error"],&run["question"],&run["summary"]]),480),
        "created":run["created"],"updated":run["updated"].as_i64().unwrap_or_else(now),
        "revision":run["revision"]});
    for key in [
        "profile",
        "parent",
        "story",
        "epic",
        "owner",
        "baseSha",
        "reviewedHead",
        "localReviewId",
        "retry_of",
    ] {
        out[key] = json!(run[key].as_str().filter(|s| s.len() <= 512));
    }
    if kind == "research" {
        if let Some(edition) = run["engineeringEdition"].as_u64() {
            out["engineeringEdition"] = edition.into();
        }
        out["progress"] = run["progress"].clone();
        out["repo"] = json!(label(&run["local"]["repo"]));
    }
    if run["regenerate"].is_string() {
        out["regenerate"] = run["regenerate"].clone();
    } else if kind == "research" && run["report"].is_object() {
        out["summary"] = json!(short(label(&run["report"]["summary"]), 480));
    } else if kind == "review" {
        let plan = &run["input"]["review_plan"];
        let disabled = [
            ("audit", "Independent audit"),
            ("ledger", "Ledger"),
            ("check", "Page check"),
            ("overview", "Overview"),
        ]
        .into_iter()
        .filter_map(|(option, title)| (plan[option] == false).then_some(title))
        .collect::<Vec<_>>();
        out["disabled"] = json!(disabled);
        let report = &run["report"];
        if report.is_object() {
            let audit = report.get("audited").unwrap_or(report);
            let contested = array(&audit["contested"]);
            let unresolved = contested
                .iter()
                .filter(|f| f["resolution"].is_null())
                .count();
            let count = array(&audit["findings"]).len();
            out["outcome"] = json!({"disputes":unresolved,
                "observations":array(&report["page_check"]["findings"]).len()});
            if review::native(run) && run["input"]["review"]["prepare_draft"] == true {
                out["outcome"]["draftBlockers"] =
                    json!(array(&review::project(run)["draft_blockers"]).len());
            }
            out["findings"] = json!(format!(
                "{count} {} · {} disputed · {} unresolved",
                if count == 1 { "finding" } else { "findings" },
                contested.len(),
                unresolved
            ));
            if label(&out["summary"]).is_empty() {
                out["summary"] = json!(short(label(&audit["summary"]), 480));
            }
        }
    }
    if kind == "feature"
        && run["outcome"].is_object()
        && !matches!(state, "queued" | "running" | "waiting" | "cancelling")
    {
        let outcome = &run["outcome"];
        out["outcome"] = json!({
            "gaps":array(&outcome["uncoveredAcceptance"]).len(),
            "findings":array(&outcome["openFindings"]).len(),
            "deferred":array(&outcome["deferredProof"]).len(),
            "stuck":array(&outcome["stuck"]).len()});
    }
    if ["disputes", "gaps", "findings", "stuck", "draftBlockers"]
        .iter()
        .any(|&key| out["outcome"][key].as_u64().is_some_and(|n| n > 0))
    {
        out["needsReview"] = json!(true);
    }
    if kind == "feature" && matches!(state, "running" | "waiting" | "queued") {
        let slices = if run["plannedSlices"].is_array() {
            &run["plannedSlices"]
        } else {
            &run["plan"]["slices"]
        };
        out["planned"] = json!(
            array(slices)
                .iter()
                .filter(|s| run["attempts"].get(label(&s["id"])).is_none())
                .take(32)
                .map(|s| short(label(&s["title"]), 128))
                .collect::<Vec<_>>()
        );
    }
    if matches!(kind, "review" | "script" | "research") {
        out["callsUsed"] = json!(
            array(&run["steps"])
                .iter()
                .filter(|s| s["reused"] != true && s["started"].is_number())
                .count()
        );
    }
    out
}

#[derive(Default, Serialize, Deserialize)]
struct Story {
    key: String,
    parent: String,
    stage: String,
    child: String,
    #[serde(default)]
    batch: Option<i64>,
    started: Option<i64>,
    finished: Option<i64>,
    fingerprint: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Open {
    #[serde(default)]
    assessment: String,
    stage: String,
    name: String,
    step: String,
    decision: String,
    attempt: String,
    ledger: usize,
    journal: usize,
    decisions: usize,
    #[serde(default)]
    deliveries: usize,
    #[serde(default)]
    stories: std::collections::BTreeMap<String, Story>,
    batch: u64,
    #[serde(default)]
    walkthrough_stage: String,
    state: String,
}

pub(super) fn record(c: &Connection, run: &V, change: Change) -> Result<()> {
    let id = label(&run["id"]);
    let old: Option<String> = c
        .query_row("SELECT active FROM trail_runs WHERE id=?", [id], |r| {
            r.get(0)
        })
        .optional()?;
    let legacy = change == Change::Legacy || old.is_none() && change != Change::Start;
    let mut open: Open = old
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    let mut body = summary(run);
    if legacy
        && array(&run["steps"])
            .iter()
            .any(|s| s["started"].is_null() && s["reused"] != true && s["state"] != "queued")
    {
        body["callsUsed"] = V::Null;
    }
    let revision = run["revision"].as_i64().unwrap_or_default();
    let at = (!legacy).then(now);
    let writer = nodes::Writer {
        c,
        run,
        id,
        revision,
        at,
    };
    if open.state != label(&body["state"]) {
        handoffs::transition(c, run, &body, legacy)?;
    }
    if !legacy {
        writer.checkpoint(&open, &body)?;
    }
    writer.update(&mut open, &body, change)?;
    if body["kind"] == "feature" && !legacy {
        children::sync(c, run, &open)?;
    }
    c.execute("INSERT INTO trail_runs(id,state,revision,version,legacy,body,active) VALUES(?,?,?,1,?,?,?)
        ON CONFLICT(id) DO UPDATE SET seq=excluded.seq,state=excluded.state,revision=excluded.revision,version=version+1,
        legacy=max(legacy,excluded.legacy),body=excluded.body,active=excluded.active",
        params![id,body["state"].as_str(),revision,legacy,body.to_string(),serde_json::to_string(&open)?])?;
    if legacy {
        c.execute(
            "INSERT OR IGNORE INTO trail_nodes(run,key,body,call_id)
            SELECT run,'call-'||seq,json_object('kind','call','title',role,'role',role),seq
            FROM flock_calls WHERE run=? ORDER BY seq",
            [id],
        )?;
    }
    Ok(())
}

pub(super) fn reserve(
    c: &Connection,
    run: &V,
    role: &str,
    story: Option<&str>,
    seq: i64,
) -> Result<()> {
    let assessment = run["assessment"]["state"] == "running"
        && run["assessment"]["owner"] == run["id"]
        && run["composition"] == 1;
    let id = if assessment {
        label(&run["assessment"]["id"])
    } else {
        label(&run["id"])
    };
    let Some(raw) = c
        .query_row("SELECT active FROM trail_runs WHERE id=?", [id], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(());
    };
    let open: Open = serde_json::from_str(&raw)?;
    let slice = label(&run["slice"]);
    let parent = if open.step.is_empty() {
        &open.stage
    } else {
        &open.step
    };
    let body = json!({"kind":"call","batch":assessment.then_some(1),"stage":open.name,"parent":parent,"title":story.map(|s|format!("{s} · {role}")).unwrap_or_else(||role.to_string()),"role":role,"story":story,
        "slice":slice,"attempt":run["attempts"][slice]["number"],
        "fallback":fallback(&run["execution"]["switched"][role])});
    c.execute(
        "INSERT INTO trail_nodes(run,key,body,call_id) VALUES(?,?,?,?)",
        params![id, format!("call-{seq}"), body.to_string(), seq],
    )?;
    c.execute(
        "UPDATE trail_runs SET version=version+1 WHERE id=? OR id=?",
        params![id, run["parent"].as_str()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
