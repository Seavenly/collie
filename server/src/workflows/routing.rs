//! Select an alternate before approval only. A provider failure never implies
//! permission to send the same data to another provider.
use super::*;

pub(super) fn quota(c: &Connection) -> Result<V> {
    let mut v = json!({});
    let at = now();
    let mut stmt =
        c.prepare("SELECT provider,body FROM workflow_quota WHERE checked BETWEEN ? AND ?")?;
    for row in stmt.query_map([at - 300, at], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (provider, raw) = row?;
        let windows: V = serde_json::from_str(&raw)?;
        v[provider] = json!(
            windows
                .as_array()
                .into_iter()
                .flatten()
                .filter(|w| w["resets_at"].as_i64().is_some_and(|t| t > at))
                .collect::<Vec<_>>()
        );
    }
    Ok(v)
}
pub(super) fn exhausted(cfg: &V, route: &V) -> bool {
    cfg["quota"][route["provider"].as_str().unwrap_or("")]
        .as_array()
        .into_iter()
        .flatten()
        // Scope comes from the provider adapter. A translated label, an
        // unclassified older reading or a model bucket cannot switch providers.
        .any(|w| w["used"].as_f64() == Some(100.0) && w["account_wide"] == true)
}
pub(super) fn check(p: &V) -> Result<()> {
    if p["phases"].is_null() {
        return Ok(());
    }
    for (key, v) in p["phases"]
        .as_object()
        .context("Expected phase overrides")?
    {
        let n = key.parse::<u32>()?;
        ensure!(
            (1..=80).contains(&n) && n.to_string() == *key,
            "Invalid phase"
        );
        for (role, change) in v.as_object().context("Expected phase roles")? {
            let mut route = p["roles"][role].clone();
            ensure!(route.is_object(), "Missing role for override");
            for (field, value) in change.as_object().context("Expected phase route")? {
                ensure!(
                    matches!(field.as_str(), "model" | "effort"),
                    "Only model and effort can change by phase"
                );
                route[field] = value.clone();
            }
            let mut test = p.clone();
            test["roles"][role] = route;
            validate_profile(&test)?;
        }
    }
    Ok(())
}
/// The route a step launches, with `FAMILY-latest` resolved from the run's
/// approved table.
pub(super) fn effective(run: &V, batch: &V, role: &str) -> Result<V> {
    let mut route = run["routes"][role].clone();
    if run["switched"][role].is_null() {
        for (k, v) in run["phases"][batch.to_string()][role]
            .as_object()
            .into_iter()
            .flatten()
        {
            route[k] = v.clone();
        }
    }
    models::concrete(&run["models"], &route)
}
pub(crate) fn record_quota(root: &Path, accounts: &[(&str, V)]) -> Result<()> {
    if !root.join("workflows.sqlite3").is_file() {
        return Ok(());
    }
    let mut c = db(root)?;
    let tx = c.transaction()?;
    tx.execute("DELETE FROM workflow_quota", [])?;
    for (provider, account) in accounts {
        let windows = account["windows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|w| w["amounts"].is_null())
            .map(|w| json!({"label":w["label"],"used":w["used"],"resets_at":w["resets_at"],"account_wide":w["account_wide"]==true}))
            .collect::<Vec<_>>();
        tx.execute(
            "INSERT INTO workflow_quota VALUES(?,?,?)",
            params![
                provider,
                account["captured_at"].as_i64().unwrap_or_else(now),
                json!(windows).to_string()
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expired_and_unrelated_windows_cannot_switch_a_route() -> Result<()> {
        let dir = tempfile::tempdir()?;
        initialize(dir.path())?;
        let route = json!({"provider":"codex"});
        let c = db(dir.path())?;
        let at = now();
        for (label, scope, captured, reset, expected) in [
            ("5h", Some(true), at, at + 600, true),
            ("Shared window", Some(true), at, at + 600, true),
            ("5h", Some(true), at - 301, at + 600, false),
            ("5h", Some(true), at + 60, at + 600, false),
            ("5h", Some(true), at, at - 1, false),
            ("Other · 5h", Some(false), at, at + 600, false),
            ("Sonnet", Some(false), at, at + 600, false),
            ("5h", None, at, at + 600, false),
        ] {
            record_quota(
                dir.path(),
                &[(
                    "codex",
                    json!({"captured_at":captured,"windows":[{"label":label,"account_wide":scope,"used":100,"resets_at":reset}]}),
                )],
            )?;
            assert_eq!(exhausted(&json!({"quota":quota(&c)?}), &route), expected);
        }
        Ok(())
    }
}
