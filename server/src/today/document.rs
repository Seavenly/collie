//! Lenient reader for existing Today briefs. Publication validates a stricter
//! schema. Older documents may contain missing fields and unresolved links.
use crate::{
    brief::document,
    commands,
    notes::{self, inbox},
};
use anyhow::{Result, ensure};
use jiff::{Timestamp, Zoned, tz::TimeZone};
use rusqlite::Connection;
use rustix::fs::{self, AtFlags, FileType};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::Path,
};
use uuid::Uuid;

type Agents = HashMap<String, String>;
pub(super) fn agents(db: &Connection) -> Result<Agents> {
    Ok(db
        .prepare(
            "SELECT agent_id,coalesce(max(CASE WHEN archived_at IS NULL THEN id END),max(id))
        FROM agent_sessions GROUP BY agent_id HAVING count(*)=1 OR sum(archived_at IS NULL)=1",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn line(v: &Value, max: usize) -> String {
    inbox::line(v.as_str().unwrap_or_default(), max)
}
pub(super) fn url(v: &Value) -> Option<&str> {
    let raw = v.as_str()?;
    if raw.chars().count() > 2048
        || raw
            .chars()
            .any(|c| c.is_whitespace() || !inbox::printable(c))
    {
        return None;
    }
    let (_, rest) = raw.split_once("://")?;
    if rest.starts_with('/') || rest.starts_with('\\') {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    (matches!(parsed.scheme(), "https" | "http")
        && parsed.has_host()
        && parsed.username().is_empty()
        && parsed.password().is_none())
    .then_some(raw)
}

fn refs(v: &Value, agents: &Agents) -> Vec<Value> {
    array(v)
        .iter()
        .take(8)
        .filter_map(|r| {
            let label = line(&r["label"], 80);
            if label.is_empty() {
                return None;
            }
            let kind = r["kind"].as_str()?;
            Some(match kind {
                "session" => {
                    let id = Uuid::parse_str(r["session_id"].as_str()?).ok()?.to_string();
                    json!({"kind":kind,"label":label,"value":agents.get(&id),"conversation":id})
                }
                "pr" => {
                    let repo = r["repo"].as_str()?;
                    let number = &r["number"];
                    let number = number
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| number.to_string());
                    let value = commands::coordinate(&format!("{repo}#{number}"))?;
                    json!({"kind":kind,"label":label,"value":value})
                }
                "jira" | "slack" | "meeting" | "doc" | "url" => {
                    json!({"kind":"url","source":kind,"label":label,"value":url(&r["url"])?})
                }
                _ => return None,
            })
        })
        .collect()
}

fn entries(v: &Value, agents: &Agents) -> Vec<Value> {
    array(v)
        .iter()
        .take(50)
        .filter_map(|r| {
            let title = line(&r["title"], 80);
            let text = line(&r["text"], 600);
            (!title.is_empty() || !text.is_empty())
                .then(|| json!({"title":title,"text":text,"refs":refs(&r["refs"],agents)}))
        })
        .collect()
}

fn local(v: &Value) -> Option<Zoned> {
    let raw = v.as_str().filter(|s| s.len() <= 64)?;
    Some(raw.parse::<Timestamp>().ok()?.to_zoned(TimeZone::system()))
}

fn data(v: &Value, day: &str, agents: &Agents) -> Result<Value> {
    ensure!(
        v["version"].as_u64() == Some(1) && v["date"] == day,
        "The JSON brief needs version 1 and a date matching its filename."
    );
    let outlook = &v["outlook"];
    let mut meetings: Vec<Value> = array(&outlook["meetings"])
        .iter()
        .take(40)
        .filter_map(|m| {
            let title = line(&m["title"], 80);
            if title.is_empty() {
                return None;
            }
            let when = local(&m["at"]);
            let clock = when.as_ref().map_or_else(
                || "--:--".into(),
                |t| {
                    t.strftime(if t.date().to_string() == day {
                        "%H:%M"
                    } else {
                        "%a %H:%M"
                    })
                    .to_string()
                },
            );
            let links: Vec<_> = url(&m["url"])
                .map(|url| json!({"kind":"url","label":"event","value":url,"source":"meeting"}))
                .into_iter()
                .collect();
            Some(
                json!({"title":format!("{clock}  {title}"),"name":title,"clock":clock,
            "at":when.map(|z|z.timestamp().as_second()),"text":line(&m["note"],600),"refs":links}),
            )
        })
        .collect();
    meetings.sort_by_key(|m| m["at"].as_i64().unwrap_or(i64::MAX));
    let mut seen = HashSet::new();
    let items: Vec<_> = array(&v["items"])
        .iter()
        .take(60)
        .filter_map(|item| {
            let text = line(&item["text"], 600);
            let tag = item["tag"].as_str()?;
            if text.is_empty() || !matches!(tag, "mine" | "waiting" | "fyi") {
                return None;
            }
            let id = inbox::identifier('b', &text);
            seen.insert(id.clone()).then(|| {
                json!({"id":id,"tag":tag,"title":text,"text":"","reason":"",
            "source":line(&item["source"],80),"refs":refs(&item["refs"],agents)})
            })
        })
        .collect();
    let window = &v["window"];
    let span = match (local(&window["from"]), local(&window["to"])) {
        (Some(a), Some(b)) if a < b => {
            format!("{} to {}", a.strftime("%a %H:%M"), b.strftime("%a %H:%M"))
        }
        _ => String::new(),
    };
    Ok(
        json!({"format":"json","did":entries(&v["did"],agents),"meetings":meetings,
        "next":entries(&outlook["next"],agents),"items":items,
        "generated":local(&v["generated_at"]).map(|t|t.strftime("%H:%M").to_string()).unwrap_or_default(),
        "window_label":span,"sources_note":line(&v["sources_note"],600)}),
    )
}

pub(super) fn missing(e: &anyhow::Error) -> bool {
    e.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT)
        || e.downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

pub(super) fn days(root: &Path, today: &str) -> Result<BTreeSet<String>> {
    let mut days = BTreeSet::from([today.to_owned()]);
    let dir = match notes::folder(root, Path::new("briefs")) {
        Ok(dir) => dir,
        Err(e) if missing(&e) => return Ok(days),
        Err(e) => return Err(e),
    };
    for entry in fs::Dir::read_from(&dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        let Some(day) = name
            .strip_suffix(".json")
            .or_else(|| name.strip_suffix(".md"))
        else {
            continue;
        };
        if document::date(day).is_err() {
            continue;
        }
        let meta = match fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(m) => m,
            Err(rustix::io::Errno::NOENT) => continue,
            Err(e) => return Err(e.into()),
        };
        if FileType::from_raw_mode(meta.st_mode) == FileType::RegularFile {
            days.insert(day.to_string());
        }
    }
    Ok(days)
}

pub(super) fn read(root: &Path, day: &str, agents: &Agents) -> Value {
    let dir = match notes::folder(root, Path::new("briefs")) {
        Ok(dir) => dir,
        Err(e) if missing(&e) => return json!({"format":"missing"}),
        Err(e) => {
            return json!({"format":"missing","issue":format!("Could not open the briefs folder. {e}")});
        }
    };
    let read = |ext: &str| notes::read_at(&dir, &format!("{day}.{ext}"), 1024 * 1024);
    let mut issue =
        match read("json").and_then(|text| data(&serde_json::from_str(&text)?, day, agents)) {
            Ok(brief) => return brief,
            Err(e) if missing(&e) => None,
            Err(e) => Some(format!("Could not read the JSON brief. {e}")),
        };
    match read("md") {
        Ok(text) => json!({"format":"markdown","markdown":inbox::markdown(&text),"issue":issue}),
        Err(e) => {
            if issue.is_none() && !missing(&e) {
                issue = Some(format!("Could not read the Markdown brief. {e}"));
            }
            json!({"format":"missing","issue":issue})
        }
    }
}
