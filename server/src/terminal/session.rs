//! Offline session references use the same standing as the Inspector.
use crate::{
    epics,
    projection::{self, rows},
    transcript,
};
use anyhow::{Result, ensure};
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn resolve(db: &Connection, reference: &str) -> Result<Value> {
    let value = reference.trim().to_ascii_lowercase();
    let predicate = match value.len() {
        32 if value.bytes().all(|b| b.is_ascii_hexdigit()) => "id=?1",
        6..=31 if value.bytes().all(|b| b.is_ascii_hexdigit()) => "substr(id,1,length(?1))=?1",
        _ => "lower(agent_id)=?1",
    };
    let mut matches = rows(
        db,
        &format!(
            "SELECT id,title,provider,agent_id AS conversation,cwd,
        coalesce(nullif(checkout_root,''),main_checkout) AS checkout,review_pr AS reviewing,
        session,block,archived_at FROM agent_sessions WHERE {predicate}"
        ),
        [value],
    )?;
    ensure!(
        !matches.is_empty(),
        "No Collie agent session matches '{reference}'."
    );
    ensure!(
        matches.len() == 1,
        "'{reference}' matches {} sessions. Use the full session ID.",
        matches.len()
    );
    Ok(matches.remove(0))
}

fn when(stamp: &Value) -> Result<Value> {
    let Some(seconds) = stamp.as_i64().filter(|s| *s != 0) else {
        return Ok(Value::Null);
    };
    Ok(Timestamp::from_second(seconds)?
        .to_zoned(TimeZone::system())
        .strftime("%Y-%m-%d %H:%M %Z")
        .to_string()
        .into())
}

pub(super) fn show(root: &Path, db: &mut Connection, reference: &str, raw: bool) -> Result<()> {
    let info = inspect(root, db, reference)?;
    println!(
        "{}",
        if raw {
            serde_json::to_string_pretty(&info)?
        } else {
            markdown(&info)
        }
    );
    Ok(())
}

pub(super) fn inspect(root: &Path, db: &mut Connection, reference: &str) -> Result<Value> {
    let tx = db.transaction()?;
    let mut info = resolve(&tx, reference)?;
    let agent = info["id"].as_str().unwrap().to_owned();
    let select = |sql: &str| rows(&tx, sql, [&agent]);
    let one =
        |sql: &str| -> Result<Value> { Ok(select(sql)?.into_iter().next().unwrap_or_default()) };
    info["reference"] = format!("collie-hq session {agent}").into();
    info["archived"] = when(&info["archived_at"])?;
    info["state"] = if info["archived"].is_null() {
        "live"
    } else {
        "archived"
    }
    .into();
    info["terminal"] = json!({"session":info["session"],"block":info["block"]});
    for key in ["session", "block", "archived_at"] {
        info.as_object_mut().unwrap().remove(key);
    }
    info["pull_requests"] = select("SELECT pr FROM review_links WHERE agent=? ORDER BY pr")?
        .into_iter()
        .map(|mut row| row["pr"].take())
        .collect();
    let links = select("SELECT label,url FROM task_links WHERE agent=? ORDER BY created,id")?;
    info["links"] = links
        .iter()
        .map(|row| {
            let title = projection::waits::label(&row["label"], &row["url"]);
            json!({"url":row["url"],"title":title})
        })
        .collect();
    let reports = select("SELECT id,session,block FROM active_reports WHERE agent=? ORDER BY id")?;
    info["wait"] =
        one("SELECT note,until,pr,condition,link,result,watch_error FROM waits WHERE agent=?")?;
    info["last_reply"] = one("SELECT summary,updated FROM agent_last_reply WHERE agent=?")?;
    let standing: String = tx.query_row(
        &format!("SELECT standing FROM ({} WHERE a.id=?)", projection::AGENTS),
        (0, &agent),
        |row| row.get(0),
    )?;
    info["where_it_stands"] = serde_json::from_str(&standing)?;
    for (key, field) in [
        ("wait", "until"),
        ("last_reply", "updated"),
        ("where_it_stands", "updated"),
    ] {
        if !info[key].is_null() {
            info[key][field] = when(&info[key][field])?
        }
    }
    for (key, sql) in [
        (
            "open_requests",
            "SELECT kind,body,created FROM active_questions WHERE agent=? AND resolved IS NULL ORDER BY created",
        ),
        (
            "recent_notes",
            "SELECT kind,body,created FROM task_notes WHERE agent=? ORDER BY created DESC LIMIT 6",
        ),
    ] {
        let mut items = select(sql)?;
        for item in &mut items {
            item["created"] = when(&item["created"])?
        }
        info[key] = items.into();
    }
    let agents = rows(
        &tx,
        "SELECT id,agent_id,session FROM agent_sessions WHERE archived_at IS NULL",
        [],
    )?;
    tx.commit()?;
    // Release the database snapshot before walking provider and run directories.
    info["report"] = reports
        .into_iter()
        .find_map(|mut item| {
            projection::files::report(root, &mut item)?;
            item["url"] = format!("collie://report/{}", item["id"].as_str()?).into();
            Some(item)
        })
        .unwrap_or_default();
    info["epics"] = epics::held(root, &agents, &agent)?.into();
    info["transcripts"] = serde_json::to_value(
        transcript::lookup::find(text(&info["conversation"])).unwrap_or_default(),
    )?;
    Ok(info)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn markdown(info: &Value) -> String {
    let field = |key: &str| text(&info[key]);
    let mut state = field("state").to_owned();
    if let Some(time) = info["archived"].as_str() {
        state.push_str(&format!(", archived {time}"))
    }
    let provider = match field("provider") {
        "claude" => "Claude",
        "codex" => "Codex",
        name => name,
    };
    let mut lines = vec![
        format!("# {}", field("title")),
        String::new(),
        format!("- Session: {} ({state})", field("id")),
        format!("- {provider} conversation: {}", field("conversation")),
        format!("- Folder: {}", field("cwd")),
    ];
    if !field("checkout").is_empty() && field("checkout") != field("cwd") {
        lines.push(format!("- Checkout: {}", field("checkout")))
    }
    lines.push(format!(
        "- Rex terminal: {} in {}",
        text(&info["terminal"]["block"]),
        text(&info["terminal"]["session"])
    ));
    for path in items(&info["transcripts"]) {
        lines.push(format!("- Transcript: {}", text(path)))
    }
    let pulls = items(&info["pull_requests"]);
    if !pulls.is_empty() {
        let mut line = format!(
            "- Pull requests: {}",
            pulls.iter().map(text).collect::<Vec<_>>().join(", ")
        );
        if !field("reviewing").is_empty() {
            line.push_str(&format!(" (reviewing {})", field("reviewing")))
        }
        lines.push(line)
    }
    for link in items(&info["links"]) {
        lines.push(format!(
            "- Link: {} · {}",
            text(&link["title"]),
            text(&link["url"])
        ))
    }
    if let Some(url) = info["report"]["url"].as_str() {
        lines.push(format!("- Task report: {url}"))
    }
    for epic in items(&info["epics"]) {
        lines.push(format!(
            "- Epic: {} · {}",
            text(&epic["key"]),
            text(&epic["title"])
        ))
    }
    if !info["wait"].is_null() {
        let wait = |key: &str| text(&info["wait"][key]);
        let mut line = if !wait("result").is_empty() {
            format!("- Wait complete: {}", wait("result"))
        } else {
            let until = if !wait("until").is_empty() {
                wait("until").to_owned()
            } else if !wait("pr").is_empty() {
                format!("PR {} ({})", wait("pr"), wait("condition"))
            } else {
                "cleared".to_owned()
            };
            format!("- Waiting on: {} · until {until}", wait("note"))
        };
        if !wait("link").is_empty() {
            line.push_str(&format!(" · {}", wait("link")))
        }
        lines.push(line);
        if !wait("watch_error").is_empty() {
            lines.push(format!("- Wait monitor: {}", wait("watch_error")))
        }
    }
    let standing = &info["where_it_stands"];
    let (summary, heading) = if standing.is_null() {
        (&info["last_reply"], "Last reply")
    } else if standing["source"] == "reply" {
        (standing, "Last reply")
    } else {
        (standing, "Where it stands")
    };
    if !summary.is_null() {
        lines.push(format!(
            "\n## {heading} ({})\n\n{}",
            text(&summary["updated"]),
            text(&summary["summary"])
        ));
        for decision in items(&summary["decisions"]) {
            lines.push(format!("- Decided: {}", text(decision)))
        }
    }
    if !items(&info["open_requests"]).is_empty() {
        lines.push("\n## Waiting on you\n".into());
        for request in items(&info["open_requests"]) {
            lines.push(format!(
                "- {}: {}",
                text(&request["kind"]),
                text(&request["body"])
            ))
        }
    }
    if !items(&info["recent_notes"]).is_empty() {
        lines.push("\n## Recent notes\n".into());
        for note in items(&info["recent_notes"]) {
            lines.push(format!(
                "- {} ({}): {}",
                text(&note["kind"]),
                text(&note["created"]),
                text(&note["body"])
            ))
        }
    }
    lines.join("\n")
}
