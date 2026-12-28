//! Local run records are authoritative on each read. Cache only decoded
//! documents keyed by their full bytes, never by a path or timestamp.
use super::{holder, issue, label, model};
use anyhow::{Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs,
    io::{ErrorKind, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{Arc, LazyLock, Mutex},
    time::UNIX_EPOCH,
};

const LIMIT: u64 = 2 * 1024 * 1024;

pub(super) struct Record {
    pub summary: Value,
    pub data: Arc<Value>,
}
fn in_scope_count(data: &Value, key: &str) -> usize {
    model::recorded(data)
        .values()
        .filter(|story| !model::follow_up(story, key))
        .count()
}

type Cached = (String, Arc<Value>, Option<usize>);
static CACHE: Mutex<VecDeque<Cached>> = Mutex::new(VecDeque::new());

fn decode(raw: String) -> Result<(Arc<Value>, Option<usize>)> {
    let cacheable = raw.len() <= 16384;
    if cacheable
        && let Some((_, value, count)) = CACHE
            .lock()
            .unwrap()
            .iter()
            .find(|(text, _, _)| text == &raw)
    {
        return Ok((value.clone(), *count));
    }
    let value = Arc::new(serde_json::from_str::<Value>(&raw)?);
    let count = value["epic"]
        .as_str()
        .and_then(issue)
        .map(|key| in_scope_count(&value, &key));
    if cacheable {
        let mut entries = CACHE.lock().unwrap();
        if entries.len() >= 384 {
            entries.pop_front();
        }
        entries.push_back((raw, value.clone(), count));
    }
    Ok((value, count))
}

fn read(root: &Path, path: &Path, report: bool) -> Result<(String, std::time::SystemTime)> {
    let file = path.canonicalize()?;
    ensure!(
        file.starts_with(root),
        "Run evidence outside configured directory."
    );
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(file)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Expected regular file.");
    let mut raw = String::new();
    if !report {
        ensure!(meta.len() <= LIMIT, "Oversized run evidence.");
        file.take(LIMIT + 1).read_to_string(&mut raw)?;
        ensure!(raw.len() as u64 <= LIMIT, "Run evidence grew during read.");
    }
    Ok((raw, meta.modified()?))
}

pub(super) fn records(root: &Path, agents: &[Value]) -> BTreeMap<String, Record> {
    let Ok(entries) = fs::read_dir(root) else {
        return BTreeMap::new();
    };
    let mut newest = BTreeMap::new();
    let mut records = BTreeMap::new();
    let cutoff = jiff::Timestamp::now().as_second() - 14 * 86400;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(suffix) = name.strip_prefix("epic-") else {
            continue;
        };
        let Ok((text, modified)) = read(root, &entry.path().join("epic.json"), false) else {
            continue;
        };
        let Ok((data, total)) = decode(text) else {
            continue;
        };
        if data.as_object().is_none_or(|o| o.is_empty()) {
            continue;
        }
        let Some(key) = data["epic"]
            .as_str()
            .and_then(issue)
            .or_else(|| issue(suffix))
        else {
            continue;
        };
        let total = total.unwrap_or_else(|| in_scope_count(&data, &key));
        let owner=holder(&data,agents).and_then(|id|agents.iter().find(|a|a["id"]==id))
            .map(|a|json!({"agent":a["id"],"session":a["session"],"block":a["block"],"title":a["title"],"provider":a["provider"]}));
        let updated = modified
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let active = data["flockActive"] == true
            && suffix
                .strip_prefix("flock-")
                .is_some_and(|id| data["flock"] == id);
        if updated < cutoff && owner.is_none() && !active {
            continue;
        }
        let order = (modified, name == format!("epic-{key}"), name);
        if newest.get(&key).is_some_and(|other| other >= &order) {
            continue;
        }
        newest.insert(key.clone(), order);
        let title = label(
            if data["title"].as_str().is_some_and(|s| !s.is_empty()) {
                &data["title"]
            } else {
                &data["summary"]
            },
            512,
        );
        let summary = json!({"key":key,"title":if title.is_empty(){&key}else{&title},"updated":updated,"holder":owner,"total":total});
        records.insert(key, Record { summary, data });
    }
    records
}

fn slices(plan: &str) -> usize {
    static SECTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?mi)^##[ \t]+Slices[ \t]*$").unwrap());
    static NEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^##[ \t]+").unwrap());
    static SLICE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^###[ \t]+\d+[.)](?:\s|$)").unwrap());
    let Some(section) = SECTION.find(plan) else {
        return 0;
    };
    let body = &plan[section.end()..];
    SLICE
        .find_iter(NEXT.split(body).next().unwrap_or_default())
        .count()
}

pub(super) fn run_id(story: &Value) -> Option<&str> {
    let run = story["runs"].as_array()?.last()?;
    let name = run
        .as_str()
        .or_else(|| run["runDir"].as_str())?
        .trim_end_matches('/')
        .rsplit('/')
        .next()?;
    if name.is_empty()
        || name.len() > 160
        || matches!(name, "." | "..")
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        return None;
    }
    Some(name)
}

pub(super) fn progress(root: &Path, story: &Value) -> Option<Value> {
    let name = run_id(story)?;
    let mut unavailable = false;
    let mut optional =
        |suffix: &str, report: bool| match read(root, &root.join(name).join(suffix), report) {
            Ok((text, _)) => Some(text),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|err| err.kind() == ErrorKind::NotFound) =>
            {
                None
            }
            Err(_) => {
                unavailable = true;
                None
            }
        };
    let plan = optional("out/plan.md", false);
    let raw = optional("gate/ledger.json", false);
    let finished = optional("out/report.md", true).is_some();
    if plan.is_none() && raw.is_none() && !finished && !unavailable {
        return None;
    }
    let mut suite = HashMap::new();
    let mut failing = false;
    if let Some(raw) = raw {
        match serde_json::from_str::<Vec<Value>>(&raw) {
            Ok(rows) => {
                for row in rows {
                    if row["kind"] == "suite"
                        && let Some(slice) = row["slice"].as_str().and_then(|s| s.strip_prefix('s'))
                        && !slice.is_empty()
                        && !slice.starts_with('0')
                        && slice.bytes().all(|c| c.is_ascii_digit())
                        && let Some(code) = row["exit"].as_i64()
                    {
                        failing = code != 0;
                        suite.insert(slice.to_owned(), code == 0);
                    }
                }
            }
            Err(_) => unavailable = true,
        }
    }
    let mut result = json!({"id":name,"slices":slices(plan.as_deref().unwrap_or_default()),"finished":finished,"failing":failing,"done":suite.values().filter(|&&ok|ok).count()});
    if unavailable {
        result["unavailable"] = true.into();
    }
    Some(result)
}
