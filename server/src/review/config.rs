//! Validate review settings as a unit. Invalid filters must never silently
//! turn a bot review into an approval.
use crate::{commands::coordinate, host};
use anyhow::{Context, Result, ensure};
use caseless::Caseless;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{ErrorKind, Read},
    os::unix::fs::OpenOptionsExt,
};

pub struct Gate {
    pub repositories: Vec<String>,
    pub review: Vec<String>,
    pub approval: Vec<String>,
    pub other: Vec<String>,
    pub minutes: i64,
}

pub struct Settings {
    pub teams: Vec<String>,
    pub gate: Option<Gate>,
    pub hours: Option<(i8, i8)>,
    pub days: Vec<i64>,
    pub repositories: Vec<String>,
    pub feed_key: String,
    pub ignored: HashSet<String>,
}

pub fn load() -> Result<Settings> {
    let root = host::variable("XDG_CONFIG_HOME").unwrap_or(host::home()?.join(".config"));
    let folder = if root.join("collie").exists() {
        "collie"
    } else {
        "rune-rex"
    };
    let file = root.join(folder).join("review.json");
    let config = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(file)
    {
        Ok(file) => {
            ensure!(
                file.metadata()?.is_file(),
                "Expected a review configuration file."
            );
            let mut raw = String::new();
            file.take(262145).read_to_string(&mut raw)?;
            ensure!(
                raw.chars().count() <= 65536,
                "Review configuration exceeds 64 KiB."
            );
            serde_json::from_str(&raw)?
        }
        Err(e) if e.kind() == ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.into()),
    };
    parse(&config)
}

fn list<'a>(data: &'a Value, name: &str) -> Option<&'a [Value]> {
    data.get(name)
        .map_or(Some(&[][..]), |v| v.as_array().map(Vec::as_slice))
}

fn parse(data: &Value) -> Result<Settings> {
    ensure!(
        data.is_object(),
        "Review configuration must be a JSON object."
    );
    let mut repos = HashSet::new();
    for (key, message) in [
        (
            "repositories",
            "Configure up to 30 repositories as owner/repository.",
        ),
        (
            "teams",
            "Configure up to 30 review teams as organization/team.",
        ),
    ] {
        let names = list(data, key)
            .filter(|names| names.len() <= 30)
            .context(message)?;
        for name in names {
            let name = name.as_str().context(message)?;
            ensure!(
                !name.starts_with("https://") && coordinate(&format!("{name}#1")).is_some(),
                message
            );
            if key == "repositories" {
                repos.insert(name.to_ascii_lowercase());
            }
        }
    }
    const LOGIN: &str = "Configure up to 100 ignored GitHub logins.";
    let mut ignored = HashSet::from(["github-actions".to_owned()]);
    for login in list(data, "ignored_authors")
        .filter(|v| v.len() <= 100)
        .context(LOGIN)?
    {
        let name = login.as_str().context(LOGIN)?.to_ascii_lowercase();
        let name = name.strip_suffix("[bot]").unwrap_or(&name);
        ensure!(
            (1..=100).contains(&name.len())
                && name.as_bytes()[0].is_ascii_alphanumeric()
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            LOGIN
        );
        ignored.insert(name.into());
    }
    let mut days = vec![1, 2, 3, 4, 5];
    let mut workday = Some((8, 17));
    let hours = &data["working_hours"];
    if data.get("working_hours").is_some_and(Value::is_null) {
        workday = None;
    } else if !hours.is_null() {
        ensure!(
            hours.is_object(),
            "working_hours must be a JSON object or null."
        );
        if let Some(values) = hours.get("days") {
            days = serde_json::from_value::<Vec<i64>>(values.clone())
                .ok()
                .filter(|v| (1..=7).contains(&v.len()) && v.iter().all(|n| (1..=7).contains(n)))
                .context("working_hours.days uses ISO weekdays from 1 (Mon) to 7 (Sun).")?;
            days.sort_unstable();
            days.dedup();
        }
        let first = hours.get("first").map_or(Some(8), Value::as_i64);
        let last = hours.get("last").map_or(Some(17), Value::as_i64);
        ensure!(
            matches!((first,last),(Some(a),Some(b)) if a>=0 && a<=b && b<=23),
            "Set working_hours.first and last to ordered hours from 0 to 23."
        );
        workday = Some((first.unwrap() as i8, last.unwrap() as i8));
    }
    let gate = &data["bot_gate"];
    if !gate.is_null() {
        ensure!(gate.is_object(), "bot_gate must be a JSON object.");
        ensure!(
            list(gate, "repositories").is_some_and(|v| (1..=30).contains(&v.len())
                && v.iter().all(|s| s
                    .as_str()
                    .is_some_and(|s| repos.contains(&s.to_ascii_lowercase())))),
            "bot_gate.repositories must be listed under repositories."
        );
        let mut any = false;
        for key in ["review_labels", "approval_labels", "other_labels"] {
            let values = list(gate, key)
                .filter(|v| {
                    v.len() <= 12
                        && v.iter().all(|s| {
                            s.as_str().is_some_and(|s| {
                                (1..=80).contains(&s.trim().chars().count())
                                    && !s.chars().any(|c| c.is_ascii_control())
                            })
                        })
                })
                .with_context(|| {
                    format!("bot_gate.{key} accepts up to 12 non-empty GitHub labels.")
                })?;
            any |= !values.is_empty();
        }
        ensure!(any, "Configure at least one label under bot_gate.");
        ensure!(
            gate.get("timeout_minutes")
                .is_none_or(|v| v.as_u64().is_some_and(|n| n <= 10080)),
            "bot_gate.timeout_minutes must be between 0 and 10080."
        );
    }
    let repositories = unique(data, "repositories");
    let teams = unique(data, "teams");
    let mut authors: Vec<_> = ignored.iter().cloned().collect();
    authors.sort();
    // Match the persisted feed identity, including field order, spaces and
    // Unicode escaping used by the previous host.
    let mut parts = vec![array(&repositories)?, array(&teams)?, array(&authors)?];
    if !gate.is_null() {
        let mut fields = vec![];
        for key in [
            "repositories",
            "review_labels",
            "approval_labels",
            "other_labels",
        ] {
            fields.push(format!(r#""{key}": {}"#, array(&unique(gate, key))?));
        }
        fields.push(format!(
            r#""timeout_minutes": {}"#,
            gate["timeout_minutes"].as_u64().unwrap_or(30)
        ));
        parts.push(format!("{{{}}}", fields.join(", ")));
    }
    let encoded = host::ascii_json(&format!("[{}]", parts.join(", ")))?;
    let feed_key = format!("{:x}", Sha256::digest(encoded.as_bytes()));
    Ok(Settings {
        teams,
        hours: workday,
        gate: (!gate.is_null()).then(|| Gate {
            repositories: unique(gate, "repositories"),
            review: unique(gate, "review_labels"),
            approval: unique(gate, "approval_labels"),
            other: unique(gate, "other_labels"),
            minutes: gate["timeout_minutes"].as_i64().unwrap_or(30),
        }),
        days,
        ignored,
        repositories,
        feed_key,
    })
}

fn unique(data: &Value, key: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    list(data, key)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .map(|s| s.trim().chars().default_case_fold().collect::<String>())
        .filter(|s| seen.insert(s.clone()))
        .collect()
}

fn array(items: &[String]) -> Result<String> {
    let values = items
        .iter()
        .map(serde_json::to_string)
        .collect::<serde_json::Result<Vec<_>>>()?;
    Ok(format!("[{}]", values.join(", ")))
}
