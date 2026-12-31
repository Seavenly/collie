//! Validate an edition against completed web-search results before persisting
//! any model-supplied data. Recommendations may only cite accepted stories.
use super::{LIMITS, MEDIA, TOPICS, links, research::Edition};
use anyhow::{Result, ensure};
use caseless::Caseless;
use jiff::{Zoned, civil::Date};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::collections::HashSet;

pub(super) const INVALID: &str = "Could not verify the proposed stories against search results.";

struct Story {
    url: String,
    event: String,
    headline: String,
    data: Value,
}

fn clean(value: &Value, limit: usize) -> Option<String> {
    Some(
        value
            .as_str()?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(limit)
            .collect(),
    )
}

fn key(raw: &str, separator: &str) -> String {
    raw.chars()
        .default_case_fold()
        .collect::<String>()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(separator)
}

fn timestamp(seconds: u64) -> String {
    if seconds < 3600 {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    } else {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    }
}

fn editorial_fields(raw: &Value, data: &mut Value) -> Option<()> {
    let lesson = key(raw["lesson"].as_str()?, "-");
    if lesson.is_empty()
        || lesson.chars().count() > 120
        || !matches!(raw["kind"].as_str(), Some("news" | "discovery"))
    {
        return None;
    }
    data["lesson"] = lesson.into();
    let start = raw["start_seconds"].as_u64()?;
    let end = raw["end_seconds"].as_u64()?;
    if data["medium"] == "Read" {
        return (start == 0 && end == 0).then_some(());
    }
    if end <= start || end - start > 300 || end > 86400 {
        return None;
    }
    let range = format!("{}-{} · ", timestamp(start), timestamp(end));
    let summary = data["summary"].as_str()?;
    if range.chars().count() + summary.chars().count() > 450 {
        return None;
    }
    data["summary"] = format!("{range}{summary}").into();
    Some(())
}

fn verify(
    raw: &Value,
    modern: bool,
    links: &HashSet<String>,
    today: Date,
) -> Option<(Story, Date)> {
    let mut data = json!({});
    for (field, limit) in LIMITS {
        let text = if field == "idea" && (modern || raw.get(field).is_none()) {
            String::new()
        } else {
            clean(&raw[field], limit)?
        };
        if (text.is_empty() && !matches!(field, "duration" | "idea"))
            || (matches!(field, "url" | "published") && raw[field] != text)
        {
            return None;
        }
        data[field] = text.into();
    }
    let url = links::canonical(data["url"].as_str()?)?;
    let published = data["published"].as_str()?.parse::<Date>().ok()?;
    if !links.contains(&url)
        || published > today
        || published.to_string() != data["published"]
        || !MEDIA.contains(&data["medium"].as_str()?)
        || !TOPICS.contains(&data["topic"].as_str()?)
    {
        return None;
    }
    if modern || raw.get("lesson").is_some() {
        editorial_fields(raw, &mut data)?;
    }
    let event = key(data["event"].as_str()?, "-");
    let url = links::storage(url, &event);
    let headline = key(data["title"].as_str()?, " ");
    Some((
        Story {
            url,
            event,
            headline,
            data,
        },
        published,
    ))
}

fn recommend(items: &mut [Story], result: &Value) {
    if let Some(pick) = result["pick_event"].as_str()
        && let Some(reason) = clean(&result["pick_reason"], 120)
        && let Some(pos) = items.iter().position(|s| s.data["event"] == pick)
    {
        items[pos].data["pick"] = reason.into();
        items[..=pos].rotate_right(1);
    }
    let mut used = HashSet::new();
    for proposal in result["recommendations"].as_array().into_iter().flatten() {
        if !matches!(proposal["area"].as_str(), Some("Collie" | "Workflow")) {
            continue;
        }
        let Some(events) = proposal["events"].as_array() else {
            continue;
        };
        if !(1..=2).contains(&events.len()) || events.first() == events.get(1) {
            continue;
        }
        let Some(indices) = events
            .iter()
            .map(|event| items.iter().position(|s| s.data["event"] == *event))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let index = indices[0];
        if items[index].data["idea"] != "" {
            continue;
        }
        let mut fields = json!({"area":proposal["area"]});
        let mut valid = true;
        for (field, limit) in [("action", 260), ("benefit", 180), ("check", 160)] {
            let Some(raw) = proposal[field].as_str() else {
                valid = false;
                break;
            };
            let lower = raw.to_ascii_lowercase();
            if raw.trim().is_empty()
                || raw.chars().count() > limit
                || raw.bytes().any(|b| b <= 8)
                || lower.contains("http://")
                || lower.contains("https://")
            {
                valid = false;
                break;
            }
            fields[if field == "action" { "idea" } else { field }] =
                clean(&proposal[field], limit).unwrap().into();
        }
        if !valid
            || !used.insert(
                fields["idea"]
                    .as_str()
                    .unwrap()
                    .chars()
                    .default_case_fold()
                    .collect::<String>(),
            )
        {
            continue;
        }
        if let Some(&second) = indices.get(1) {
            fields["related_url"] = items[second].data["url"].clone();
            fields["related_author"] = items[second].data["author"].clone();
        }
        items[index]
            .data
            .as_object_mut()
            .unwrap()
            .append(fields.as_object_mut().unwrap());
        if used.len() == 2 {
            break;
        }
    }
}

pub(super) fn save(db: &Connection, edition: Edition, now: i64) -> Result<bool> {
    let Edition {
        result,
        links,
        since,
        discovery,
    } = edition;
    let (Some(theme), Some(intro), Some(stories)) = (
        clean(&result["theme"], 100),
        clean(&result["intro"], 320),
        result["stories"].as_array(),
    ) else {
        anyhow::bail!(INVALID)
    };
    ensure!(!theme.is_empty(), INVALID);
    let modern = result.get("recommendations").is_some() || result.get("pick_event").is_some();
    // Historical rows used several different keys for the same media.
    let mut media = HashSet::new();
    let mut query = db.prepare(
        "SELECT url FROM engineering_stories WHERE url LIKE 'youtube.com/%'
        OR url LIKE 'm.youtube.com/%' OR url LIKE 'open.spotify.com/episode/%'
        OR url LIKE 'arxiv.org/%' OR url LIKE 'podcasts.apple.com/%'",
    )?;
    for row in query.query_map([], |r| r.get::<_, String>(0))? {
        if let Some(url) = links::canonical(&format!("https://{}", row?)) {
            media.insert(links::coverage(&url));
        }
    }
    let today = Zoned::now().date();
    let mut lessons = db
        .prepare(
            "SELECT json_extract(data,'$.lesson') FROM engineering_stories
         WHERE edition IN (SELECT id FROM engineering_editions ORDER BY id DESC LIMIT 2)
         AND json_extract(data,'$.lesson') IS NOT NULL",
        )?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<HashSet<_>>>()?;
    let mut used_older = false;
    let mut items = Vec::new();
    let mut verified = false;
    let mut events = HashSet::new();
    let mut headlines = HashSet::new();
    for raw in stories {
        let Some((story, date)) = verify(raw, modern, &links, today) else {
            continue;
        };
        verified = true;
        let coverage = links::coverage(&story.url);
        let older = date < since;
        let lesson = story.data["lesson"].as_str();
        if date < discovery
            || (older
                && (used_older
                    || raw["kind"] != "discovery"
                    || lesson.is_none()
                    || story.data["topic"] == "AI news"
                    || story.event.starts_with("rex-")
                    || story.event.starts_with("rune-")))
            || lesson.is_some_and(|slug| lessons.contains(slug))
            || story.headline.is_empty()
            || story.event.is_empty()
            || media.contains(&coverage)
            || events.contains(&story.event)
            || headlines.contains(&story.headline)
        {
            continue;
        }
        media.insert(coverage);
        events.insert(story.event.clone());
        headlines.insert(story.headline.clone());
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM engineering_stories WHERE url=? OR event=? OR headline=?)",
            params![story.url, story.event, story.headline],
            |r| r.get(0),
        )?;
        if !exists {
            used_older |= older;
            if let Some(slug) = lesson {
                lessons.insert(slug.to_owned());
            }
            items.push(story);
        }
        if items.len() == 6 {
            break;
        }
    }
    ensure!(stories.is_empty() || verified, INVALID);
    if items.is_empty() {
        return Ok(false);
    }
    recommend(&mut items, &result);
    db.execute(
        "INSERT INTO engineering_editions(created,theme,intro) VALUES(?,?,?)",
        params![now, theme, intro],
    )?;
    let id = db.last_insert_rowid();
    for story in items {
        db.execute(
            "INSERT INTO engineering_stories(edition,url,event,headline,data) VALUES(?,?,?,?,?)",
            params![
                id,
                story.url,
                story.event,
                story.headline,
                story.data.to_string()
            ],
        )?;
    }
    Ok(true)
}
