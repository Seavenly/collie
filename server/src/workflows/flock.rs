//! Common contracts for host-enforced operations. Writable strategies return a
//! plan at preview. Workers have no access to this dispatcher.
use super::*;
pub(super) mod activity;
mod budget;
mod provider;
pub(super) use budget::{UncertainAssessment, cancel, recover, resume};
pub(super) use provider::{Slot, agent, assessment};

pub(super) const FEATURE_ROLES: [&str; 6] = [
    "planner",
    "builder",
    "critic",
    "reviewer",
    "auditor",
    "explainer",
];

pub(super) const SKILLS: [(&str, &str); 4] = [
    (
        "trail-research",
        include_str!("../../../skills/trail-research/SKILL.md"),
    ),
    (
        "trail-review",
        include_str!("../../../skills/trail-review/SKILL.md"),
    ),
    (
        "trail-feature",
        include_str!("../../../skills/trail-feature/SKILL.md"),
    ),
    (
        "trail-epic",
        include_str!("../../../skills/trail-epic/SKILL.md"),
    ),
];
pub(super) fn skill(name: &str) -> Option<&'static str> {
    SKILLS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

pub(super) fn repository(path: &str) -> Result<String> {
    ensure!(
        Path::new(path).is_absolute(),
        "Choose an absolute repository path on the task host"
    );
    let out = std::process::Command::new("git")
        .args(["-C", path, "config", "--get", "remote.origin.url"])
        .output()?;
    if !out.status.success() {
        ensure!(
            out.status.code() == Some(1),
            "Cannot read repository settings"
        );
        return Ok(String::new());
    }
    let raw = std::str::from_utf8(&out.stdout)?.trim();
    let name = if let Ok(url) = url::Url::parse(raw) {
        url.path().trim_matches('/').to_string()
    } else {
        raw.split_once(':')
            .map_or(raw, |(_, v)| v)
            .trim_matches('/')
            .to_owned()
    };
    Ok(name.trim_end_matches(".git").to_lowercase())
}

// Allow an explicit reapproval after raising only numeric ceilings on the
// saved profile. No migration to a different role, provider or model.
pub(super) fn cap_increase(approved: &V, live: &V, child: bool) -> Option<String> {
    let mut old = approved.clone();
    let mut changes = vec![];
    for name in ["epic_calls", "codex", "claude"] {
        let all = name == "epic_calls";
        let a = if all {
            &old[name]
        } else {
            &old["provider_calls"][name]
        };
        let b = if all {
            &live[name]
        } else {
            &live["provider_calls"][name]
        };
        if a == b {
            continue;
        }
        let (before, after) = (a.as_u64()?, b.as_u64()?);
        if after <= before {
            return None;
        }
        changes.push(format!(
            "{} {before} → {after}",
            if all { "Epic" } else { name }
        ));
        if all {
            if !child {
                old["calls"] = b.clone();
            }
            old["epic_calls"] = b.clone();
        } else {
            old["provider_calls"][name] = b.clone();
        }
    }
    (old == *live && !changes.is_empty()).then(|| changes.join(" · "))
}

pub(super) fn profile(root: &Path, q: &V) -> Result<V> {
    let live = live_profile(root, q)?;
    let child = q["parent"].is_string();
    // A higher saved cap must not change or interrupt an approved run.
    // Normalize the parent's call field for a newly previewed child.
    if q["execution"].is_object() && (child || q["epic"].is_string() && q["created"].is_number()) {
        let mut approved = q["execution"].clone();
        if child {
            approved["calls"] = approved["feature_calls"].clone();
        }
        if cap_increase(&approved, &live, child).is_some() {
            return Ok(approved);
        }
    }
    Ok(live)
}

pub(super) fn live_profile(root: &Path, q: &V) -> Result<V> {
    let c = db(root)?;
    let mut cfg = settings(&c)?;
    let pinned =
        q["execution"].is_object() && (q["created"].is_number() || q["parent"].is_string());
    if !pinned {
        cfg["quota"] = routing::quota(&c)?;
    }
    let repo = repository(q["repo"].as_str().context("Missing repo")?)?;
    let project = &cfg["projects"][&repo];
    let name = q["profile"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| project["default"].as_str())
        .or_else(|| cfg["default"].as_str())
        .context("Choose a live execution profile")?;
    let mut p = catalog::resolve(&cfg, name)?;
    p["name"] = json!(name);
    p["project"] = json!(repo);
    let default = p["roles"]["reviewer"].clone();
    ensure!(default.is_object(), "Configure the reviewer role");
    for role in [
        "planner",
        "builder",
        "researcher",
        "reviewer",
        "critic",
        "verifier",
        "auditor",
        "explainer",
    ] {
        if p["roles"][role].is_null() {
            p["roles"][role] = default.clone();
        }
        let route = &p["roles"][role];
        // Quota readings expire. After preview, replay exactly the approved
        // fallback decisions using current route definitions and project policy.
        let switched = if pinned {
            q["execution"]["switched"][role].is_object()
        } else {
            routing::exhausted(&cfg, route)
        };
        if switched && let Some(alt) = p["fallback"].as_str() {
            let other = catalog::resolve(&cfg, alt)?;
            let replacement = other["roles"]
                .get(role)
                .unwrap_or(&other["roles"]["reviewer"]);
            ensure!(
                replacement.is_object()
                    && replacement["provider"] != route["provider"]
                    && p["allowed"]
                        .as_array()
                        .unwrap()
                        .contains(&replacement["provider"])
                    && !routing::exhausted(&cfg, replacement),
                "No permitted fallback for {role}"
            );
            let switch = json!({"from":route["provider"],"profile":alt});
            p["switched"][role] = switch;
            p["roles"][role] = replacement.clone();
        }
        if let Some(allow) = project["allowed"].as_array() {
            ensure!(
                allow.contains(&p["roles"][role]["provider"]),
                "Project denies {role} provider"
            );
        }
    }
    ensure!(
        p["require_diversity"] != true
            || p["roles"]["auditor"]["provider"] != p["roles"]["reviewer"]["provider"],
        "A different audit provider is required"
    );
    // A pinned run replays its approved table. Epic children launched later
    // keep the parent's models even after a newer release.
    let resolved = if pinned {
        q["execution"]["models"].clone()
    } else {
        models::table(&p, models::codex_catalog)?
    };
    if resolved.as_object().is_some_and(|t| !t.is_empty()) {
        p["models"] = resolved;
    }
    let calls = p["calls"].clone();
    if p["feature_calls"].is_null() {
        p["feature_calls"] = calls
    }
    if p["epic_calls"].is_null() {
        p["epic_calls"] = p["feature_calls"].clone()
    }
    p["calls"] = if q["epic"].is_string() && !q["parent"].is_string() {
        p["epic_calls"].clone()
    } else {
        p["feature_calls"].clone()
    };
    if q["dry_run"] != true {
        let mut routes = json!({});
        for role in [
            "planner",
            "builder",
            "reviewer",
            "critic",
            "auditor",
            "explainer",
            "researcher",
            "verifier",
        ] {
            if role == "researcher" && !q["epic"].is_string() && q["grill"] != true {
                continue;
            }
            routes[role] = p["roles"][role].clone();
        }
        verify_providers(&json!({"routes":routes}))?;
    }
    Ok(p)
}

pub(super) fn dispatch(root: &Path, q: &V) -> Result<V> {
    let action = q["action"].as_str().context("Expected action")?;
    let id = q["id"].as_str().unwrap_or_default();
    if action == "flock_usage" {
        return budget::usage(root, id);
    }
    if action == "flock_plan" || action == "flock_dismiss" {
        let mut c = db(root)?;
        if action == "flock_dismiss" {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for table in ["feature_previews", "flock_epic_plans"] {
                tx.execute(&format!("DELETE FROM {table} WHERE receipt IN (SELECT json_extract(body,'$.receipt') FROM flock_plans WHERE id=?)"), [id])?;
            }
            tx.execute("DELETE FROM flock_plans WHERE id=?", [id])?;
            tx.commit()?;
            return library::recent(&c);
        }
        let raw: String = c
            .query_row(
                "SELECT body FROM flock_plans WHERE id=? AND expires>?",
                params![id, now()],
                |r| r.get(0),
            )
            .context("Plan expired or dismissed")?;
        let plan: V = serde_json::from_str(&raw)?;
        if plan["flock"] == "feature" {
            feature::validate_preview(&mut c, &plan)?;
        }
        return Ok(plan);
    }
    if root.join("workflows.disabled").exists() {
        ensure!(
            action.ends_with("_list")
                || action.ends_with("_inspect")
                || action.ends_with("_cancel")
                || action == "review_report",
            "New Trails work disabled on this host"
        );
    }
    if action.starts_with("review_") {
        let mut out = review::handle(root, q)?;
        if action == "review_reconcile" && out["state"] != "pending" {
            out = review::handle(root, &json!({"action":"review_report","id":id}))?;
        }
        out["flock"] = json!("review");
        out["operation"] = json!(action);
        out["id"] = q["id"].clone();
        return Ok(out);
    }
    let kind = if action.starts_with("feature_") {
        "feature"
    } else if action.starts_with("epic_") {
        "epic"
    } else {
        bail!("Unknown Trails action")
    };
    if action.ends_with("_preview") {
        ensure!(
            q["parent"].is_null()
                && q["execution"].is_null()
                && q["stackedOn"].is_null()
                && q["childPlan"].is_null()
                && q["definition"].is_null()
                && q["strategy"].is_null()
                && q["story_evidence"].is_null(),
            "Only an approved Epic may supply a parent, execution snapshot or child evidence"
        );
    }
    if action.ends_with("_preview")
        && let Some(owner) = q["owner"].as_str()
    {
        owner_live(root, owner)?;
    }
    let mut out = if kind == "feature" {
        feature::handle(root, q)?
    } else {
        epic::handle(root, q)?
    };
    if let Some(id) = out["id"].as_str() {
        out["usage"] = budget::usage(root, id)?;
    }
    out["flock"] = json!(kind);
    out["operation"] = json!(if q["receipt"].is_string() && action.starts_with("epic_") {
        "epic_inspect"
    } else {
        action
    });
    Ok(out)
}

pub(super) fn propose(root: &Path, q: &V, mut response: V) -> Result<V> {
    let owner = q["owner"]
        .as_str()
        .context("Propose from a tracked Collie task")?;
    owner_live(root, owner)?;
    let id = format!("flock-plan-{}", uuid::Uuid::new_v4());
    let expires = response["expires"]
        .as_i64()
        .unwrap_or(now() + 900)
        .min(now() + 900);
    response["invitation"] = json!(id);
    let mut c = db(root)?;
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM flock_plans WHERE expires<=?", [now()])?;
    if response["flock"] == "feature" {
        // A story can be reworded or repinned. Without a story, require the
        // same goal so independent work in this conversation survives.
        let receipts = tx
            .prepare(
                "SELECT json_extract(body,'$.receipt') FROM flock_plans
            WHERE owner=?1 AND json_extract(body,'$.flock')='feature'
            AND json_extract(body,'$.repo')=?2 AND json_extract(body,'$.story') IS ?3
            AND (?3 IS NOT NULL OR trim(json_extract(body,'$.goal'))=trim(?4))",
            )?
            .query_map(
                params![
                    owner,
                    response["repo"].as_str(),
                    response["story"].as_str(),
                    response["goal"].as_str()
                ],
                |r| r.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for receipt in receipts {
            feature::revoke(&tx, &receipt)?;
        }
    }
    ensure!(
        tx.query_row("SELECT count(*) FROM flock_plans", [], |r| r
            .get::<_, usize>(0))?
            < 32,
        "Dismiss old Trails proposals first"
    );
    tx.execute(
        "INSERT INTO flock_plans VALUES(?,?,?,?)",
        params![id, owner, expires, response.to_string()],
    )?;
    tx.commit()?;
    let mut proposal = json!({"proposal":id,"run":response["id"],"expires":expires,"state":"awaiting approval","profile":response["profile"],"execution":response["execution"]});
    if response["waveBudget"].is_object() {
        proposal["waveBudget"] = response["waveBudget"].take();
    }
    Ok(proposal)
}

pub(super) fn plans(c: &Connection) -> Result<Vec<V>> {
    let mut s=c.prepare("SELECT id,owner,expires,json_extract(body,'$.flock'),json_extract(body,'$.profile'),coalesce(json_extract(body,'$.epic'),json_extract(body,'$.goal')) FROM flock_plans WHERE expires>? ORDER BY rowid DESC")?;
    Ok(s.query_map([now()],|r|Ok(json!({"id":r.get::<_,String>(0)?,"owner":r.get::<_,String>(1)?,"expires":r.get::<_,i64>(2)?,"program":r.get::<_,String>(3)?,"profile":r.get::<_,Option<String>>(4)?,"target":r.get::<_,Option<String>>(5)?})))?.collect::<rusqlite::Result<_>>()?)
}

/// Consume the task invitation in the same transaction as the launch receipt.
pub(super) fn admitted(c: &Connection, receipt: &str) -> Result<()> {
    c.execute(
        "DELETE FROM flock_plans WHERE json_extract(body,'$.receipt')=?",
        [receipt],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn higher_limits_keep_active_children_at_their_approved_caps() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        initialize(root)?;
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(root)
            .status()?;
        ensure!(git.success());
        let mut cfg = json!({"profiles":{"Work":{"allowed":["codex"],"calls":16,"parallel":2,
            "feature_calls":20,"epic_calls":30,"provider_calls":{"codex":14},"seconds":60,
            "roles":{"reviewer":{"provider":"codex","model":"fixture","effort":"high"}}}},
            "default":"Work","projects":{}});
        let save = |cfg: &V| {
            db(root)?
                .execute(
                    "INSERT OR REPLACE INTO settings VALUES('config',?)",
                    [cfg.to_string()],
                )
                .map_err(anyhow::Error::from)
        };
        save(&cfg)?;
        let mut epic = json!({"repo":root,"epic":"T-1","dry_run":true,"created":1});
        epic["execution"] = profile(root, &epic)?;
        let child =
            json!({"repo":root,"parent":"epic-1","dry_run":true,"execution":epic["execution"]});
        let approved = profile(root, &child)?;
        cfg["profiles"]["Work"]["epic_calls"] = 48.into();
        cfg["profiles"]["Work"]["provider_calls"]["codex"] = 20.into();
        save(&cfg)?;
        assert_eq!(profile(root, &epic)?, epic["execution"]);
        assert_eq!(profile(root, &child)?, approved);
        assert_eq!(live_profile(root, &child)?["epic_calls"], 48);
        cfg["profiles"]["Work"]["provider_calls"]["codex"] = 10.into();
        save(&cfg)?;
        assert_ne!(profile(root, &epic)?, epic["execution"]);
        assert_ne!(profile(root, &child)?, approved);
        Ok(())
    }

    #[test]
    fn pinned_runs_replay_their_approved_models() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        initialize(root)?;
        let route = |provider, model| json!({"provider":provider,"model":model,"effort":"high"});
        let p = json!({"allowed":["claude","codex"],"calls":8,"parallel":2,"seconds":60,
            "roles":{"reviewer":route("claude","opus-latest"),"auditor":route("codex","astra-latest")}});
        let cfg = json!({"profiles":{"Default":p},"default":"Default","projects":{},"programs":{}});
        db(root)?.execute(
            "INSERT OR REPLACE INTO settings VALUES('config',?)",
            [cfg.to_string()],
        )?;
        let repo = root.join("repo");
        fs::create_dir(&repo)?;
        let git = std::process::Command::new("git")
            .arg("init")
            .arg("-q")
            .arg(&repo)
            .status()?;
        ensure!(git.success());
        // The table approved with the parent, before a newer Astra shipped.
        let approved =
            json!({"claude/opus-latest/high":"opus","codex/astra-latest/high":"gpt-6.2-astra"});
        let q = json!({"repo":repo,"parent":"epic","dry_run":true,"execution":{"models":approved}});
        let child = profile(root, &q)?;
        assert_eq!(child["models"], approved);
        let auditor = models::concrete(&child["models"], &child["roles"]["auditor"])?;
        assert_eq!(auditor["model"], "gpt-6.2-astra");
        // An approval without a table cannot launch a FAMILY-latest route.
        let q = json!({"repo":repo,"parent":"epic","dry_run":true,"execution":{}});
        let child = profile(root, &q)?;
        assert!(models::concrete(&child["models"], &child["roles"]["auditor"]).is_err());
        Ok(())
    }
}
