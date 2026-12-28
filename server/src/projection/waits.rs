use super::{flags, rows};
use anyhow::Result;
use jiff::{Timestamp, Zoned, tz::TimeZone};
use rusqlite::Connection;
use serde_json::Value;
use url::Url;

pub(crate) fn label(title: &Value, link: &Value) -> Value {
    if title.as_str().is_some_and(|s| !s.is_empty()) {
        return title.clone();
    }
    let Some(raw) = link.as_str().filter(|s| !s.is_empty()) else {
        return Value::Null;
    };
    let Ok(url) = Url::parse(raw) else {
        return raw.into();
    };
    let host = url.host_str().unwrap_or_default();
    if host == "slack.com" || host.ends_with(".slack.com") {
        let path_stamp = url
            .path()
            .trim_matches('/')
            .strip_prefix("archives/")
            .and_then(|s| s.split('/').nth(1))
            .and_then(|s| s.strip_prefix('p'))
            .filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_digit()))
            .map(|s| s[..10].to_owned());
        let stamp = url
            .query_pairs()
            .find(|(k, v)| k == "thread_ts" && !v.is_empty())
            .map(|(_, v)| v.into_owned())
            .or(path_stamp)
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|s| s.is_finite())
            .and_then(|s| Timestamp::from_second(s.floor() as i64).ok());
        return match stamp {
            Some(t) => {
                let local = t.to_zoned(TimeZone::system());
                format!("Slack thread · {} {}", local.strftime("%b"), local.day()).into()
            }
            None => "Slack".into(),
        };
    }
    let name = host.strip_prefix("www.").unwrap_or(host);
    let tail = raw
        .split(['?', '#'])
        .next()
        .and_then(|s| s.split_once("://"))
        .and_then(|(_, s)| s.split_once('/'))
        .and_then(|(_, s)| s.rsplit('/').find(|s| !s.is_empty()));
    match tail {
        Some(tail) => format!("{name} · {tail}")
            .chars()
            .take(200)
            .collect::<String>()
            .into(),
        None => name.into(),
    }
}

/// When a wait was last set, in seconds, read from its time-ordered ID. Waits set by
/// servers that gave random IDs have none.
fn set_at(id: &Value) -> Option<u64> {
    let id = uuid::Uuid::try_parse(id.as_str()?).ok()?;
    let (seconds, _) = id.get_timestamp().filter(|_| id.get_version_num() == 7)?.to_unix();
    Some(seconds)
}

fn default_note(item: &Value) -> bool {
    let Some((_, number)) = item["pr"].as_str().and_then(|s| s.rsplit_once('#')) else {
        return false;
    };
    let action = match item["condition"].as_str() {
        Some("approval") => "Approval on",
        Some("merge") => "Merge of",
        Some("change") => "Activity on",
        _ => return false,
    };
    item["note"] == format!("{action} #{number}")
}

pub(super) fn listed(db: &Connection, now: &Zoned) -> Result<Vec<Value>> {
    let mut waits = rows(db, include_str!("waits.sql"), [])?;
    for item in &mut waits {
        flags(item, &["ready", "preparing"]);
        item["default_note"] = default_note(item).into();
        item["link_title"] = label(&item["link_title"], &item["link"]);
        item["set_at"] = set_at(&item["id"]).into();
        for key in [
            "deadline_label",
            "calendar_time",
            "local_time",
            "until_label",
        ] {
            item[key] = Value::Null;
        }
        if let Some(ts) = item["until"].as_i64().filter(|n| *n != 0) {
            let deadline = Timestamp::from_second(ts)?.to_zoned(now.time_zone().clone());
            present(item, &deadline, item["calendar"] != 0, now)?;
        }
    }
    Ok(waits)
}

pub(crate) fn present(
    item: &mut Value,
    deadline: &Zoned,
    calendar: bool,
    now: &Zoned,
) -> Result<()> {
    let local = deadline.strftime("%Y-%m-%d %H:%M").to_string();
    item["deadline_label"] = deadline.strftime("%a %b %d, %H:%M %Z").to_string().into();
    if calendar {
        item["calendar_time"] = local.clone().into();
    } else {
        item["calendar_time"] = Value::Null;
    }
    item["local_time"] = local.into();
    let clock = format!("{}:{:02}", deadline.hour(), deadline.minute());
    item["until_label"] = if deadline.date() == now.date() {
        clock
    } else if deadline.date() == now.date().tomorrow()? {
        format!("tomorrow {clock}")
    } else {
        format!("{} {clock}", deadline.strftime("%m/%d/%Y"))
    }
    .into();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_at_reads_time_ordered_ids_only() {
        let before = jiff::Timestamp::now().as_second() as u64;
        let id = uuid::Uuid::now_v7().simple().to_string();
        let at = set_at(&id.into()).expect("v7 time");
        assert!(at >= before && at <= before + 1);
        for old in [uuid::Uuid::new_v4().simple().to_string(), "w".into()] {
            assert_eq!(set_at(&old.into()), None);
        }
        assert_eq!(set_at(&Value::Null), None);
    }
}
