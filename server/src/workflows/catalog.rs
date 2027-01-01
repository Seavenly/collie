//! Inherit routing only. The selected profile always owns its spending and
//! access policy. Resolve the whole chain before allowing a settings write.
use super::*;

pub(super) fn resolve(config: &V, name: &str) -> Result<V> {
    let profiles = &config["profiles"];
    let mut result = profiles[name].clone();
    let mut current = name;
    let mut visited = std::collections::HashSet::new();
    loop {
        ensure!(
            visited.insert(current),
            "Profile inheritance cycle at {current}"
        );
        let p = &profiles[current];
        ensure!(p.is_object(), "Unknown profile {current}");
        ensure!(
            p["roles"].is_null() || p["roles"].is_object(),
            "Expected a role map"
        );
        if let Some(roles) = p["roles"].as_object() {
            for (role, route) in roles {
                if result["roles"][role].is_null() {
                    result["roles"][role] = route.clone();
                }
            }
        }
        if p["extends"].is_null() {
            break;
        }
        current = p["extends"].as_str().context("Invalid parent profile")?;
    }
    validate_profile(&result)
        .with_context(|| format!("Check routes and allowed providers for {name}"))?;
    routing::check(&result)?;
    Ok(result)
}

pub(super) fn configure(cfg: &mut V, q: &V, name: &str) -> Result<()> {
    let profile = &q["profile"];
    ensure!(profile.is_object(), "Missing profile");
    if q["create"] == true {
        ensure!(
            cfg["profiles"][name].is_null(),
            "Profile already exists. Choose another name."
        )
    }
    cfg["profiles"][name] = profile.clone();
    for key in cfg["profiles"].as_object().unwrap().keys() {
        let profile = resolve(cfg, key)?;
        if !profile["fallback"].is_null() {
            let alt = profile["fallback"]
                .as_str()
                .context("Expected fallback preset")?;
            ensure!(
                alt != key && cfg["profiles"][alt].is_object(),
                "Choose another configured fallback"
            );
        }
    }
    if q["default"] == true {
        cfg["default"] = json!(name)
    } else if q["default"] == false && cfg["default"] == name {
        cfg["default"] = V::Null
    }
    if let Some(project) = q["project"].as_str() {
        let key = project.to_lowercase();
        review::coordinate(&format!("{key}#1")).context("Expected owner/repo")?;
        let existing = &cfg["projects"][&key]["allowed"];
        let allowed = if !q["project_allowed"].is_null() {
            &q["project_allowed"]
        } else if existing.is_array() {
            existing
        } else {
            &profile["allowed"]
        };
        ensure!(
            allowed
                .as_array()
                .is_some_and(|a| !a.is_empty() && a.iter().all(|v| v == "codex" || v == "claude")),
            "Choose allowed project providers"
        );
        cfg["projects"][key] = json!({"default":name,"allowed":allowed});
    }
    Ok(())
}

pub(super) fn change_program(c: &Connection, cfg: &mut V, q: &V, name: &str) -> Result<()> {
    if q["action"] == "delete" {
        cfg["programs"]
            .as_object_mut()
            .context("Missing program library")?
            .remove(name)
            .context("Unknown program")?;
        c.execute("DELETE FROM program_history WHERE name=?", [name])?;
        return Ok(());
    }
    validate_program(q)?;
    let old = &cfg["programs"][name];
    if old.is_object() {
        ensure!(
            q["create"] != true,
            "Program already exists. Choose another name."
        );
        c.execute(
            "INSERT INTO program_history(name,body) VALUES(?,?)",
            params![name, old.to_string()],
        )?;
        c.execute("DELETE FROM program_history WHERE name=?1 AND rowid NOT IN (SELECT rowid FROM program_history WHERE name=?1 ORDER BY rowid DESC LIMIT 8)",[name])?;
    }
    let version = old["version"]
        .as_u64()
        .unwrap_or(u64::from(old.is_object()))
        + 1;
    cfg["programs"][name] = json!({"source":q["source"],"roles":q["roles"],"decisions":q["decisions"]==true,"version":version});
    if !q["manifest"].is_null() {
        cfg["programs"][name]["manifest"] = q["manifest"].clone();
    }
    Ok(())
}

pub(super) fn history(c: &Connection, name: &str) -> Result<V> {
    let cfg = settings(c)?;
    let mut versions = vec![cfg["programs"][name].clone()];
    ensure!(versions[0].is_object(), "Unknown program");
    let mut stmt =
        c.prepare("SELECT body FROM program_history WHERE name=? ORDER BY rowid DESC LIMIT 8")?;
    for row in stmt.query_map([name], |r| r.get::<_, String>(0))? {
        versions.push(serde_json::from_str(&row?)?);
    }
    Ok(json!({"name":name,"versions":versions,"revision":cfg["revision"]}))
}
