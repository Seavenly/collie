//! The catalog is the only place where preset names select behavior.
use super::*;

macro_rules! review_source {
    ($file:literal) => {
        concat!(
            "if (ctx.input.review) {\n",
            include_str!("../../../workflows/flock-review.js"),
            "\n}\n",
            include_str!($file)
        )
    };
}
pub(super) const MAX_SOURCE: usize = 32768;
const API: u64 = 2;
const NAMES: [&str; 6] = [
    "quick",
    "full",
    "research",
    "engineering",
    "feature",
    "epic",
];

pub(super) fn preset(name: &str) -> Option<V> {
    let mut writable = flock::FEATURE_ROLES.to_vec();
    writable.extend(["researcher", "verifier"]);
    let (source, roles, output, caps, minimum) = match name {
        "quick" => (
            review_source!("../../../workflows/quick.js"),
            json!(["reviewer", "auditor"]),
            "audit",
            json!(["review"]),
            json!({"reviewer":1,"auditor":1}),
        ),
        "full" => (
            review_source!("../../../workflows/full.js"),
            json!(ROLES),
            "assessment",
            json!(["review", "overlap"]),
            json!({"reviewer":5,"verifier":2,"explainer":2,"critic":1,"auditor":1}),
        ),
        "research" => (
            research::DEFINITION,
            json!(["planner", "researcher", "critic"]),
            "investigation",
            json!(["evidence", "budget", "sessions"]),
            json!(["plan", "investigate", "challenge", "synthesis"]),
        ),
        "engineering" => (
            include_str!("../../../workflows/engineering.js"),
            json!(["planner", "researcher", "critic"]),
            "investigation",
            json!(["evidence", "budget"]),
            json!(["investigate", "challenge", "synthesis"]),
        ),
        "feature" => (
            include_str!("../../../workflows/feature.js"),
            json!(writable),
            "change",
            json!(["workspace", "review"]),
            V::Null,
        ),
        "epic" => (
            include_str!("../../../workflows/epic.js"),
            json!(writable),
            "delivery",
            json!(["workspace", "review", "stories", "children"]),
            V::Null,
        ),
        _ => return None,
    };
    let mut def = json!({"source":source,"roles":roles,"decisions":false,"manifest":{"api":API,"output":output,"capabilities":caps}});
    if !minimum.is_null() {
        def["manifest"]["minimum"] = minimum;
    }
    Some(def)
}

pub(super) fn contract() -> V {
    json!({"version":API,"sourceBytes":MAX_SOURCE,"ordinaryRoles":ROLES,
    "outputs":{
      "json":{"methods":["agent","parallel","phase","artifact","decision"],"optional":{"overlap":["overlap","join"]}},
      "audit":{"methods":["agent","parallel","phase","artifact"],"preview":"preview"},
      "assessment":{"methods":["agent","parallel","phase","artifact","overlap","join"],"preview":"preview"},
      "investigation":{"synthesisFormats":["edition"],"inputBytes":131072,"methods":["agents","phase","artifact"],"optional":{"budget":["budget"],"evidence":["evidence","observe"],"sessions":["keepLead"]}},
      "change":{"preview":"feature_preview","steps":["interview","plan","build","assess","audit","report","propose"]},
      "delivery":{"preview":"epic_preview","steps":["prioritize","research","delegate","delivery"],"child":"change"}
    }})
}

pub(super) fn catalog() -> V {
    NAMES
        .into_iter()
        .map(|name| (name.to_owned(), preset(name).unwrap()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}
pub(super) fn bundled_source(source: &str) -> bool {
    [
        include_str!("../../../workflows/quick.js"),
        include_str!("../../../workflows/full.js"),
        include_str!("../../../workflows/flock-review.js"),
    ]
    .contains(&source)
        || NAMES.iter().any(|n| preset(n).unwrap()["source"] == source)
}

pub(super) fn resolve(config: &V, name: &str, q: &V) -> Result<V> {
    let def = if name == "adhoc" {
        let roles = if q["declaredRoles"].is_array() {
            &q["declaredRoles"]
        } else {
            &q["roles"]
        };
        json!({"source":q["source"],"roles":roles,"manifest":q["manifest"],"decisions":q["decisions"]==true})
    } else if config["programs"][name].is_object() {
        config["programs"][name].clone()
    } else {
        preset(name).context("Unknown workflow")?
    };
    validate_program(&def)?;
    Ok(def)
}

pub(super) fn digest(run: &V) -> Result<String> {
    let source = definition(run["source"].as_str().context("Missing source")?);
    Ok(if run["manifest"].is_null() {
        source
    } else {
        hash(&json!([source, run["manifest"], run["declaredRoles"]]))
    })
}

pub(super) fn capability(run: &V, key: &str) -> bool {
    run["manifest"]["capabilities"]
        .as_array()
        .is_some_and(|caps| caps.iter().any(|c| c == key))
}

pub(super) fn validate(def: &V) -> Result<()> {
    let m = &def["manifest"];
    ensure!(
        m["api"] == API
            && m.as_object().is_some_and(|o| o
                .keys()
                .all(|k| matches!(k.as_str(), "api" | "output" | "capabilities" | "minimum"))),
        "Unknown Trail manifest or API version"
    );
    let caps = m["capabilities"]
        .as_array()
        .context("Declare capabilities")?;
    let roles = def["roles"].as_array().context("Declare roles")?;
    ensure!(
        roles.len() <= 8 && caps.len() <= 4,
        "Too many roles or capabilities"
    );
    for list in [roles, caps] {
        ensure!(
            list.iter()
                .enumerate()
                .all(|(i, v)| v.is_string() && !list[..i].contains(v)),
            "Expected unique names"
        );
    }
    let output = m["output"].as_str().context("Declare output")?;
    if output == "json" {
        ensure!(
            caps.iter().all(|c| c == "overlap") && m["minimum"].is_null(),
            "Unsupported JSON capability"
        );
        return Ok(());
    }
    let template = NAMES
        .iter()
        .filter_map(|n| preset(n))
        .find(|v| v["manifest"]["output"] == output)
        .context("Unsupported Trail output")?;
    let required = &template["manifest"]["capabilities"];
    ensure!(
        (output == "investigation" || caps.len() == required.as_array().unwrap().len())
            && caps
                .iter()
                .all(|c| required.as_array().unwrap().contains(c)),
        "Invalid capabilities for {output}"
    );
    ensure!(
        roles.len() == template["roles"].as_array().unwrap().len()
            && roles
                .iter()
                .all(|r| template["roles"].as_array().unwrap().contains(r))
            && def["decisions"] != true,
        "Invalid roles or decisions for {output}"
    );
    if matches!(output, "audit" | "assessment") {
        ensure!(
            m["minimum"]
                .as_object()
                .is_some_and(|o| o.len() == roles.len()
                    && roles.iter().all(|r| m["minimum"][r.as_str().unwrap()]
                        .as_u64()
                        .is_some_and(|n| (1..=100).contains(&n)))),
            "Declare a minimum call count for each role"
        );
    } else if output == "investigation" {
        if let Some(minimum) = m.get("minimum") {
            ensure!(
                minimum.as_array().is_some_and(|a| a.len() <= 32
                    && a.iter().all(|x| template["manifest"]["minimum"]
                        .as_array()
                        .unwrap()
                        .contains(x))),
                "Invalid investigation minimum"
            );
        }
    } else {
        ensure!(m["minimum"].is_null(), "Unexpected minimum");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_catalog_round_trips_without_authority_by_name() -> Result<()> {
        let api = contract();
        for (name, def) in catalog().as_object().unwrap() {
            let output = def["manifest"]["output"].as_str().unwrap();
            ensure!(
                api["outputs"][output].is_object(),
                "Missing {output} reference"
            );
            ensure!(
                bundled_source(def["source"].as_str().unwrap()),
                "Missing bundle"
            );
            let cfg = json!({"programs":{"another":def}});
            for (program, request) in [
                (name.as_str(), &V::Null),
                ("another", &V::Null),
                ("adhoc", def),
            ] {
                assert_eq!(resolve(&cfg, program, request)?, *def);
            }
        }
        Ok(())
    }

    #[test]
    fn capability_changes_invalidate_identity_without_changing_source() -> Result<()> {
        let mut def = preset("research").unwrap();
        def["declaredRoles"] = def["roles"].clone();
        let before = digest(&def)?;
        def["manifest"]["capabilities"] = json!(["budget"]);
        validate_program(&def)?;
        assert!(!capability(&def, "sessions"));
        assert_ne!(before, digest(&def)?);
        def["manifest"]["capabilities"] = json!(["budget", "workspace"]);
        assert!(validate_program(&def).is_err());
        Ok(())
    }
}
