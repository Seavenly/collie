use super::rows;
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::HashMap;

const LIMIT: usize = 200;

fn batch(event: &Value) -> Option<(Option<String>, String)> {
    let key = crate::database::reply_batch(event["event_key"].as_str()?)?.to_owned();
    Some((event["agent"].as_str().map(str::to_owned), key))
}

// Rows arrive newest first. The newest notice determines list position, the
// oldest gives the stable identity, and the first unanswered question is shown.
fn merge(mut group: Vec<Value>) -> Value {
    if group.len() == 1 {
        return group.pop().unwrap();
    }
    let mut event = group[0].clone();
    group.reverse();
    let outstanding: Vec<_> = group.iter().filter(|e| e["dismissed"].is_null()).collect();
    let count = if outstanding.is_empty() {
        group.len()
    } else {
        outstanding.len()
    };
    let first = outstanding.first().copied().unwrap_or(&group[0]);
    event["id"] = group[0]["id"].clone();
    event["question"] = first["question"].clone();
    event["dismissed"] = if outstanding.is_empty() {
        json!(group.iter().filter_map(|e| e["dismissed"].as_i64()).max())
    } else {
        Value::Null
    };
    if count == 1 {
        event["title"] = first["title"].clone();
        event["body"] = first["body"].clone();
    } else {
        let title = first["title"].as_str().unwrap_or_default();
        let name = title.strip_prefix("Question from ").unwrap_or(title);
        let body: String = first["body"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(240)
            .collect();
        event["title"] = format!("{count} questions from {name}").into();
        event["body"] = format!("{body} · and {} more", count - 1).into();
    }
    event
}

pub(crate) fn alerts(db: &Connection) -> Result<Vec<Value>> {
    let mut batches = HashMap::new();
    let mut groups: Vec<Vec<Value>> = Vec::new();
    for mut event in rows(db, include_str!("notifications.sql"), [LIMIT; 3])? {
        let key = batch(&event);
        let index = if let Some(&i) = key.as_ref().and_then(|k| batches.get(k)) {
            i
        } else {
            // Keep processing candidates after the cutoff to finish an earlier group.
            if groups.len() == LIMIT {
                continue;
            }
            let i = groups.len();
            if let Some(k) = key {
                batches.insert(k, i);
            }
            groups.push(Vec::new());
            i
        };
        let obj = event.as_object_mut().unwrap();
        obj.remove("position");
        obj.remove("event_key");
        let session = obj.remove("session").unwrap();
        let block = obj.remove("block").unwrap();
        event["target"] = if session.as_str().is_some_and(|s| !s.is_empty())
            && block.as_str().is_some_and(|s| !s.is_empty())
        {
            json!({"session":session,"block":block})
        } else {
            Value::Null
        };
        groups[index].push(event);
    }
    Ok(groups.into_iter().map(merge).collect())
}
