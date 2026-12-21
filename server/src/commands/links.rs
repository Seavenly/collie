//! Link changes share the transaction with the owning conversation check.
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use url::Url;

const MISSING: &str = "That Claude or Codex conversation is no longer tracked.";
const LENGTH: &str = "Enter an http or https link of up to 2,048 characters.";

pub(crate) fn task(
    db: &Connection,
    agent: &str,
    data: &Value,
    now: i64,
) -> Result<Option<&'static str>> {
    let tracked = || {
        db.prepare("SELECT 1 FROM agent_sessions WHERE id=?")?
            .exists([agent])
    };
    if data["remove"] == true {
        if !tracked()? {
            return Ok(Some(MISSING));
        }
        let Some(id) = data["id"].as_str() else {
            return Ok(Some(LENGTH));
        };
        let removed = db.execute("DELETE FROM task_links WHERE agent=? AND id=?", [agent, id])?;
        return Ok((removed == 0).then_some("That link is not kept with this task."));
    }
    let url = match normalize(data["url"].as_str().unwrap_or_default()) {
        Ok(url) => url,
        Err(message) => return Ok(Some(message)),
    };
    let Some(label) = data
        .get("label")
        .map_or(Some(""), Value::as_str)
        .filter(|s| s.trim().chars().count() <= 200)
    else {
        return Ok(Some("Enter a label of up to 200 characters."));
    };
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    if !tracked()? {
        return Ok(Some(MISSING));
    }
    if let Some(id) = db
        .query_row(
            "SELECT id FROM task_links WHERE agent=? AND url=?",
            [agent, url],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        if !label.is_empty() {
            db.execute("UPDATE task_links SET label=? WHERE id=?", [label, id])?;
        }
        return Ok(None);
    }
    let count: i64 = db.query_row(
        "SELECT count(*) FROM task_links WHERE agent=?",
        [agent],
        |r| r.get(0),
    )?;
    if count >= 50 {
        return Ok(Some("A task can keep up to 50 links. Remove one first."));
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    db.execute(
        "INSERT INTO task_links (id,agent,url,label,created) VALUES (?,?,?,?,?)",
        params![id, agent, url, label, now],
    )?;
    Ok(None)
}

pub(crate) fn coordinate(input: &str) -> Option<String> {
    let (repo, number) = if input.starts_with("https://") {
        let path = input
            .strip_prefix("https://github.com/")?
            .split(['?', '#'])
            .next()?;
        path.strip_suffix('/')
            .unwrap_or(path)
            .rsplit_once("/pull/")?
    } else {
        input.split_once('#')?
    };
    let (owner, name) = repo.split_once('/')?;
    if !(1..=100).contains(&owner.len())
        || !owner.as_bytes()[0].is_ascii_alphanumeric()
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || !(1..=100).contains(&name.len())
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        || !(1..=10).contains(&number.len())
        || number.starts_with('0')
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(format!("{}#{number}", repo.to_ascii_lowercase()))
}

pub(crate) fn pull(
    db: &Connection,
    agent: &str,
    data: &Value,
    reviewing: bool,
) -> Result<Option<&'static str>> {
    let input = data["pr"].as_str().unwrap_or_default().trim();
    let Some(pr) = coordinate(input) else {
        return Ok(Some(if input.starts_with("https://") {
            "Enter a GitHub pull request URL or owner/repository#number."
        } else {
            "Enter a pull request as owner/repository#number."
        }));
    };
    let Some(remove) = data.get("remove").map_or(Some(false), Value::as_bool) else {
        return Ok(Some("Choose whether to link or unlink the pull request."));
    };
    if !db
        .prepare("SELECT 1 FROM agent_sessions WHERE id=? AND archived_at IS NULL")?
        .exists([agent])?
    {
        return Ok(Some(
            "The selected terminal has no live Claude or Codex session.",
        ));
    }
    if remove {
        db.execute(
            "DELETE FROM review_links WHERE pr=? AND agent=?",
            [pr.as_str(), agent],
        )?;
        db.execute(
            "UPDATE agent_sessions SET review_pr=NULL WHERE id=? AND review_pr=?",
            [agent, &pr],
        )?;
    } else {
        db.execute(
            "INSERT OR IGNORE INTO review_links (pr,agent) VALUES (?,?)",
            [pr.as_str(), agent],
        )?;
        if reviewing {
            db.execute(
                "UPDATE agent_sessions SET review_pr=? WHERE id=?",
                [pr.as_str(), agent],
            )?;
        }
    }
    Ok(None)
}

pub(crate) fn normalize(input: &str) -> Result<&str, &'static str> {
    let url = input.trim();
    if !(1..=2048).contains(&url.chars().count()) {
        return Err(LENGTH);
    }
    let authority = url
        .split_once("://")
        .and_then(|(_, s)| s.split(['/', '?', '#']).next())
        .unwrap_or_default();
    if authority.is_empty()
        || authority.contains('@')
        || url.chars().any(|c| c.is_whitespace() || c < ' ')
        || !Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
    {
        return Err("Enter an http or https link.");
    }
    Ok(url)
}
