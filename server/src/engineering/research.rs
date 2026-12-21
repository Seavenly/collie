use super::{LIMITS, MEDIA, TIMEOUT, TOPICS, links, open, publish};
use crate::{host, notes, provider, rex};
use anyhow::{Context, Result, ensure};
use jiff::{Timestamp, Zoned, civil::Date, tz::TimeZone};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};
use tokio::{process::Command, task::spawn_blocking};

const SETTINGS: &str = "Check engineering.json settings.";
const SEARCH: &str = "No verifiable search results. Check web search on Collie Server.";
const FAILED: &str =
    "Research failed. Check Codex login, model access and search on Collie Server.";
const EXPIRED: &str = "Research took longer than 15 minutes. Generate again when ready.";
static VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-preview\.[0-9]+)?$").unwrap());
static PIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^revision=([a-f0-9]{40})$").unwrap());

// Never publish raw stderr, paths, provider output or configuration values.
pub(super) fn message(error: &anyhow::Error) -> &'static str {
    [SETTINGS, SEARCH, EXPIRED, publish::INVALID]
        .into_iter()
        .find(|s| error.to_string() == *s)
        .unwrap_or(FAILED)
}

pub(super) struct Edition {
    pub result: Value,
    pub links: HashSet<String>,
    pub since: Date,
}

fn settings() -> Result<Value> {
    let path = notes::config_directory()?.join("engineering.json");
    if !path.try_exists()? {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_str(&notes::read(&path, 1024 * 1024)?)?;
    ensure!(
        value.is_object()
            && ["model", "interests", "sources"]
                .iter()
                .all(|k| value.get(k).is_none_or(Value::is_string)),
        SETTINGS
    );
    Ok(value)
}

pub(super) fn checkout() -> Option<PathBuf> {
    let options = settings().ok()?;
    let path = Path::new(options["collie_checkout"].as_str()?);
    let path = if let Ok(suffix) = path.strip_prefix("~") {
        host::home().ok()?.join(suffix)
    } else {
        path.to_owned()
    };
    (path.is_absolute()
        && path.join("src/client.rs").is_file()
        && path.join("android/AndroidManifest.xml").is_file())
    .then_some(path)
}

fn schema(fields: Value) -> Value {
    let required = fields.as_object().unwrap().keys().collect::<Vec<_>>();
    json!({"type":"object","additionalProperties":false,"required":required,"properties":fields})
}

fn output() -> Value {
    let string = json!({"type":"string"});
    let mut fields = json!({});
    for (field, _) in LIMITS {
        if field != "idea" {
            fields[field] = string.clone();
        }
    }
    fields["topic"] = json!({"type":"string","enum":TOPICS});
    fields["medium"] = json!({"type":"string","enum":MEDIA});
    let suggestion = schema(
        json!({"area":{"type":"string","enum":["Collie","Workflow"]},"action":string,"benefit":string,"check":string,"events":{"type":"array","items":string}}),
    );
    schema(
        json!({"theme":string,"intro":string,"pick_event":string,"pick_reason":string,"stories":{"type":"array","items":schema(fields)},"recommendations":{"type":"array","items":suggestion}}),
    )
}

struct Input {
    prompt: String,
    since: Date,
    model: String,
}

fn prepare(root: &Path, version: &str) -> Result<Input> {
    let options = settings().context(SETTINGS)?;
    let model = options["model"].as_str().unwrap_or_default().to_owned();
    let interests = options["interests"].as_str().unwrap_or_default();
    let sources = options["sources"].as_str().unwrap_or_default();
    let script = checkout()
        .and_then(|dir| notes::read(&dir.join("scripts/bootstrap.sh"), 1024 * 1024).ok())
        .unwrap_or_default();
    let pin = PIN
        .captures(&script)
        .and_then(|c| c.get(1))
        .map_or("unknown", |m| m.as_str());
    let db = open(root)?;
    let mut history = Vec::new();
    let mut preferences = json!({});
    for topic in TOPICS {
        preferences[topic] = 0.into();
    }
    let mut query =
        db.prepare("SELECT event,data FROM engineering_stories ORDER BY id DESC LIMIT 180")?;
    for row in query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (event, data) = row?;
        let story: Value = serde_json::from_str(&data)?;
        let idea = if history.len() < 30 {
            story["idea"].as_str().unwrap_or_default()
        } else {
            ""
        };
        history.push(json!([event, story["title"], story["topic"], idea]));
    }
    let mut votes=db.prepare("SELECT json_extract(data,'$.topic'),sum(rating) FROM engineering_stories WHERE rating!=0 GROUP BY 1")?;
    for row in votes.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        let (topic, value) = row?;
        if TOPICS.contains(&topic.as_str()) {
            preferences[topic] = value.into();
        }
    }
    let previous: Option<i64> =
        db.query_row("SELECT max(created) FROM engineering_editions", [], |r| {
            r.get(0)
        })?;
    let today = Zoned::now().date();
    let since = match previous {
        Some(created) => Timestamp::from_second(created)?
            .to_zoned(TimeZone::system())
            .date()
            .max(today.checked_sub(jiff::Span::new().days(30))?),
        None => today.checked_sub(jiff::Span::new().days(7))?,
    };
    let history = Value::Array(history);
    let story_limits = LIMITS
        .into_iter()
        .filter(|(k, _)| *k != "idea")
        .map(|(k, v)| (k.to_owned(), Value::from(v)))
        .collect::<Value>();
    let prompt = format!(
        include_str!("prompt.txt"),
        today = today,
        since = since,
        version = version,
        pin = pin,
        sources = sources,
        interests = interests,
        preferences = preferences,
        history = history,
        story_limits = story_limits
    );
    Ok(Input {
        prompt,
        since,
        model,
    })
}

fn evidence(bytes: &[u8]) -> Result<HashSet<String>> {
    let mut links = HashSet::new();
    for line in bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let event: Value = serde_json::from_slice(line)?;
        let item = &event["item"];
        if event["type"] != "item.completed" || item["type"] != "web_search" {
            continue;
        }
        for hit in item["results"].as_array().into_iter().flatten() {
            if let Some(url) = hit["url"].as_str().and_then(links::canonical) {
                links.insert(url);
            }
        }
    }
    ensure!(!links.is_empty(), SEARCH);
    Ok(links)
}

pub(super) async fn generate(root: Arc<PathBuf>) -> Result<Edition> {
    let rex = rex::call("server.version", json!({}))
        .await
        .unwrap_or_default();
    let version = rex["rex_version"]
        .as_str()
        .filter(|s| VERSION.is_match(s))
        .unwrap_or("unknown")
        .to_owned();
    let Input {
        prompt,
        since,
        model,
    } = spawn_blocking(move || prepare(&root, &version)).await??;
    let folder = tempfile::tempdir()?;
    let schema = folder.path().join("schema.json");
    let answer = folder.path().join("edition.json");
    tokio::fs::write(&schema, output().to_string()).await?;
    let mut cmd = Command::new(host::executable("codex").context(FAILED)?);
    cmd.current_dir(folder.path())
        .args([
            "--search",
            "exec",
            "--disable",
            "shell_tool",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--json",
            "--output-schema",
        ])
        .arg(schema)
        .arg("--output-last-message")
        .arg(&answer);
    if !model.is_empty() {
        cmd.arg("--model").arg(model);
    }
    cmd.arg("-");
    let bytes = provider::exchange(
        cmd,
        Some(prompt.as_bytes()),
        32 * 1024 * 1024,
        TIMEOUT as u64,
        |code| code == Some(0),
    )
    .await
    .map_err(|err| {
        if err.is::<tokio::time::error::Elapsed>() {
            anyhow::anyhow!(EXPIRED)
        } else {
            err
        }
    })?;
    spawn_blocking(move || {
        let links = evidence(&bytes)?;
        let result = serde_json::from_str(&notes::read(&answer, 2 * 1024 * 1024)?)?;
        drop(folder);
        Ok(Edition {
            result,
            links,
            since,
        })
    })
    .await?
}
