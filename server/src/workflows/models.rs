//! `FAMILY-latest` model names follow each provider's newest release, so a
//! profile need not be edited when a model ships. Preview resolves every such
//! name once into a table that is sealed into the approval. Workers, retries
//! and Epic children use that table, never a fresh lookup, so one approved run
//! keeps one model even if a newer one appears while it is active.
use super::*;

/// Claude Code resolves its own aliases to the newest model it offers.
const CLAUDE: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];
const SUFFIX: &str = "-latest";

fn family(model: &str) -> Option<&str> {
    model.strip_suffix(SUFFIX).filter(|f| !f.is_empty())
}

/// Static checks at save time. Codex families are confirmed at preview,
/// because the catalog depends on the installed CLI and account.
pub(super) fn check(provider: &str, model: &str) -> Result<()> {
    let Some(name) = family(model) else {
        return Ok(());
    };
    if provider == "claude" {
        ensure!(
            CLAUDE.contains(&name),
            "Claude supports {} with -latest",
            CLAUDE.join(", ")
        );
    } else {
        ensure!(
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !name.starts_with('-'),
            "Name a Codex model family such as astra-latest"
        );
    }
    Ok(())
}

/// Parses `gpt-6.3-astra` as version [6, 3] in family `astra`.
fn version(slug: &str) -> Option<(Vec<u64>, &str)> {
    let (number, name) = slug.strip_prefix("gpt-")?.split_once('-')?;
    let parts = number
        .split('.')
        .map(|n| n.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    Some((parts, name))
}

/// The newest listed Codex model in a family that supports the effort.
fn newest(catalog: &V, name: &str, effort: &str) -> Result<String> {
    let listed = catalog["models"]
        .as_array()
        .context("Unreadable Codex model catalog")?
        .iter()
        .filter(|m| m["visibility"] == "list");
    let mut best: Option<(Vec<u64>, &V)> = None;
    let mut families = std::collections::BTreeSet::new();
    for model in listed {
        let Some((v, f)) = model["slug"].as_str().and_then(version) else {
            continue;
        };
        families.insert(f);
        if f == name && best.as_ref().is_none_or(|(b, _)| v > *b) {
            best = Some((v, model));
        }
    }
    let (_, model) = best.with_context(|| {
        format!(
            "No listed Codex model matches {name}{SUFFIX}. Available families: {}",
            families.into_iter().collect::<Vec<_>>().join(", ")
        )
    })?;
    let slug = model["slug"].as_str().unwrap_or_default();
    if let Some(levels) = model["supported_reasoning_levels"].as_array() {
        ensure!(
            levels.iter().any(|l| l["effort"] == effort),
            "{slug} does not support {effort} effort"
        );
    }
    ensure!(valid(slug), "Unsupported Codex model name {slug}");
    Ok(slug.to_owned())
}

/// Reads the catalog the installed Codex CLI would offer. `debug models`
/// accepts no `--ignore-user-config`, so a custom user provider could list
/// models a worker cannot reach. The worker then fails visibly.
pub(super) fn codex_catalog() -> Result<V> {
    let exe = host::executable("codex").context("codex is unavailable on this host")?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["debug", "models"]).env_clear();
    for key in [
        "HOME",
        "PATH",
        "LANG",
        "CODEX_HOME",
        "XDG_CONFIG_HOME",
        "TMPDIR",
    ] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    let out = cmd
        .output()
        .context("Cannot read the Codex model catalog")?;
    ensure!(out.status.success(), "Codex could not list its models");
    serde_json::from_slice(&out.stdout).context("Unreadable Codex model catalog")
}

/// Every route a run can use: roles plus numbered phase overrides.
fn routes(profile: &V) -> Vec<V> {
    let roles = profile["roles"].as_object().into_iter().flatten();
    let mut all: Vec<V> = roles.clone().map(|(_, r)| r.clone()).collect();
    for phase in profile["phases"].as_object().into_iter().flatten() {
        for (role, change) in phase.1.as_object().into_iter().flatten() {
            let mut route = profile["roles"][role].clone();
            if !route.is_object() {
                continue;
            }
            for (k, v) in change.as_object().into_iter().flatten() {
                route[k] = v.clone();
            }
            all.push(route);
        }
    }
    all
}

/// Resolves each `FAMILY-latest` name a profile uses, keyed by provider,
/// name and effort. The Codex catalog is read at most once.
pub(super) fn table(profile: &V, catalog: impl FnOnce() -> Result<V>) -> Result<V> {
    let mut table = json!({});
    let mut catalog = Some(catalog);
    let mut codex = V::Null;
    for route in routes(profile) {
        let provider = route["provider"].as_str().unwrap_or_default();
        let model = route["model"].as_str().unwrap_or_default();
        let effort = route["effort"].as_str().unwrap_or_default();
        let Some(name) = family(model) else { continue };
        check(provider, model)?;
        let key = format!("{provider}/{model}/{effort}");
        if table[&key].is_string() {
            continue;
        }
        table[&key] = json!(if provider == "claude" {
            name.to_owned()
        } else {
            if let Some(read) = catalog.take() {
                codex = read()?;
            }
            newest(&codex, name, effort)?
        });
    }
    Ok(table)
}

/// The model to launch for a route, from the table sealed at preview.
pub(super) fn concrete(table: &V, route: &V) -> Result<V> {
    let model = route["model"].as_str().context("Missing model")?;
    if family(model).is_none() {
        return Ok(route.clone());
    }
    let key = format!(
        "{}/{model}/{}",
        route["provider"].as_str().unwrap_or_default(),
        route["effort"].as_str().unwrap_or_default()
    );
    let resolved = table[&key]
        .as_str()
        .with_context(|| format!("{model} was not resolved at approval. Preview again."))?;
    let mut route = route.clone();
    route["requested"] = json!(model);
    route["model"] = json!(resolved);
    Ok(route)
}

/// The model Claude Code actually billed, so an alias run records a version.
pub(super) fn reported(response: &V) -> Option<String> {
    response["modelUsage"]
        .as_object()?
        .iter()
        .max_by_key(|(_, u)| u["outputTokens"].as_u64().unwrap_or_default())
        .map(|(name, _)| name.clone())
        .filter(|name| valid(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> V {
        let levels = json!([{"effort":"low"},{"effort":"high"}]);
        json!({"models":[
            {"slug":"gpt-6.2-astra","visibility":"list","supported_reasoning_levels":levels},
            {"slug":"gpt-6.3-astra","visibility":"list","supported_reasoning_levels":levels},
            {"slug":"gpt-6-astra","visibility":"list","supported_reasoning_levels":levels},
            {"slug":"gpt-7-astra","visibility":"hide","supported_reasoning_levels":levels},
            {"slug":"gpt-6.10-sol","visibility":"list","supported_reasoning_levels":[{"effort":"low"}]},
            {"slug":"gpt-6.9-sol","visibility":"list"},
            {"slug":"codex-auto-review","visibility":"list"},
            {"slug":"gpt-6.1-astra-mini","visibility":"list"}
        ]})
    }

    fn profile(models: &[(&str, &str, &str)]) -> V {
        let mut roles = json!({});
        for (role, provider, model) in models {
            roles[*role] = json!({"provider":provider,"model":model,"effort":"high"});
        }
        json!({"roles":roles})
    }

    #[test]
    fn newest_listed_version_wins_by_number_not_text() -> Result<()> {
        assert_eq!(newest(&catalog(), "astra", "high")?, "gpt-6.3-astra");
        assert_eq!(
            newest(&catalog(), "astra-mini", "high")?,
            "gpt-6.1-astra-mini"
        );
        assert_eq!(newest(&catalog(), "sol", "low")?, "gpt-6.10-sol");
        Ok(())
    }

    #[test]
    fn missing_family_or_effort_fails_with_the_choices() {
        let e = newest(&catalog(), "terra", "high").unwrap_err().to_string();
        assert!(
            e.contains("terra-latest") && e.contains("astra, astra-mini, sol"),
            "{e}"
        );
        let e = newest(&catalog(), "sol", "high").unwrap_err().to_string();
        assert_eq!(e, "gpt-6.10-sol does not support high effort");
    }

    #[test]
    fn claude_families_use_cli_aliases_and_codex_reads_the_catalog_once() -> Result<()> {
        let p = profile(&[
            ("reviewer", "claude", "opus-latest"),
            ("builder", "claude", "fable-latest"),
            ("auditor", "codex", "astra-latest"),
            ("critic", "codex", "astra-latest"),
            ("verifier", "codex", "gpt-6.2-astra"),
        ]);
        let mut reads = 0;
        let t = table(&p, || {
            reads += 1;
            Ok(catalog())
        })?;
        assert_eq!(reads, 1);
        assert_eq!(
            t,
            json!({"claude/opus-latest/high":"opus","claude/fable-latest/high":"fable",
                "codex/astra-latest/high":"gpt-6.3-astra"})
        );
        let route = concrete(&t, &p["roles"]["auditor"])?;
        assert_eq!(route["model"], "gpt-6.3-astra");
        assert_eq!(route["requested"], "astra-latest");
        assert_eq!(
            concrete(&t, &p["roles"]["verifier"])?,
            p["roles"]["verifier"]
        );
        Ok(())
    }

    #[test]
    fn claude_only_profiles_never_read_the_codex_catalog() -> Result<()> {
        let p = profile(&[("reviewer", "claude", "sonnet-latest")]);
        table(&p, || bail!("catalog read"))?;
        Ok(())
    }

    #[test]
    fn phase_overrides_are_resolved_with_their_own_effort() -> Result<()> {
        let mut p = profile(&[("auditor", "codex", "gpt-6.2-astra")]);
        p["phases"] = json!({"2":{"auditor":{"model":"sol-latest","effort":"low"}}});
        let t = table(&p, || Ok(catalog()))?;
        assert_eq!(t, json!({"codex/sol-latest/low":"gpt-6.10-sol"}));
        Ok(())
    }

    #[test]
    fn unresolved_names_and_unknown_families_are_refused() {
        let route = json!({"provider":"codex","model":"astra-latest","effort":"high"});
        let e = concrete(&json!({}), &route).unwrap_err().to_string();
        assert_eq!(
            e,
            "astra-latest was not resolved at approval. Preview again."
        );
        assert!(check("claude", "opal-latest").is_err());
        assert!(
            check("codex", "-latest").is_ok(),
            "an empty family is a literal name"
        );
        assert!(check("codex", "Astra-latest").is_err());
        assert!(check("claude", "opus").is_ok());
    }

    /// Run with `--ignored` on a host with a logged-in Codex CLI.
    #[test]
    #[ignore]
    fn installed_codex_lists_a_newest_astra() -> Result<()> {
        let slug = newest(&codex_catalog()?, "astra", "high")?;
        assert!(slug.starts_with("gpt-") && slug.ends_with("-astra"), "{slug}");
        println!("astra-latest resolves to {slug}");
        Ok(())
    }

    #[test]
    fn reported_model_is_the_one_with_most_output() {
        let r = json!({"modelUsage":{"claude-haiku-5-5":{"outputTokens":12},
            "claude-opus-5-5":{"outputTokens":900}}});
        assert_eq!(reported(&r).as_deref(), Some("claude-opus-5-5"));
        assert_eq!(reported(&json!({})), None);
    }
}
