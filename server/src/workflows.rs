//! Host-owned workflow runs. Admission and cancellation are serialized
//! by SQLite across the server and local CLI. A client never owns a worker.
mod budget;
mod catalog;
mod definitions;
mod engine;
pub(crate) use engine::{ManualInvestigation, engineering_links, record_edition};
mod epic;
mod feature;
mod flock;
mod routing;
mod writable;
pub(crate) use routing::record_quota;
mod evaluation;
pub(crate) mod handoffs;
mod library;
mod models;
mod proposals;
mod research;
pub(crate) use research::notebook::latest_notebook_research;
mod review;
mod script;
pub(crate) mod shutdown;
mod trails;
mod worker;
use crate::{Service, host, snapshot};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path, time::Duration};

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}
fn hash(v: &V) -> String {
    format!("{:x}", Sha256::digest(v.to_string()))
}
fn valid(s: &str) -> bool {
    (1..=96).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
fn db(root: &Path) -> Result<Connection> {
    let db = Connection::open(root.join("workflows.sqlite3"))?;
    db.busy_timeout(Duration::from_secs(3))?;
    Ok(db)
}
fn initialize(root: &Path) -> Result<()> {
    let c = db(root)?;
    let version: i32 = c.query_row("pragma user_version", [], |r| r.get(0))?;
    ensure!(version <= 1, "Unsupported workflow store");
    c.execute_batch("BEGIN IMMEDIATE;
    CREATE TABLE IF NOT EXISTS flock_calls(seq INTEGER PRIMARY KEY,run TEXT NOT NULL,parent TEXT,role TEXT NOT NULL,provider TEXT NOT NULL,model TEXT NOT NULL,effort TEXT NOT NULL,started INTEGER NOT NULL,finished INTEGER,state TEXT NOT NULL,usage TEXT);
    CREATE TABLE IF NOT EXISTS flock_slots(child TEXT NOT NULL,role TEXT NOT NULL,call_id INTEGER NOT NULL UNIQUE,PRIMARY KEY(child,role));
    CREATE INDEX IF NOT EXISTS flock_by_run ON flock_calls(run);
    CREATE INDEX IF NOT EXISTS flock_by_parent ON flock_calls(parent);
    CREATE TABLE IF NOT EXISTS flock_cancelled(id TEXT PRIMARY KEY);
    CREATE TABLE IF NOT EXISTS flock_plans(id TEXT PRIMARY KEY,owner TEXT,expires INTEGER NOT NULL,body TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS runs(id TEXT PRIMARY KEY, request TEXT UNIQUE NOT NULL, fingerprint TEXT NOT NULL, state TEXT NOT NULL, updated INTEGER NOT NULL, body TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS run_queue ON runs(state,updated);
    CREATE INDEX IF NOT EXISTS run_recent ON runs(state IN ('running','queued','cancelling'),updated)
        WHERE state!='invalid';
    CREATE TABLE IF NOT EXISTS research_grants(source TEXT PRIMARY KEY, created INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS research_schedules(topic TEXT PRIMARY KEY, source TEXT NOT NULL, latest TEXT NOT NULL,
        remaining INTEGER NOT NULL,due INTEGER NOT NULL,expires INTEGER NOT NULL,status TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS research_due ON research_schedules(status,due);
    CREATE TABLE IF NOT EXISTS previews(receipt TEXT PRIMARY KEY, pin TEXT NOT NULL, expires INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS settings(id TEXT PRIMARY KEY,body TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS program_history(name TEXT NOT NULL,body TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS program_names ON program_history(name);
    CREATE TABLE IF NOT EXISTS workflow_evidence(id TEXT PRIMARY KEY,body TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS workflow_quota(provider TEXT PRIMARY KEY,checked INTEGER,body TEXT);
    CREATE TABLE IF NOT EXISTS workflow_proposals(id TEXT PRIMARY KEY,owner TEXT,expires INTEGER,body TEXT,run TEXT);
    CREATE INDEX IF NOT EXISTS proposal_expiry ON workflow_proposals(expires) WHERE run IS NULL;
    CREATE INDEX IF NOT EXISTS proposal_run ON workflow_proposals(run) WHERE run IS NOT NULL;
    CREATE TABLE IF NOT EXISTS workflow_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE,body TEXT);
    INSERT OR IGNORE INTO settings(id,body) VALUES('event_stream',lower(hex(randomblob(16))));
    PRAGMA user_version=1; COMMIT;")?;
    trails::initialize(&c)?;
    Ok(())
}
fn settings(c: &Connection) -> Result<V> {
    let data: Option<String> = c
        .query_row("SELECT body FROM settings WHERE id='config'", [], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(serde_json::from_str(data.as_deref().unwrap_or(
        r#"{"profiles":{},"projects":{},"programs":{}}"#,
    ))?)
}
/// The only variables a provider CLI inherits. Claude Code finds its macOS
/// Keychain login by `USER`, so without it every worker reports no login.
const PROVIDER_ENV: [&str; 10] = [
    "HOME",
    "USER",
    "LOGNAME",
    "PATH",
    "LANG",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "MISE_DATA_DIR",
    "TMPDIR",
];
const ROLES: [&str; 5] = ["reviewer", "auditor", "critic", "verifier", "explainer"];
fn validate_profile(p: &V) -> Result<()> {
    ensure!(
        p["roles"].as_object().is_some_and(|o| !o.is_empty()),
        "Missing routes"
    );
    ensure!(
        p["allowed"]
            .as_array()
            .is_some_and(|a| a.iter().all(|v| v == "codex" || v == "claude")),
        "Invalid provider policy"
    );
    for (role, route) in p["roles"].as_object().context("Missing roles")? {
        ensure!(
            ROLES.contains(&role.as_str())
                || matches!(role.as_str(), "planner" | "researcher" | "builder"),
            "Unknown role"
        );
        let provider = route["provider"].as_str().context("Missing provider")?;
        ensure!(
            matches!(provider, "codex" | "claude")
                && p["allowed"]
                    .as_array()
                    .is_some_and(|a| a.contains(&route["provider"])),
            "Provider denied by profile"
        );
        ensure!(
            route["model"]
                .as_str()
                .is_some_and(|m| valid(m) && !m.starts_with('-')),
            "Invalid model"
        );
        models::check(provider, route["model"].as_str().unwrap())?;
        let e = route["effort"].as_str().unwrap_or("");
        ensure!(
            matches!(e, "low" | "medium" | "high" | "xhigh") || provider == "claude" && e == "max",
            "Invalid effort"
        );
    }
    for (field, max) in [("feature_calls", 256), ("epic_calls", 2048)] {
        ensure!(
            p[field].is_null() || p[field].as_u64().is_some_and(|n| (1..=max).contains(&n)),
            "Invalid {field}"
        );
    }
    if !p["provider_calls"].is_null() {
        let caps = p["provider_calls"]
            .as_object()
            .context("Invalid provider limits")?;
        ensure!(
            caps.iter()
                .all(|(k, v)| matches!(k.as_str(), "claude" | "codex")
                    && v.as_u64().is_some_and(|n| n <= 2048)),
            "Invalid provider limit"
        );
    }
    for (key, limit) in [("calls", 32), ("parallel", 6), ("seconds", 3600)] {
        ensure!(
            p[key].as_u64().is_some_and(|n| n > 0 && n <= limit),
            "Invalid {key} limit"
        );
    }
    Ok(())
}
fn profile(name: &str) -> V {
    let r = json!({"provider":"codex","model":if name=="Practice"{"fixture-small"}else{"fixture-large"},"effort":if name=="Practice"{"low"}else{"high"}});
    json!({"allowed":["codex"],"roles":{"reviewer":r,"auditor":r},"calls":2,"parallel":1,"seconds":30})
}
fn definition(source: &str) -> String {
    hash(&json!([
        source,
        1,
        include_str!("../../workflows/review.md")
    ]))
}
fn validate_program(q: &V) -> Result<()> {
    ensure!(
        q["source"]
            .as_str()
            .is_some_and(|s| (1..=definitions::MAX_SOURCE).contains(&s.len())),
        "Invalid script"
    );
    if !q["manifest"].is_null() {
        definitions::validate(q)?;
        if q["manifest"]["output"] != "json" {
            return Ok(());
        }
    }
    ensure!(
        q["roles"].as_array().is_some_and(|a| !a.is_empty()
            && a.len() <= 5
            && a.iter().all(|v| ROLES.contains(&v.as_str().unwrap_or("")))),
        "Invalid roles"
    );
    ensure!(
        q["decisions"] != true || q["roles"].as_array().unwrap().contains(&json!("verifier")),
        "Declare a verifier for verification decisions"
    );
    Ok(())
}
fn routed(c: &Connection, cfg: &V, q: &V) -> Result<V> {
    let mut cfg = cfg.clone();
    cfg["quota"] = routing::quota(c)?;
    if !q["regenerate"].is_null() {
        let mut request = review::regenerate::request(c, q)?;
        let original = read(c, q["regenerate"].as_str().context("Missing review")?)?;
        if original["manifest"].is_object() {
            let name = original["program"].as_str().context("Missing program")?;
            let pinned = json!({"source":original["source"],"roles":original["declaredRoles"],"manifest":original["manifest"],"version":original["program_version"]});
            if name == "adhoc" {
                request
                    .as_object_mut()
                    .unwrap()
                    .extend(pinned.as_object().unwrap().clone());
            } else {
                cfg["programs"][name] = pinned;
            }
        }
        return plan(&cfg, &request);
    }
    let mut run = plan(&cfg, q)?;
    research::attach_prior(c, &mut run, q["action"] == "start")?;
    Ok(run)
}
fn plan(config: &V, q: &V) -> Result<V> {
    let name = q["program"].as_str().unwrap_or("quick");
    let target = q["target"].as_str().unwrap_or("fixture");
    let demo = matches!(target, "fixture" | "repaired" | "clean");
    let custom = definitions::resolve(config, name, q)?;
    let output = &custom["manifest"]["output"];
    ensure!(
        output != "change" && output != "delivery",
        "Use feature_preview or epic_preview for workspace access"
    );
    let research = output == "investigation";
    let reviewing = review::is_review(&custom);
    let minimum = &custom["manifest"]["minimum"];
    let required = minimum
        .as_object()
        .map(|m| m.values().filter_map(V::as_u64).sum::<u64>());
    let supplied = target == "input";
    ensure!(
        !supplied || !reviewing && !q["input"].is_null(),
        "Select a custom program and supply input"
    );
    ensure!(
        !(demo || supplied) || q["delta"] != true,
        "Delta requires a pull request"
    );
    let source = custom["source"].as_str().context("Missing program")?;
    ensure!(
        !demo || output == "audit",
        "Practice supports Quick Review only"
    );
    let project_name;
    let project = if research && let Some(repo) = q["input"]["local"]["repo"].as_str() {
        project_name = flock::repository(repo)?;
        project_name.as_str()
    } else if demo || supplied {
        ""
    } else {
        review::coordinate(target)?.0
    };
    let policy = &config["projects"][project.to_lowercase()];
    let selected = q["profile"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| demo.then_some("Practice"))
        .or_else(|| policy["default"].as_str())
        .or_else(|| config["default"].as_str())
        .unwrap_or(if demo { "Practice" } else { "" });
    let p = if demo {
        ensure!(
            matches!(selected, "Practice" | "Practice-High"),
            "Select a practice profile"
        );
        profile(selected)
    } else {
        catalog::resolve(config, selected).context("Choose a configured workflow profile")?
    };
    validate_profile(&p).context("Choose a configured workflow profile")?;
    let parity = q["input"]["review"].is_object() && reviewing;
    let regenerating = q["regenerate"].is_string();
    let roles = if parity {
        ensure!(!demo, "Choose a pull request for Trails Review");
        let mut review_request = q.clone();
        review_request["manifest"] = custom["manifest"].clone();
        review::roles(&review_request)?
    } else if research {
        research::roles(&p)
    } else {
        custom["roles"].clone()
    };
    let roles = roles.as_array().context("Missing roles")?;
    ensure!(!roles.is_empty() && roles.len() <= 5, "Declare 1-5 roles");
    let mut routes = json!({});
    let mut switched = json!({});
    for r in roles {
        let key = r.as_str().context("Expected role name")?;
        ensure!(
            research || ROLES.contains(&key),
            "Native roles are unavailable to programs"
        );
        let route = &p["roles"][key];
        ensure!(!route.is_null(), "No route for {key}");
        let alternate;
        let route = if let Some(name) = p["fallback"].as_str()
            && routing::exhausted(config, route)
        {
            alternate = catalog::resolve(config, name)?;
            let replacement = &alternate["roles"][key];
            ensure!(
                replacement.is_object()
                    && replacement["provider"] != route["provider"]
                    && p["allowed"]
                        .as_array()
                        .unwrap()
                        .contains(&replacement["provider"])
                    && !routing::exhausted(config, replacement),
                "No permitted fallback for {key}"
            );
            switched[key] = json!({"from":route["provider"],"profile":name});
            replacement
        } else {
            route
        };
        if let Some(allowed) = policy["allowed"].as_array() {
            ensure!(
                allowed.contains(&route["provider"]),
                "Project denies {key} provider"
            )
        }
        routes[key] = route.clone();
    }
    let distinct = routes["reviewer"].is_object()
        && routes["auditor"].is_object()
        && routes["reviewer"]["provider"] != routes["auditor"]["provider"];
    ensure!(
        p["require_diversity"] != true || routes["auditor"].is_null() || distinct,
        "A different audit provider is required"
    );
    ensure!(
        parity || p["calls"].as_u64().unwrap() >= required.unwrap_or(1),
        "Insufficient call allowance"
    );
    ensure!(
        q["focus"].as_str().unwrap_or("").len() <= 4096,
        "Focus too long"
    );
    let mut run = json!({
        "owner":q["owner"].as_str(),
        "settings_revision":config["revision"],"program":name,"target":target,"profile":selected,
        "routes":routes,"definition":definition(source),"source":source,"fixture":demo,
        "focus":q["focus"].as_str().unwrap_or(""),"calls":p["calls"],
        "parallel":p["parallel"],"seconds":p["seconds"],"diverse":distinct,"delta":q["delta"]==true,"version":1});
    if custom["manifest"].is_object() {
        run["manifest"] = custom["manifest"].clone();
        run["declaredRoles"] = custom["roles"].clone();
        run["definition"] = definitions::digest(&run)?.into();
    }
    run["switched"] = switched;
    run["phases"] = p["phases"].clone();
    let profile = json!({"roles":run["routes"],"phases":run["phases"]});
    let mut catalog = config["codex_models"].clone();
    let resolved = models::table(&profile, || {
        if catalog.is_null() {
            catalog = models::codex_catalog()?;
        }
        Ok(catalog.clone())
    })?;
    // Reuse the approval lookup. Fixed IDs must still work offline.
    if reviewing && let Some(list) = catalog["models"].as_array() {
        for route in models::routes(&profile) {
            let route = models::concrete(&resolved, &route)?;
            if route["provider"] == "codex"
                && let Some(model) = route["model"].as_str()
                && let Some(tokens) = list
                    .iter()
                    .find(|m| m["slug"] == model)
                    .and_then(|m| m["context_window"].as_u64())
                    .filter(|n| *n > 0)
            {
                run["context_windows"][model] = json!(tokens);
            }
        }
    }
    // Omit an empty table so profiles with fixed model IDs keep their receipts.
    if resolved.as_object().is_some_and(|t| !t.is_empty()) {
        run["models"] = resolved;
    }
    for field in ["proposal", "evaluate", "retry_of", "owner"] {
        ensure!(
            q[field].is_null() || q[field].as_str().is_some_and(valid),
            "Invalid {field} identifier"
        );
    }
    run["evaluate"] = q["evaluate"].clone();
    run["proposal"] = q["proposal"].clone();
    if let Some(plan) = q["plan"].as_str() {
        ensure!(plan.len() <= 2048, "Plan description too long");
        run["plan"] = json!(plan);
    }
    run["provider_calls"] = json!({});
    let mut planned = std::collections::BTreeMap::<&str, u64>::new();
    for (role, route) in routes.as_object().unwrap() {
        if parity {
            break;
        }
        let Some(count) = minimum[role].as_u64() else {
            continue;
        };
        *planned
            .entry(route["provider"].as_str().context("Missing provider")?)
            .or_default() += count;
    }
    for (provider, cap) in p["provider_calls"].as_object().into_iter().flatten() {
        let limit = cap.as_u64().unwrap().min(p["calls"].as_u64().unwrap());
        ensure!(
            limit >= planned.get(provider.as_str()).copied().unwrap_or_default(),
            "Insufficient {provider} call allowance"
        );
        run["provider_calls"][provider] = json!(limit);
    }
    run["planned"] = json!(planned);
    let custom_program = !research && !reviewing;
    ensure!(
        definitions::bundled_source(source)
            || cfg!(all(
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            )),
        "Dynamic workflows unavailable here"
    );
    run["selection"] = json!(if q["profile"].as_str().is_some_and(|s| !s.is_empty()) {
        "Explicit"
    } else if demo {
        "Practice"
    } else if policy["default"].is_string() {
        "Project default"
    } else {
        "Host default"
    });
    run["retry_of"] = q["retry_of"].clone();
    run["reuse"] = json!(q["reuse"] == true);
    ensure!(
        run["reuse"] != true || reviewing && q["retry_of"].is_string(),
        "Reuse requires a prior review"
    );
    run["decisions"] = json!(custom_program && custom["decisions"] == true);
    ensure!(
        run["decisions"] != true || run["owner"].is_string(),
        "Open from a tracked conversation to use decisions"
    );
    run["program_version"] = if name == "adhoc" {
        V::Null
    } else {
        custom["version"].clone()
    };
    run["expected_calls"] = json!(required);
    run["input"] = q["input"].clone();
    run["roles"] = json!(roles);
    ensure!(
        run["input"].to_string().len() <= if research { 128 * 1024 } else { 8192 },
        "Program input too large"
    );
    if parity {
        ensure!(
            regenerating || p["require_diversity"] != true || distinct,
            "A different audit provider is required"
        );
        if regenerating {
            run["regenerate"] = q["regenerate"].clone();
            run["source_revision"] = q["source_revision"].clone();
        }
        review::configure(&mut run, &p)?;
    }
    if research {
        research::configure(&mut run, q, &p)?;
        run["researchProject"] = json!(project);
    }
    let mut approval = run.clone();
    // Native clients echo the resolved profile even when using a default.
    approval.as_object_mut().unwrap().remove("selection");
    run["receipt"] = json!(hash(&approval));
    Ok(run)
}
pub(crate) fn completed_research(root: &Path, id: &str) -> Result<V> {
    let c = Connection::open_with_flags(
        root.join("workflows.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let run = read(&c, id)?;
    ensure!(
        run["state"] == "complete" && run["research"].is_object() && run["report"].is_object(),
        "Choose completed research"
    );
    Ok(run)
}

fn read(c: &Connection, id: &str) -> Result<V> {
    let raw: String = c
        .query_row("SELECT body FROM runs WHERE id=?", [id], |r| r.get(0))
        .context("Unknown run")?;
    Ok(serde_json::from_str(&raw)?)
}
fn within_depth(v: &V, depth: usize) -> bool {
    if depth == 0 {
        return false;
    }
    match v {
        V::Array(a) => a.iter().all(|v| within_depth(v, depth - 1)),
        V::Object(o) => o.values().all(|v| within_depth(v, depth - 1)),
        _ => true,
    }
}
fn write(c: &Connection, run: &mut V) -> Result<()> {
    if run["research"].is_object() {
        run["progress"] = research::progress(run);
    }
    run["revision"] = json!(run["revision"].as_u64().unwrap_or(0) + 1);
    ensure!(within_depth(run, 64), "Run exceeds nesting limit");
    let body = run.to_string();
    ensure!(body.len() <= 2800000, "Run exceeds storage limit");
    let tx = c
        .is_autocommit()
        .then(|| c.unchecked_transaction())
        .transpose()?;
    c.execute(
        "UPDATE runs SET state=?,updated=?,body=? WHERE id=?",
        params![run["state"].as_str(), now(), body, run["id"].as_str()],
    )?;
    if matches!(
        run["state"].as_str(),
        Some("complete" | "failed" | "cancelled" | "incomplete" | "interrupted")
    ) {
        research::notebook::finished(c, run)?;
        library::finished(c, run)?;
    }
    trails::record(c, run, trails::Change::Save)?;
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(())
}
/// Attach bounded progress only. Keep source, model outputs, input and even
/// script-defined phase names out of the shared attention snapshot.
pub(crate) fn progress(root: &Path, snapshot: &mut V) -> Result<()> {
    let c = Connection::open_with_flags(
        root.join("workflows.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    c.busy_timeout(Duration::from_millis(20))?;
    let mut stmt=c.prepare("SELECT json_extract(body,'$.owner'), json_extract(body,'$.program'),state, (SELECT count(*) FROM json_each(runs.body,'$.steps') WHERE json_extract(value,'$.state')='complete'),id,json_array_length(body,'$.steps'),(SELECT count(*) FROM json_each(runs.body,'$.steps') WHERE json_extract(value,'$.state')='running'),json_extract(body,'$.pendingVerification')=1 FROM runs WHERE json_valid(body) AND state IN ('running','queued','cancelling') ORDER BY json_extract(body,'$.pendingVerification')=1 DESC,state='running' DESC,rowid LIMIT 8")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let Some(id) = row.get::<_, Option<String>>(0)? else {
            continue;
        };
        if let Some(agent) = snapshot["agents"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .find(|v| v["id"] == id)
        {
            if agent["workflow"].is_null() {
                let program: String = row.get(1)?;
                let state: String = row.get(2)?;
                let n: u32 = row.get(3)?;
                let total: u32 = row.get(5)?;
                let active: u32 = row.get(6)?;
                let waiting = row.get::<_, Option<bool>>(7)?.unwrap_or_default();
                agent["workflow"] = json!({"id":row.get::<_,String>(4)?,"waiting":waiting,"title":if waiting{format!("{program} · awaiting verification")}else if total==0 || state!="running" {format!("{program} · {state}")} else {format!("{program} · {n}/{total} complete · {active} active")},"count":1});
            } else {
                agent["workflow"]["count"] =
                    json!(agent["workflow"]["count"].as_u64().unwrap_or(1) + 1);
            }
        }
    }
    flock::activity::progress(&c, snapshot)?;
    proposals::pending(&c, snapshot)?;
    flock::activity::failures(&c, snapshot)?;
    handoffs::progress(&c, snapshot)?;
    Ok(())
}
fn owner_current(root: &Path, owner: &str) -> Result<bool> {
    let c = crate::database::open(root, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let Some((session, block)): Option<(String, String)> = c
        .query_row(
            "SELECT session,block FROM agent_sessions WHERE id=? AND archived_at IS NULL",
            [owner],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    else {
        return Ok(false);
    };
    Ok(crate::terminal::active_agent(&c, &session, &block)?.as_deref() == Some(owner))
}
fn owner_live(root: &Path, owner: &str) -> Result<()> {
    ensure!(
        owner_current(root, owner)?,
        "Conversation changed. Reopen Workflows."
    );
    Ok(())
}
fn verify_providers(draft: &V) -> Result<()> {
    if draft["fixture"] == true {
        return Ok(());
    }
    for route in draft["routes"]
        .as_object()
        .context("Missing routes")?
        .values()
    {
        let provider = route["provider"].as_str().context("Missing provider")?;
        ensure!(
            host::executable(provider).is_some(),
            "{provider} is unavailable on this host"
        );
    }
    Ok(())
}

fn seal(c: &Connection, draft: &mut V, pin: &V, expires: i64) -> Result<()> {
    // Each preview has its own lifetime. Returning to a previous profile
    // must not reactivate a receipt held by a different client.
    let stored = json!({"approval": draft["receipt"], "pin":pin});
    draft["receipt"] = json!(uuid::Uuid::new_v4().to_string());
    draft["valid_for"] = json!((expires - now()).max(0));
    draft["pin"] = pin.clone();
    draft["expires"] = json!(expires);
    draft["quota"] = routing::quota(c)?;
    c.execute("DELETE FROM previews WHERE expires<=?", [now()])?;
    c.execute(
        "INSERT INTO previews(receipt,pin,expires) VALUES(?,?,?)",
        params![draft["receipt"].as_str(), stored.to_string(), expires],
    )?;
    Ok(())
}

// The saved review belongs to the run, independently of task publication.
// Resolve only the fixed file under a canonical UUID, never a caller-supplied path.
pub(crate) fn trail_report(root: &Path, id: &str) -> Result<(std::fs::File, std::path::PathBuf)> {
    use rustix::fs::{Mode, OFlags, openat};
    ensure!(
        uuid::Uuid::parse_str(id)?.to_string() == id,
        "Invalid review ID"
    );
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let base = std::fs::File::open(root)?;
    let reviews = openat(
        base,
        "flock-reviews",
        flags | OFlags::DIRECTORY,
        Mode::empty(),
    )?;
    let run = openat(reviews, id, flags | OFlags::DIRECTORY, Mode::empty())?;
    let file = std::fs::File::from(openat(run, "overview.html", flags, Mode::empty())?);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() > 0,
        "Review report unavailable"
    );
    Ok((
        file,
        root.join("flock-reviews").join(id).join("overview.html"),
    ))
}

fn trail_query(root: &Path, c: &mut Connection, q: &V) -> Result<V> {
    let id = q["id"].as_str().unwrap_or("");
    if q["action"] == "trails_report" {
        use std::io::Read;
        let html = if let Some(snapshot) = c
            .query_row(
                "SELECT html FROM trail_report_versions WHERE id=?",
                [id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            snapshot
        } else {
            let (file, _) = trail_report(root, id).context("Review report unavailable")?;
            let mut html = String::new();
            file.take(2_800_001).read_to_string(&mut html)?;
            review::display_html(c, id, html)
        };
        let result = json!({"id":id, "html":html});
        ensure!(
            result.to_string().len() <= 3 * 1024 * 1024 && html.len() <= 2_800_000,
            "Report too large"
        );
        return Ok(result);
    }
    let mut result = trails::query(c, q)?;
    if q["action"] == "trails_inspect" {
        // Publication can finish after the last event or expire without a new one.
        result["hasReport"] = json!(trail_report(root, id).is_ok());
    }
    Ok(result)
}

pub(crate) fn archived_report(root: &Path, id: &str) -> Result<Option<V>> {
    Ok(db(root)?.query_row(
        "SELECT source,created,length(CAST(html AS blob)) FROM trail_report_versions WHERE id=?",
        [id], |r|Ok(json!({"run":r.get::<_,String>(0)?,"created":r.get::<_,i64>(1)?,
            "bytes":r.get::<_,u64>(2)?,"version":id}))).optional()?)
}

pub(crate) fn inspect_reference(
    root: &Path,
    id: &str,
    step: Option<&str>,
    evidence: bool,
) -> Result<V> {
    let mut c = db(root)?;
    let request = if evidence {
        json!({"action":"trails_evidence","id":id,"key":step})
    } else {
        json!({"action":"trails_inspect","id":id,"step":step,"junction":true,
            "history":step.is_some_and(|key|key.starts_with("history-"))})
    };
    trail_query(root, &mut c, &request)
}

fn enqueue(tx: &Connection, run: &mut V, key: &str, fingerprint: &str) -> Result<()> {
    enqueue_with_id(tx, run, key, fingerprint, &uuid::Uuid::new_v4().to_string())
}

fn enqueue_with_id(
    tx: &Connection,
    run: &mut V,
    key: &str,
    fingerprint: &str,
    id: &str,
) -> Result<()> {
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM runs WHERE state IN ('running','queued','cancelling')",
        [],
        |r| r.get(0),
    )?;
    ensure!(count < 8, "Queue full");
    run["id"] = json!(id);
    proposals::claim(tx, run)?;
    research::notebook::seed(run);
    run["state"] = json!("queued");
    run["created"] = json!(now());
    run["steps"] = json!([]);
    run["revision"] = json!(1);
    tx.execute(
        "INSERT INTO runs VALUES(?,?,?,'queued',?,?)",
        params![run["id"].as_str(), key, fingerprint, now(), run.to_string()],
    )?;
    trails::record(tx, run, trails::Change::Start)?;
    Ok(())
}

fn command(root: &Path, mut q: V) -> Result<V> {
    let _request = shutdown::Work::track();
    ensure!(
        !shutdown::draining(),
        "Server restarting. Reconnect to Trails."
    );
    let mut c = db(root)?;
    ensure!(within_depth(&q, 32), "Request exceeds nesting limit");
    if matches!(q["action"].as_str(), Some("preview" | "propose"))
        && let Some(number) = q["target"]
            .as_str()
            .and_then(|s| s.trim_start_matches('#').parse::<u64>().ok())
        && let Some(cwd) = q["cwd"].as_str()
    {
        let repo = flock::repository(cwd)?;
        ensure!(
            repo.split('/').count() == 2 && !repo.starts_with('/'),
            "Enter the repository explicitly as owner/repo#number"
        );
        q["target"] = json!(format!("{repo}#{number}"));
    }
    if q["action"] == "proposal" {
        return proposals::open(&c, q["id"].as_str().context("Missing proposal")?);
    }
    if q["action"] == "propose" {
        ensure!(
            q["owner"].is_string(),
            "Propose from a tracked conversation"
        );
        q["proposal"] = json!(format!("proposal-{}", uuid::Uuid::new_v4()));
    }
    let action = q["action"].as_str().context("Missing action")?;
    let id = q["id"].as_str().unwrap_or("");
    if action.starts_with("trails_") {
        return trail_query(root, &mut c, &q);
    }
    if action.starts_with("feature_")
        || action.starts_with("epic_")
        || action.starts_with("review_")
        || action.starts_with("flock_")
    {
        let mut out = flock::dispatch(root, &q)?;
        if let Some(expires) = out["expires"].as_i64() {
            out["valid_for"] = json!((expires - now()).max(0));
        }
        return Ok(out);
    }
    if matches!(action, "preview" | "propose" | "reroute" | "start") {
        ensure!(
            !root.join("workflows.disabled").exists(),
            "New workflow runs disabled on this host"
        );
    }
    match action {
        "research_schedule" | "research_unschedule" => {
            return research::notebook::manage(root, &mut c, &q);
        }
        "research_save" => return research::evidence::save(root, &c, id),
        "compare" => {
            return evaluation::compare(&c, id, q["other"].as_str().context("Missing comparison")?);
        }
        "events" | "search" => return library::browse(&c, &q),
        "dismiss" => {
            proposals::dismiss(&c, id)?;
            return library::recent(&c);
        }
        _ => (),
    }
    if action == "list" {
        return library::recent(&c);
    }
    if action == "history" {
        return catalog::history(&c, q["name"].as_str().context("Missing name")?);
    }
    if action == "inspect" {
        if let Some(since) = q["since"].as_u64()
            && c.query_row(
                "SELECT json_extract(body,'$.revision')=? AND json_extract(body,'$.research') IS NULL FROM runs WHERE id=?",
                params![since, id],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(json!({"id":id,"unchanged":true}));
        }
        let mut run = read(&c, id)?;
        if review::native(&run)
            && run["regenerate"].is_null()
            && run["report"].is_object()
            && matches!(run["state"].as_str(), Some("complete" | "incomplete"))
        {
            run["can_regenerate"] = json!(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflow_evidence WHERE id=?)",
                [id],
                |row| row.get::<_, bool>(0)
            )?);
        }
        research::notebook::decorate(&c, &mut run)?;
        return Ok(run);
    }
    // Resolve the revision before taking the writer lock. Only the server
    // can supply a live snapshot. The start request echoes its short-lived receipt.
    if matches!(action, "preview" | "propose" | "start")
        && let Some(owner) = q["owner"].as_str()
    {
        owner_live(root, owner)?;
    }
    if action == "preview" {
        ensure!(
            q["proposal"].is_null(),
            "Use the proposal to change its execution profile."
        );
    }
    if action == "save" {
        validate_program(&q)?;
        script::check(root, q["source"].as_str().unwrap())?;
    }
    let mut pin = V::Null;
    if matches!(action, "preview" | "propose") {
        let draft = routed(&c, &settings(&c)?, &q)?;
        if !definitions::bundled_source(draft["source"].as_str().unwrap_or_default()) {
            script::check(root, draft["source"].as_str().context("Missing program")?)?;
        }
        if draft["fixture"] != true {
            verify_providers(&draft)?;
            let target = draft["target"].as_str().unwrap();
            if let Some(snapshot) = evaluation::original(&c, &draft)? {
                pin = snapshot["pin"].clone();
                pin["digest"] = snapshot["digest"].clone();
            } else if target != "input" {
                pin = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(review::pin_for(&draft))?;
            }
        }
    }
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut cfg = settings(&tx)?;
    let out = match action {
        "reroute" => proposals::reroute(root, &tx, &q)?,
        "preview" | "propose" => {
            let mut draft = routed(&tx, &cfg, &q)?;
            if draft["fixture"] == true
                && let Some(snapshot) = evaluation::original(&tx, &draft)?
            {
                pin = json!({"digest":snapshot["digest"]});
            }
            verify_providers(&draft)?;
            seal(&tx, &mut draft, &pin, now() + proposals::LIFETIME)?;
            if action == "propose" {
                proposals::stage(&tx, &draft)?
            } else {
                draft
            }
        }
        "configure" | "save" | "delete" => {
            let name = q["name"]
                .as_str()
                .filter(|s| valid(s))
                .context("Invalid name")?;
            ensure!(
                !matches!(
                    name,
                    "quick" | "full" | "adhoc" | "Practice" | "Practice-High"
                ),
                "Reserved name"
            );
            ensure!(
                action != "save"
                    || definitions::preset(name).is_none()
                    || cfg["programs"][name].is_object(),
                "Reserved program name"
            );
            ensure!(
                q["revision"] == cfg["revision"],
                "Settings changed. Refresh first."
            );
            if action == "configure" {
                catalog::configure(&mut cfg, &q, name)?;
            } else {
                catalog::change_program(&tx, &mut cfg, &q, name)?;
            }
            cfg["revision"] = json!(cfg["revision"].as_u64().unwrap_or(0) + 1);
            ensure!(cfg.to_string().len() < 262144, "Settings too large");
            tx.execute(
                "INSERT OR REPLACE INTO settings VALUES('config',?)",
                [cfg.to_string()],
            )?;
            library::recent(&tx)?
        }
        "start" => {
            let key = q["key"]
                .as_str()
                .filter(|s| valid(s))
                .context("Invalid request key")?;
            let fingerprint = hash(&q);
            if let Some((old, f)) = tx
                .query_row(
                    "SELECT id,fingerprint FROM runs WHERE request=?",
                    [key],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?
            {
                ensure!(fingerprint == f, "Request key already used");
                read(&tx, &old)?
            } else {
                let mut run = routed(&tx, &cfg, &q)?;
                let stored: String = tx
                    .query_row(
                        "SELECT pin FROM previews WHERE receipt=? AND expires>?",
                        params![q["receipt"].as_str(), now()],
                        |r| r.get(0),
                    )
                    .optional()?
                    .context("Preview expired. Preview again.")?;
                let stored: V = serde_json::from_str(&stored)?;
                if let Some(approval) = stored.get("approval") {
                    ensure!(approval == &run["receipt"], "Refresh the execution preview");
                    run["pin"] = stored["pin"].clone();
                } else {
                    // Hosts may restart while a pre-upgrade preview is still open.
                    ensure!(
                        q["receipt"] == hash(&json!([run["receipt"], stored])),
                        "Refresh the execution preview"
                    );
                    run["pin"] = stored;
                }
                run["receipt"] = q["receipt"].clone();
                // Retries with the original key have already returned above.
                // Any later failure rolls back consumption with the run insert.
                tx.execute(
                    "DELETE FROM previews WHERE receipt=?",
                    [q["receipt"].as_str()],
                )?;
                if let Some(old) = q["retry_of"].as_str() {
                    let prior = read(&tx, old)?;
                    ensure!(
                        prior["target"] == run["target"] && prior["program"] == run["program"],
                        "Different rerun target"
                    );
                    if run["reuse"] == true {
                        ensure!(
                            matches!(
                                prior["state"].as_str(),
                                Some("failed" | "incomplete" | "interrupted")
                            ),
                            "Only failed or incomplete reviews can reuse steps"
                        );
                    }
                }
                enqueue(&tx, &mut run, key, &fingerprint)?;
                // Keep evidence and successful worker results until all their consumers settle.
                tx.execute("DELETE FROM runs WHERE updated<? AND state NOT IN ('running','queued','cancelling')
                    AND id NOT IN (SELECT latest FROM research_schedules WHERE status='active'
                        UNION ALL SELECT source FROM research_schedules WHERE status='active')
                    AND id NOT IN (SELECT coalesce(json_extract(body,'$.regenerate'),'')
                        FROM runs WHERE state IN ('queued','running','cancelling') AND json_valid(body)
                        UNION ALL SELECT coalesce(json_extract(body,'$.evaluate'),'')
                        FROM runs WHERE state IN ('queued','running','cancelling') AND json_valid(body)
                        UNION ALL SELECT coalesce(json_extract(body,'$.retry_of'),'')
                        FROM runs WHERE state IN ('queued','running','cancelling') AND json_valid(body)
                          AND json_extract(body,'$.reuse')=1)
                    AND CASE WHEN json_valid(body) THEN coalesce(json_extract(body,'$.review_delivery.state'),'') NOT IN ('sending','unknown') ELSE 1 END",[now()-30*86400])?;
                tx.execute(
                    "DELETE FROM research_grants WHERE source NOT IN (SELECT id FROM runs)",
                    [],
                )?;
                tx.execute("DELETE FROM research_schedules WHERE status!='active' AND latest NOT IN (SELECT id FROM runs)",[])?;
                tx.execute("DELETE FROM workflow_proposals WHERE run IS NOT NULL AND NOT EXISTS (SELECT 1 FROM runs WHERE runs.id=workflow_proposals.run)",[])?;
                tx.execute("DELETE FROM workflow_events WHERE id LIKE 'native:%' AND json_extract(body,'$.created')<?",[now()-30*86400])?;
                for table in ["workflow_evidence", "workflow_events"] {
                    tx.execute(
                        &format!("DELETE FROM {table} WHERE id NOT LIKE 'native:%' AND id NOT IN (SELECT id FROM runs)"),
                        [],
                    )?;
                }
                run
            }
        }
        "cancel" => {
            let mut run = read(&tx, id)?;
            if matches!(run["state"].as_str(), Some("queued" | "running")) {
                run["state"] = json!(if run["state"] == "queued" {
                    "cancelled"
                } else {
                    "cancelling"
                });
                if run["state"] == "cancelled" {
                    run["finished"] = json!(now());
                }
                write(&tx, &mut run)?;
            }
            run
        }
        _ => bail!("Unknown workflow action"),
    };
    tx.commit()?;
    if action == "start"
        && let Err(e) = review::prune(root, &c)
    {
        eprintln!("Could not prune expired Trails reports: {e}");
    }
    Ok(out)
}

pub(crate) fn attach(command: &mut std::process::Command, provider: &str, root: &Path) {
    if provider == "claude" && root.join("workflows.sqlite3").is_file() {
        match plugin(root) {
            Ok(dir) => {
                command.arg("--plugin-dir").arg(dir);
            }
            Err(e) => eprintln!("Workflow plugin unavailable: {e}"),
        }
    }
}
/// Materialize only the version embedded in this server. A fresh directory
/// avoids adopting unrelated plugin files or executing user-editable hooks.
pub(crate) fn plugin(root: &Path) -> Result<std::path::PathBuf> {
    let manifest = r#"{"name":"collie","version":"1.2.0","description":"Trails research, reviews, features and epics on Collie"}"#;
    let skill = include_str!("../../skills/workflow/SKILL.md");
    let mut skills = flock::SKILLS.to_vec();
    skills.push(("workflow", skill));
    skills.extend(crate::terminal::retro::SKILLS);
    let version = hash(&json!([manifest, skills]));
    let dir = root.join(format!("workflow-plugin-{version}"));
    if !dir.exists() {
        let tmp = tempfile::tempdir_in(root)?;
        for (name, body) in &skills {
            let d = tmp.path().join("skills").join(name);
            host::create(&d)?;
            fs::write(d.join("SKILL.md"), body)?;
        }
        host::create(&tmp.path().join(".claude-plugin"))?;
        fs::write(tmp.path().join(".claude-plugin/plugin.json"), manifest)?;

        if let Err(e) = fs::rename(tmp.path(), &dir)
            && !dir.is_dir()
        {
            return Err(e.into());
        }
    }
    for (sub, n) in [("", 2), ("skills", skills.len()), (".claude-plugin", 1)] {
        let path = if sub.is_empty() {
            dir.clone()
        } else {
            dir.join(sub)
        };
        ensure!(
            path.symlink_metadata()?.is_dir() && fs::read_dir(path)?.count() == n,
            "Unexpected plugin tree"
        );
    }
    let mut files = vec![(".claude-plugin/plugin.json".to_owned(), manifest)];
    for (name, expected) in skills {
        let d = dir.join("skills").join(name);
        ensure!(
            d.symlink_metadata()?.is_dir() && fs::read_dir(d)?.count() == 1,
            "Unexpected plugin directory"
        );
        files.push((format!("skills/{name}/SKILL.md"), expected));
    }
    for (name, expected) in files {
        let path = dir.join(name);
        let m = path.symlink_metadata()?;
        ensure!(
            m.is_file()
                && m.len() == expected.len() as u64
                && fs::read_to_string(path)? == expected,
            "Unexpected plugin file"
        );
    }
    Ok(dir)
}
pub(crate) fn start(
    root: std::sync::Arc<std::path::PathBuf>,
    ready: tokio::sync::watch::Sender<bool>,
) {
    // Attention snapshots stay read-only and never wait on repository I/O.
    let plans = root.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let path = plans.clone();
            if let Ok(Err(error)) =
                tokio::task::spawn_blocking(move || feature::retire_stale(&path)).await
            {
                eprintln!("Checking pending feature plans: {error:#}");
            }
        }
    });
    tokio::spawn(async move {
        loop {
            if let Err(e) = engine::serve(&root, &ready).await {
                ready.send_replace(false);
                eprintln!("Workflow scheduler restarting: {e:#}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    });
}
pub(crate) async fn handle(service: &Service, request: Request) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let body = axum::body::to_bytes(request.into_body(), 65536)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let q: V = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    if q["action"] == "limits" {
        service.usage.current(&service.root, false).await;
        return Ok(Json(json!({"capacity":db(&service.root).and_then(|c|routing::quota(&c)).unwrap_or_default()})).into_response());
    }
    let root = service.root.clone();
    let result = tokio::task::spawn_blocking(move || command(&root, q))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut response = result.unwrap_or_else(|e| json!({"error":format!("{e:#}")}));
    if matches!(
        response["state"].as_str(),
        Some("queued" | "running" | "cancelling")
    ) {
        // Do not persist a client clock sample or include it in admission.
        response["observed_at"] = json!(now());
    }
    Ok(Json(response).into_response())
}

#[derive(clap::Args)]
pub(crate) struct Cli {
    /// skill, trail-review, trail-feature, trail-epic, trail-research, list, history, search, propose,
    /// proposal, preview, start, inspect, wait, cancel, compare, research_save, configure, save or delete
    action: String,
    /// JSON object, or - to read stdin
    #[arg(default_value = "{}")]
    request: String,
}
impl Cli {
    pub(crate) fn run(self) -> Result<()> {
        if let Some(skill) = flock::skill(&self.action) {
            print!("{skill}");
            return Ok(());
        }
        if self.action == "skill" {
            print!("{}", include_str!("../../skills/workflow/SKILL.md"));
            return Ok(());
        }
        let root = host::state()?;
        let mut q: V = if self.request == "-" {
            serde_json::from_reader(std::io::stdin().take(65537))?
        } else {
            serde_json::from_str(&self.request)?
        };
        ensure!(
            q.is_object() && q.to_string().len() <= 65536,
            "Expected a small JSON object"
        );
        if matches!(
            self.action.as_str(),
            "preview" | "propose" | "start" | "feature_preview" | "epic_preview"
        ) {
            q.as_object_mut().unwrap().remove("owner");
            if host::setting("REX_BLOCK").is_some() {
                // Rex may export only the pane ID. Resolve it exactly as task
                // updates and hooks do, before opening the attention database.
                let [session, block] = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(crate::rex::terminal())?;
                let attention =
                    crate::database::open(&root, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                q["owner"] = json!(crate::terminal::active_agent(&attention, &session, &block)?);
            }
        }
        ensure!(
            !matches!(
                self.action.as_str(),
                "research_schedule" | "research_unschedule" | "reroute"
            ) && (self.action != "start" || q["proposal"].is_null()),
            "Approve a proposed workflow in Collie"
        );
        if self.action.starts_with("feature_")
            || self.action.starts_with("epic_")
            || self.action.starts_with("review_")
            || self.action.starts_with("flock_")
        {
            ensure!(
                matches!(
                    self.action.as_str(),
                    "feature_preview"
                        | "epic_preview"
                        | "feature_list"
                        | "epic_list"
                        | "feature_inspect"
                        | "epic_inspect"
                        | "review_report"
                        | "flock_usage"
                ),
                "Approve Trails actions in Collie"
            );
            q["action"] = json!(self.action);
            let mut response = command(&root, q.clone())?;
            if self.action.ends_with("_preview")
                && response["receipt"].is_string()
                && !(self.action == "epic_preview" && q["dry_run"] == true)
                && response["existing"] != true
            {
                response = flock::propose(&root, &q, response)?;
            }
            println!("{response}");
            return Ok(());
        }
        let wait = self.action == "wait";
        q["action"] = json!(if wait { "inspect" } else { &self.action });
        for i in 0..=600 {
            let mut v = command(&root, q.clone())?;
            if self.action == "proposal" && v["id"].is_null() {
                v = proposals::status(&v);
            }
            if !wait
                || i == 600
                || !matches!(
                    v["state"].as_str(),
                    Some("running" | "queued" | "cancelling")
                )
            {
                println!("{v}");
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Ok(())
    }
}
pub(crate) use script::child as vm;
pub(crate) use worker::{fixture, supervise};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_lookup_rejects_links_outside_the_run() -> Result<()> {
        let root = tempfile::tempdir()?;
        let id = uuid::Uuid::new_v4().to_string();
        let folder = root.path().join("flock-reviews").join(&id);
        std::fs::create_dir_all(&folder)?;
        let page = folder.join("overview.html");
        let other = root.path().join("overview.html");
        std::fs::write(&other, "private")?;
        std::os::unix::fs::symlink(&other, &page)?;
        assert!(trail_report(root.path(), &id).is_err());
        std::fs::remove_file(&page)?;
        std::fs::remove_dir(&folder)?;
        std::os::unix::fs::symlink(root.path(), &folder)?;
        assert!(trail_report(root.path(), &id).is_err());
        Ok(())
    }

    #[test]
    fn plugin_stays_inside_the_server_state() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut command = std::process::Command::new("claude");
        attach(&mut command, "claude", dir.path());
        assert_eq!(command.get_args().count(), 0);
        initialize(dir.path())?;
        attach(&mut command, "claude", dir.path());
        let plugin = plugin(dir.path())?;
        assert!(plugin.starts_with(dir.path()));
        assert_eq!(command.get_args().next().unwrap(), "--plugin-dir");
        assert_eq!(
            fs::read_to_string(plugin.join("skills/workflow/SKILL.md"))?,
            include_str!("../../skills/workflow/SKILL.md")
        );
        for kind in ["review", "feature", "epic"] {
            let name = format!("trail-{kind}");
            let body = fs::read_to_string(plugin.join(format!("skills/{name}/SKILL.md")))?;
            assert!(body.starts_with(&format!("---\nname: {name}\n")));
            assert_eq!(flock::skill(&name), Some(body.as_str()));
            assert!(flock::skill(&format!("flock-{kind}")).is_none());
            assert!(!plugin.join(format!("skills/flock-{kind}")).exists());
        }
        fs::write(plugin.join("hooks.json"), "{}")?;
        assert!(super::plugin(dir.path()).is_err());
        let mut codex = std::process::Command::new("codex");
        attach(&mut codex, "codex", dir.path());
        assert_eq!(codex.get_args().count(), 0);
        Ok(())
    }

    #[test]
    fn simultaneous_admission_returns_one_run() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        initialize(root)?;
        let mut preview = command(root, json!({"action":"preview"}))?;
        preview["key"] = json!("duplicate");
        preview["action"] = json!("start");
        std::thread::scope(|scope| -> Result<()> {
            let other = scope.spawn(|| command(root, preview.clone()));
            let first = command(root, preview.clone())?;
            let second = other.join().unwrap()?;
            assert_eq!(first["id"], second["id"]);
            assert_eq!(
                db(root)?.query_row("SELECT count(*) FROM runs", [], |r| r.get::<_, i32>(0))?,
                1
            );
            let stopped = command(root, json!({"action":"cancel","id":first["id"]}))?;
            assert_eq!(stopped["state"], "cancelled");
            assert_eq!(command(root, preview.clone())?["state"], "cancelled");
            Ok(())
        })
    }

    #[test]
    fn native_routes_are_never_available_to_custom_programs() {
        let mut p = profile("Practice");
        for role in ["builder", "planner", "researcher"] {
            p["roles"][role] = p["roles"]["reviewer"].clone();
            assert!(validate_profile(&p).is_ok());
            let request = json!({"source":"return true","roles":[role]});
            assert!(validate_program(&request).is_err());
            let cfg = json!({"profiles":{"Work":p},"programs":{"saved":request}});
            let q = json!({"profile":"Work","program":"saved","input":"text","target":"input"});
            assert!(plan(&cfg, &q).is_err());
        }
    }

    #[test]
    fn approval_is_bound_to_program_and_input() -> Result<()> {
        let cfg = json!({"profiles":{"sample":profile("Practice")}});
        let mut q = json!({"program":"adhoc","profile":"sample","target":"input","source":"return true","roles":["reviewer"],"input":"a"});
        if !cfg!(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )) {
            assert!(plan(&cfg, &q).is_err());
            return Ok(());
        }
        let original = plan(&cfg, &q)?;
        q["input"] = json!("b");
        assert_ne!(original["receipt"], plan(&cfg, &q)?["receipt"]);
        q["input"] = json!("a");
        q["source"] = json!("return false");
        assert_ne!(original["receipt"], plan(&cfg, &q)?["receipt"]);
        Ok(())
    }

    #[test]
    fn provider_workers_keep_the_login_identity() {
        // Without USER, Claude Code cannot read its Keychain login on macOS.
        for key in ["HOME", "USER", "PATH"] {
            assert!(PROVIDER_ENV.contains(&key), "{key}");
        }
    }

    #[test]
    fn latest_models_are_sealed_into_the_approval() -> Result<()> {
        let route = |provider, model| json!({"provider":provider,"model":model,"effort":"high"});
        let p = json!({"allowed":["claude","codex"],"calls":2,"parallel":1,"seconds":60,
            "roles":{"reviewer":route("claude","opus-latest"),"auditor":route("codex","astra-latest")}});
        let listed = |slug: &str| json!({"slug":slug,"visibility":"list","context_window":200000});
        let mut cfg = json!({"profiles":{"Default":p},"default":"Default",
            "codex_models":{"models":[listed("gpt-6.2-astra"),listed("gpt-6.3-astra")]}});
        let q = json!({"program":"quick","target":"acme/widget#1"});
        let run = plan(&cfg, &q)?;
        assert_eq!(
            run["models"],
            json!({"claude/opus-latest/high":"opus","codex/astra-latest/high":"gpt-6.3-astra"})
        );
        assert_eq!(run["context_windows"], json!({"gpt-6.3-astra":200000}));
        assert_eq!(budget::evidence(&run), 300000);
        assert_eq!(run["routes"]["auditor"]["model"], "astra-latest");
        let step = routing::effective(&run, &json!(1), "auditor")?;
        assert_eq!(
            (&step["model"], &step["requested"]),
            (&json!("gpt-6.3-astra"), &json!("astra-latest"))
        );
        // A newer release changes the receipt, so an older approval cannot start it.
        cfg["codex_models"]["models"]
            .as_array_mut()
            .unwrap()
            .push(listed("gpt-6.4-astra"));
        let newer = plan(&cfg, &q)?;
        assert_eq!(newer["models"]["codex/astra-latest/high"], "gpt-6.4-astra");
        assert_ne!(run["receipt"], newer["receipt"]);
        cfg["profiles"]["Default"]["roles"]["reviewer"]["model"] = json!("opal-latest");
        assert!(plan(&cfg, &q).is_err());
        Ok(())
    }

    #[test]
    fn pinned_profiles_keep_their_receipts() -> Result<()> {
        let cfg = json!({"profiles":{"sample":profile("Practice")},"default":"sample"});
        let run = plan(&cfg, &json!({"program":"quick","target":"acme/widget#1"}))?;
        assert!(run["models"].is_null());
        Ok(())
    }
}
