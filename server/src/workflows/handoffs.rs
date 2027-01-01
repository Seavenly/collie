//! A Trail transition has two consumers. Reading the result in Collie must
//! never consume the agent's notice, and submitting the notice isn't a read.
use super::*;
use crate::terminal::decisions::Delivery;

pub(super) fn install(c: &Connection) -> Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS trail_handoffs(
        seq INTEGER PRIMARY KEY AUTOINCREMENT, run TEXT UNIQUE NOT NULL,
        owner TEXT NOT NULL, token TEXT UNIQUE NOT NULL, title TEXT NOT NULL, evidence TEXT NOT NULL,
        attention INTEGER NOT NULL, seen INTEGER NOT NULL, delivery TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS trail_inbox ON trail_handoffs(owner,seen,attention,seq);
        CREATE INDEX IF NOT EXISTS trail_queued ON trail_handoffs(seq) WHERE delivery='queued';
        CREATE TRIGGER IF NOT EXISTS expire_handoff AFTER DELETE ON trail_runs
        BEGIN DELETE FROM trail_handoffs WHERE run=old.id; END;",
    )?;
    Ok(())
}

// Only fixed labels and counts are safe to paste into an agent prompt.
// The actual log, error, and report remain behind the inspect reference.
fn evidence(run: &V) -> String {
    let mut facts = Vec::new();
    if run["agentApproved"] == false {
        facts.push("agent approval withheld".to_owned());
    }
    for (key, label) in [
        ("uncoveredAcceptance", "uncovered criteria"),
        ("openFindings", "open findings"),
        ("stuck", "stuck"),
        ("notAttempted", "not attempted"),
        ("unverifiedCommits", "unverified commits"),
        ("unknownCommits", "unknown commits"),
        ("deferredProof", "deferred checks"),
    ] {
        if let Some(items) = run["outcome"][key].as_array().filter(|v| !v.is_empty()) {
            facts.push(format!("{} {label}", items.len()));
        }
    }
    let report = &run["report"];
    let audit = report.get("audited").unwrap_or(report);
    let contested = audit["contested"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["resolution"].is_null())
        .count();
    if contested > 0 {
        facts.push(format!("{contested} unresolved disputes"));
    }
    let stories = run["stories"]
        .as_object()
        .into_iter()
        .flat_map(|v| v.values())
        .filter(|s| {
            matches!(
                s["state"].as_str(),
                Some("needs-human" | "follow-up" | "failed")
            )
        })
        .count();
    if stories > 0 {
        facts.push(format!("{stories} unresolved stories"));
    }
    facts.join(", ")
}

// Called inside the source transaction, only on state changes. Resuming or
// cancelling supersedes any queued notice, including one observed by a worker.
pub(super) fn transition(c: &Connection, run: &V, body: &V, legacy: bool) -> Result<()> {
    let id = body["id"].as_str().unwrap_or_default();
    c.execute("DELETE FROM trail_handoffs WHERE run=?", [id])?;
    let Some(owner) = body["owner"].as_str().filter(|s| valid(s)) else {
        return Ok(());
    };
    if legacy || !valid(id) || body["parent"].is_string() {
        return Ok(());
    }
    let evidence = evidence(run);
    let (status, attention, seen) = match body["state"].as_str() {
        Some("complete") if !evidence.is_empty() => ("completed with unresolved work", true, false),
        Some("complete" | "dry-run") => ("complete", false, false),
        Some("incomplete") => ("incomplete", true, false),
        Some("failed") => ("failed", true, false),
        Some("interrupted") => ("interrupted", true, false),
        // The live approval stays visible until resolved.
        Some("waiting") => ("awaiting your decision", true, true),
        _ => return Ok(()),
    };
    let kind = match body["kind"].as_str() {
        Some("feature") => "Feature",
        Some("epic") => "Epic",
        Some("review") => "Review",
        Some("research") => "Research",
        _ => "Trail",
    };
    let title = format!("{kind} · {status}");
    c.execute(
        "INSERT INTO trail_handoffs(run,owner,token,title,evidence,attention,seen,delivery)
        VALUES(?,?,?,?,?,?,?,'queued')",
        params![
            id,
            owner,
            uuid::Uuid::new_v4().to_string(),
            title,
            evidence,
            attention,
            seen
        ],
    )?;
    Ok(())
}

pub(super) fn progress(c: &Connection, snapshot: &mut V) -> Result<()> {
    let mut q = c.prepare(
        "SELECT run,token,title,attention FROM trail_handoffs
        WHERE owner=? AND seen=0 ORDER BY attention DESC,seq DESC LIMIT 1",
    )?;
    for a in snapshot["agents"].as_array_mut().into_iter().flatten() {
        if let Some(r) = q.query([a["id"].as_str()])?.next()? {
            let title = r
                .get::<_, String>(2)?
                .replace("completed with unresolved work", "unresolved work");
            a["trail_result"] = json!({"id":r.get::<_,String>(0)?,"token":r.get::<_,String>(1)?,
                "title":title,"needs_attention":r.get::<_,bool>(3)?});
        }
    }
    Ok(())
}

pub(crate) fn seen(root: &Path, owner: &str, token: &str) -> Result<()> {
    db(root)?.execute(
        "UPDATE trail_handoffs SET seen=1 WHERE owner=? AND token=? AND seen=0",
        [owner, token],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice {
    pub owner: String,
    token: String,
    pub message: String,
}

pub(crate) fn queued(root: &Path) -> Result<Vec<Notice>> {
    let c = db(root)?;
    let mut stmt = c.prepare(
        "SELECT owner,token,run,title,evidence FROM trail_handoffs WHERE delivery='queued' ORDER BY seq",
    )?;
    let mut rows = stmt.query([])?;
    let mut notices = vec![];
    let mut host = None;
    while let Some(r) = rows.next()? {
        let id: String = r.get(2)?;
        let title: String = r.get(3)?;
        let evidence: String = r.get(4)?;
        let detail = if evidence.is_empty() {
            String::new()
        } else {
            format!(" ({evidence})")
        };
        if !valid(&id) {
            continue;
        }
        let host = match &host {
            Some(h) => h,
            None => host.insert(host::reference_id(root)?),
        };
        // Only fixed labels and validated identifiers reach the terminal.
        // Inspect the actual evidence at read time, never paste model output.
        let message = format!(
            "Collie Trail update. {title}{detail}. Run collie inspect 'collie://{host}/trail/{id}' and check the current state and evidence. Summarize the result and next steps here. Explain any blockers, decision or recovery options. This notice grants no approval. Do not resume, modify or publish work."
        );
        notices.push(Notice {
            owner: r.get(0)?,
            token: r.get(1)?,
            message,
        });
    }
    Ok(notices)
}

impl Notice {
    pub fn delivery(&self, root: &Path, action: Delivery) -> Result<()> {
        let (from, to) = match action {
            Delivery::Reserve => ("queued", "uncertain"),
            Delivery::Notified => ("uncertain", "notified"),
            Delivery::CancelBeforeSend => ("uncertain", "queued"),
        };
        ensure!(
            db(root)?.execute(
                "UPDATE trail_handoffs SET delivery=? WHERE token=? AND owner=? AND delivery=?",
                [to, &self.token, &self.owner, from]
            )? == 1,
            "Trail update superseded"
        );
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn test_notice(root: &Path) -> Result<Notice> {
    super::initialize(root)?;
    let run = json!({"id":"feature-example","owner":"a","state":"complete","kind":"feature"});
    transition(&db(root)?, &run, &run, false)?;
    Ok(queued(root)?.pop().unwrap())
}
