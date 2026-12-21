//! Version 1 Today brief validation. Keep locations in errors so the producing
//! terminal can fix its own document and retry before publishing.
use super::json::Document;
use crate::{commands, notes};
use anyhow::{Context, Result, bail, ensure};
use caseless::Caseless;
use jiff::{
    Timestamp,
    civil::{Date, Weekday},
    tz::TimeZone,
};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, sync::LazyLock};
use uuid::Uuid;

static UNPRINTABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{C}\p{Z}&&[^ ]]").unwrap());
static STAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}(?::[0-9]{2}(?:\.[0-9]+)?)?(?:Z|[+-][0-9]{2}:[0-9]{2})$").unwrap()
});
static ISSUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z][A-Z0-9_]+-\d+$").unwrap());

pub(crate) fn date(day: &str) -> Result<Date> {
    let date = day.parse::<Date>().context("Use a date as YYYY-MM-DD.")?;
    ensure!(
        date.year() > 0 && date.to_string() == day,
        "Use a date as YYYY-MM-DD."
    );
    Ok(date)
}

pub fn example(day: &str) -> Result<Value> {
    let day = date(day)?;
    let previous =
        day.checked_sub(jiff::Span::new().days(if day.weekday() == Weekday::Monday {
            3
        } else {
            1
        }))?;
    let morning = |date: Date| -> Result<String> {
        Ok(date
            .at(8, 0, 0, 0)
            .to_zoned(TimeZone::system())?
            .strftime("%Y-%m-%dT%H:%M:%S%:z")
            .to_string())
    };
    let start = morning(day)?;
    Ok(json!({
        "version":1,"date":day.to_string(),"window":{"from":morning(previous)?,"to":start},
        "generated_at":start,
        "did":[{"title":"Cache rollout review","text":"The rollout plan is ready.",
            "refs":[{"kind":"pr","label":"Cache plan","repo":"example/service","number":42}]}],
        "outlook":{"meetings":[],"next":[]},
        "items":[{"tag":"mine","text":"Confirm the rollout window","source":"standup","refs":[]}],
        "sources_note":""
    }))
}

fn fields(v: &Value, path: &str, required: &[&str], optional: &[&str]) -> Result<()> {
    let obj = v
        .as_object()
        .with_context(|| format!("{path} must be an object."))?;
    for key in required {
        ensure!(obj.contains_key(*key), "{path} is missing {key}.")
    }
    for key in obj.keys() {
        ensure!(
            required.contains(&key.as_str()) || optional.contains(&key.as_str()),
            "{path} has an unknown field: {key}."
        );
    }
    Ok(())
}
fn array<'a>(
    v: &'a Value,
    path: &str,
    max: usize,
) -> Result<impl Iterator<Item = (&'a Value, String)>> {
    let entries = v
        .as_array()
        .filter(|a| a.len() <= max)
        .with_context(|| format!("{path} must be an array of up to {max} entries."))?;
    Ok(entries
        .iter()
        .enumerate()
        .map(move |(index, entry)| (entry, format!("{path}[{index}]"))))
}
fn line<'a>(v: &'a Value, path: &str, limit: usize) -> Result<&'a str> {
    v.as_str()
        .filter(|s| {
            s.chars().count() <= limit
                && (!s.trim().is_empty() || path == "$.sources_note")
                && !s.contains('\u{2014}')
                && !UNPRINTABLE.is_match(s)
        })
        .with_context(|| {
            format!("{path} must be one line of up to {limit} characters using plain hyphens.")
        })
}

fn timestamp(v: &Value, path: &str) -> Result<Timestamp> {
    let error = || format!("{path} must be an ISO datetime with a timezone offset.");
    let s = v
        .as_str()
        .filter(|s| STAMP.is_match(s) && !s.starts_with("0000-") && s.get(16..19) != Some(":60"))
        .with_context(error)?;
    // datetime.fromisoformat compares to microsecond precision.
    let mut normalized = s.to_owned();
    if let Some((_, fraction)) = s.split_once('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 6 {
            normalized.replace_range(26..20 + digits, "");
        }
    }
    normalized.parse().with_context(error)
}

fn web_url(value: &Value, path: &str) -> Result<()> {
    let valid = value.as_str().is_some_and(|s| {
        s.chars().count() <= 2048
            && !s.chars().any(char::is_whitespace)
            && !UNPRINTABLE.is_match(s)
            && s.split_once("://")
                .is_some_and(|(_, rest)| !rest.starts_with(['/', '?', '#']))
            && url::Url::parse(s).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.has_host()
                    && url.username().is_empty()
                    && url.password().is_none()
            })
    });
    ensure!(valid, "{path} must be an HTTP or HTTPS link.");
    Ok(())
}

fn references(v: &Value, path: &str) -> Result<()> {
    for (item, p) in array(v, path, 8)? {
        let kind = item["kind"].as_str().unwrap_or_default();
        match kind {
            "session" => fields(
                item,
                &p,
                &["kind", "label", "session_id"],
                &["session_name"],
            )?,
            "pr" => fields(item, &p, &["kind", "label", "repo", "number"], &["url"])?,
            "jira" => fields(item, &p, &["kind", "label", "url", "key"], &[])?,
            "doc" | "meeting" | "slack" | "url" => {
                fields(item, &p, &["kind", "label", "url"], &[])?
            }
            _ => bail!("{p}.kind is unavailable."),
        }
        line(&item["label"], &format!("{p}.label"), 80)?;
        if let Some(url) = item.get("url") {
            web_url(url, &format!("{p}.url"))?
        }
        match kind {
            "session" => {
                ensure!(
                    item["session_id"]
                        .as_str()
                        .is_some_and(|s| Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s)),
                    "{p}.session_id must be a full lowercase UUID."
                );
                if let Some(name) = item.get("session_name") {
                    line(name, &format!("{p}.session_name"), 80)?;
                }
            }
            "pr" => {
                let (Some(repo), Some(number)) = (item["repo"].as_str(), item["number"].as_u64())
                else {
                    bail!("{p} needs a repository and a pull request number.")
                };
                ensure!(
                    !repo.contains("://")
                        && commands::coordinate(&format!("{repo}#{number}")).is_some(),
                    "{p} needs an owner/repository and positive pull request number."
                );
            }
            "jira" => ensure!(
                item["key"].as_str().is_some_and(|s| ISSUE.is_match(s)),
                "{p}.key must be a Jira issue key."
            ),
            _ => (),
        }
    }
    Ok(())
}

fn rows(v: &Value, path: &str) -> Result<()> {
    for (row, p) in array(v, path, 40)? {
        fields(row, &p, &["title", "text", "refs"], &[])?;
        line(&row["title"], &format!("{p}.title"), 80)?;
        line(&row["text"], &format!("{p}.text"), 600)?;
        references(&row["refs"], &format!("{p}.refs"))?;
    }
    Ok(())
}

fn validate(doc: &Value, day: &str) -> Result<()> {
    date(day)?;
    fields(
        doc,
        "$",
        &[
            "version",
            "date",
            "window",
            "generated_at",
            "did",
            "outlook",
            "items",
        ],
        &["sources_note"],
    )?;
    ensure!(doc["version"].as_u64() == Some(1), "$.version must be 1.");
    ensure!(doc["date"] == day, "$.date must match the brief's date.");
    let window = &doc["window"];
    fields(window, "$.window", &["from", "to"], &[])?;
    ensure!(
        timestamp(&window["from"], "$.window.from")? < timestamp(&window["to"], "$.window.to")?,
        "$.window.from must be before $.window.to."
    );
    timestamp(&doc["generated_at"], "$.generated_at")?;
    if let Some(note) = doc.get("sources_note") {
        line(note, "$.sources_note", 600)?;
    }
    rows(&doc["did"], "$.did")?;
    let outlook = &doc["outlook"];
    fields(outlook, "$.outlook", &["meetings", "next"], &[])?;
    rows(&outlook["next"], "$.outlook.next")?;
    for (meeting, p) in array(&outlook["meetings"], "$.outlook.meetings", 40)? {
        fields(meeting, &p, &["at", "title"], &["note", "url"])?;
        timestamp(&meeting["at"], &format!("{p}.at"))?;
        line(&meeting["title"], &format!("{p}.title"), 80)?;
        if let Some(note) = meeting.get("note") {
            line(note, &format!("{p}.note"), 600)?;
        }
        if let Some(url) = meeting.get("url") {
            web_url(url, &format!("{p}.url"))?;
        }
    }
    let mut actions = HashMap::new();
    for (item, p) in array(&doc["items"], "$.items", 60)? {
        fields(item, &p, &["tag", "text", "source", "refs"], &[])?;
        ensure!(
            matches!(item["tag"].as_str(), Some("mine" | "waiting" | "fyi")),
            "{p}.tag must be mine, waiting, or fyi."
        );
        let text = line(&item["text"], &format!("{p}.text"), 600)?;
        let key = text
            .chars()
            .default_case_fold()
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(previous) = actions.insert(key, format!("{p}.text")) {
            bail!("{p}.text repeats {previous}; triage keys items by their text.")
        }
        line(&item["source"], &format!("{p}.source"), 80)?;
        references(&item["refs"], &format!("{p}.refs"))?;
    }
    Ok(())
}

pub fn checked(file: &Path, day: &str) -> Result<String> {
    let raw = notes::read(file, 1024 * 1024)?;
    let Document(doc) = serde_json::from_str(&raw).context("Invalid brief JSON")?;
    validate(&doc, day)?;
    Ok(raw)
}
