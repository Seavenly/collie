use super::{LIMITS, MEDIA, Sources, TIMEOUT, TOPICS, links, open, publish};
use crate::{host, notes, rex, workflows};
use anyhow::{Context, Result, ensure};
use jiff::{Timestamp, Zoned, civil::Date, tz::TimeZone};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::LazyLock,
};

const SETTINGS: &str = "Check engineering.json settings.";
const SEARCH: &str = "No verifiable search results. Check web search on Collie Server.";
const FAILED: &str =
    "Research failed. Check Codex login, model access and search on Collie Server.";
pub(super) const CANCELLED: &str =
    "Engineering research cancelled. Your last edition is unchanged.";
const EXPIRED: &str = "Research took longer than 15 minutes. Generate again when ready.";
static VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-preview\.[0-9]+)?$").unwrap());
static PIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^revision=([a-f0-9]{40})$").unwrap());

// Never publish raw stderr, paths, provider output or configuration values.
pub(super) fn message(error: &anyhow::Error) -> &'static str {
    [SETTINGS, SEARCH, EXPIRED, CANCELLED, publish::INVALID]
        .into_iter()
        .find(|s| error.to_string() == *s)
        .unwrap_or(FAILED)
}

pub(super) struct Edition {
    pub result: Value,
    pub links: HashSet<String>,
    pub since: Date,
    pub discovery: Date,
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

pub(crate) fn edition_schema() -> Value {
    let string = json!({"type":"string"});
    let mut fields = json!({});
    for (field, _) in LIMITS {
        if field != "idea" {
            fields[field] = string.clone();
        }
    }
    fields["topic"] = json!({"type":"string","enum":TOPICS});
    fields["medium"] = json!({"type":"string","enum":MEDIA});
    fields["kind"] = json!({"type":"string","enum":["news","discovery"]});
    fields["lesson"] = string.clone();
    for offset in ["start_seconds", "end_seconds"] {
        fields[offset] = json!({"type":"integer"});
    }
    let suggestion = schema(
        json!({"area":{"type":"string","enum":["Collie","Workflow"]},"action":string,"benefit":string,"check":string,"events":{"type":"array","items":string}}),
    );
    schema(
        json!({"theme":string,"intro":string,"pick_event":string,"pick_reason":string,"stories":{"type":"array","items":schema(fields)},"recommendations":{"type":"array","items":suggestion}}),
    )
}

struct Input {
    context: Value,
    since: Date,
    discovery: Date,
    model: String,
}

fn prepare(root: &Path) -> Result<Input> {
    let options = settings().context(SETTINGS)?;
    let model = options["model"].as_str().unwrap_or_default().to_owned();
    let interests = options["interests"].as_str().unwrap_or_default();
    let sources = options["sources"].as_str().unwrap_or_default();
    // Leave room in each 8 KiB web question for the beat and selected links.
    ensure!(interests.len() + sources.len() <= 2048, SETTINGS);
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
        db.prepare("SELECT event,data,edition IN (SELECT id FROM engineering_editions ORDER BY id DESC LIMIT 2)
        FROM engineering_stories ORDER BY id DESC LIMIT 180")?;
    for row in query.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, bool>(2)?,
        ))
    })? {
        let (event, data, recent) = row?;
        let story: Value = serde_json::from_str(&data)?;
        let idea = if history.len() < 30 {
            story["idea"].as_str().unwrap_or_default()
        } else {
            ""
        };
        let mut entry = vec![
            json!(event),
            story["title"].clone(),
            story["topic"].clone(),
            json!(idea),
        ];
        if recent {
            entry.extend([story["lesson"].clone(), story["summary"].clone()]);
        }
        history.push(Value::Array(entry));
    }
    let mut votes=db.prepare("SELECT json_extract(data,'$.topic'),sum(rating) FROM engineering_stories WHERE rating!=0 GROUP BY 1")?;
    for row in votes.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
        let (topic, value) = row?;
        if TOPICS.contains(&topic.as_str()) {
            preferences[topic] = value.into();
        }
    }
    let (previous, rotation): (Option<i64>, usize) = db.query_row(
        "SELECT max(created),coalesce(max(id),0) FROM engineering_editions",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let today = Zoned::now().date();
    let since = match previous {
        Some(created) => Timestamp::from_second(created)?
            .to_zoned(TimeZone::system())
            .date()
            .max(today.checked_sub(jiff::Span::new().days(30))?),
        None => today.checked_sub(jiff::Span::new().days(7))?,
    };
    let discovery = since.min(today.checked_sub(jiff::Span::new().days(6))?);
    // Drop whole oldest entries when long multilingual titles fill the
    // context. Preserve the latest editions and keep the VM frame bounded.
    let mut remaining = 96 * 1024usize;
    let history: Vec<_> = history
        .into_iter()
        .take_while(|entry| {
            let size = entry.to_string().len() + 1;
            if size > remaining {
                return false;
            }
            remaining -= size;
            true
        })
        .collect();
    let story_limits = LIMITS
        .into_iter()
        .filter(|(k, _)| *k != "idea")
        .map(|(k, v)| (k.to_owned(), Value::from(v)))
        .collect::<Value>();
    let context = json!({
        "today":today.to_string(), "since":since.to_string(), "discovery":discovery.to_string(),
        "rotation":rotation, "pin":pin, "sources":sources,
        "interests":interests, "preferences":preferences, "history":history, "limits":story_limits
    });
    Ok(Input {
        context,
        since,
        discovery,
        model,
    })
}

pub(super) struct Pending {
    trail: workflows::ManualInvestigation,
    input: Input,
}

pub(super) fn begin(root: &Path, id: &str, selected: Option<Sources>) -> Result<Pending> {
    let mut input = prepare(root)?;
    if let Some(sources) = selected {
        input.context["leads"] = sources.into_value();
    }
    let spec = json!({"web":true, "objective":"Engineering brief - find new engineering stories and concrete lessons."});
    let trail = workflows::ManualInvestigation::begin(
        root,
        id,
        "engineering",
        spec,
        &input.model,
        TIMEOUT as u64,
    )?;
    Ok(Pending { trail, input })
}

pub(super) async fn generate(root: &Path, pending: Pending) -> Result<Edition> {
    let rex = rex::call("server.version", json!({}))
        .await
        .unwrap_or_default();
    let version = rex["rex_version"]
        .as_str()
        .filter(|s| VERSION.is_match(s))
        .unwrap_or("unknown")
        .to_owned();
    let Input {
        mut context,
        since,
        discovery,
        ..
    } = pending.input;
    context["version"] = version.into();
    let run = pending.trail.execute(root, context).await?;
    ensure!(run["state"] != "cancelled", CANCELLED);
    ensure!(
        run["report"]["stop"] != "Investigation deadline reached",
        EXPIRED
    );
    ensure!(run["error"].is_null() && run["report"].is_object(), FAILED);
    let steps = run["steps"].as_array().context(FAILED)?;
    // Only the host adds sources after matching citations to this worker's
    // completed searches. Never trust URLs returned by JS or the editor.
    let mut links = HashSet::new();
    for step in steps
        .iter()
        .filter(|s| s["lens"] == "investigate" && s["state"] == "complete")
    {
        for url in step["output"]["sources"].as_array().into_iter().flatten() {
            if let Some(link) = url.as_str().and_then(links::canonical) {
                links.insert(link);
            }
        }
    }
    ensure!(
        steps
            .iter()
            .any(|s| s["lens"] == "investigate" && s["state"] == "complete"),
        FAILED
    );
    ensure!(!links.is_empty(), SEARCH);
    let editor = steps.last().context(FAILED)?;
    ensure!(
        editor["lens"] == "synthesis"
            && editor["state"] == "complete"
            && editor["output"]["edition"].is_object()
            && steps
                .iter()
                .any(|s| s["lens"] == "challenge" && s["state"] == "complete"),
        FAILED
    );
    Ok(Edition {
        result: editor["output"]["edition"].clone(),
        links,
        since,
        discovery,
    })
}
