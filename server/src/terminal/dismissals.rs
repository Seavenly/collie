use crate::projection;
use anyhow::{Context, Result};
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{Connection, params};
use serde_json::Value;

pub(super) fn list(db: &Connection, limit: i64, source: Option<String>, json: bool) -> Result<()> {
    let mut items = projection::rows(
        db,
        "SELECT * FROM question_dismissals WHERE (?1 IS NULL OR source=?1)
        ORDER BY at DESC LIMIT ?2",
        params![source, limit.clamp(1, 300)],
    )?;
    for item in &mut items {
        projection::decode(item, &["details", "brief"])?;
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&items)?);
    } else if items.is_empty() {
        println!("No dismissed requests yet.");
    } else {
        let mut lines = vec!["# Dismissed requests".to_owned(), String::new()];
        for item in &items {
            markdown(&mut lines, item)?
        }
        println!("{}", lines.join("\n"));
    }
    Ok(())
}

fn markdown(lines: &mut Vec<String>, item: &Value) -> Result<()> {
    let at = Timestamp::from_second(item["at"].as_i64().context("Invalid dismissal date")?)?
        .to_zoned(TimeZone::system());
    let title = item["title"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("a Rex terminal");
    lines.push(format!("## {}", item["body"].as_str().unwrap_or_default()));
    lines.push(String::new());
    lines.push(format!(
        "- {} · {} · {title}",
        at.strftime("%Y-%m-%d %H:%M"),
        item["source"].as_str().unwrap_or_default()
    ));
    let details = &item["details"];
    if let Some(context) = details["context"].as_str().filter(|v| !v.is_empty()) {
        lines.push(format!("- Context: {context}"));
    }
    for group in details["groups"].as_array().into_iter().flatten() {
        let labels = group["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| o["label"].as_str())
            .collect::<Vec<_>>()
            .join(", ");
        if !labels.is_empty() {
            lines.push(format!("- Options: {labels}"))
        }
    }
    if let Some(recommendation) = details["recommendation"].as_str().filter(|v| !v.is_empty()) {
        lines.push(format!("- Recommended: {recommendation}"));
    }
    if item["brief"].as_object().is_some_and(|b| !b.is_empty()) {
        let writer = &item["brief"]["settings"];
        lines.push(
            format!(
                "- Brief by {} {}",
                writer["provider"].as_str().unwrap_or("?"),
                writer["model"].as_str().unwrap_or_default()
            )
            .trim_end()
            .to_owned(),
        );
    }
    if let Some(turn) = item["turn"].as_str().filter(|s| !s.is_empty()) {
        lines.extend(
            [
                "",
                "<details><summary>The turn it was read from</summary>",
                "",
                "```text",
                turn,
                "```",
                "</details>",
            ]
            .map(str::to_owned),
        );
    }
    lines.push(String::new());
    Ok(())
}
