//! Resolve a stable Today item ID against the current file. A trailing
//! block ID such as `^k3f9a2` is the identity. A line without one falls back
//! to its display hash, which excludes dates, tag, updates and the source.
use super::{folder, read_at};
use crate::{Service, commands, snapshot};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use caseless::Caseless;
use jiff::civil::Date;
use regex::{Captures, Regex};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

const LIMIT: u64 = 1024 * 1024;
static DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{4}-\d{2}(?:-\d{2})?)(?:\s+|$)").unwrap());
pub(crate) static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^\p{L}\p{N}_])(#(?:mine|waiting|fyi))(?:$|[^\p{L}\p{N}_])").unwrap()
});
static UPDATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\*\*)?\bUpdate ([0-9]{4}-[0-9]{2}-[0-9]{2})(?:/([0-9]{2}(?:-[0-9]{2})?))?(?:\s+\([^)]*\))?(?:\*\*)?:?(?:\*\*)?\s*").unwrap()
});
/// A block ID: a caret and six lowercase letters or digits, separated by
/// whitespace. Obsidian links to it when it ends the line.
static BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\^([a-z0-9]{6})").unwrap());

/// Every block ID in a line, as byte ranges of the caret through the ID.
/// An ID needs at least one digit, so a caret before a word is prose.
pub(crate) fn blocks(raw: &str) -> Vec<(std::ops::Range<usize>, &str)> {
    let space = |c: Option<char>| c.is_none_or(|c| c == ' ' || c == '\t');
    BLOCK
        .captures_iter(raw)
        .filter_map(|m| {
            let range = m.get(0)?.range();
            let id = m.get(1).unwrap().as_str();
            (space(raw[..range.start].chars().next_back())
                && space(raw[range.end..].chars().next())
                && id.bytes().any(|b| b.is_ascii_digit()))
            .then_some((range, id))
        })
        .collect()
}
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([^\]]+)\]\]").unwrap());
static HIDDEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{C}\p{Z}&&[^ ]]").unwrap());
pub(crate) static BREAK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\r\n|[\n\r\x0b\x0c\x1c-\x1e\x85\u2028\u2029]").unwrap());

pub(crate) fn printable(c: char) -> bool {
    c.is_ascii_graphic() || !HIDDEN.is_match(c.encode_utf8(&mut [0; 4]))
}

pub(crate) fn line(raw: &str, max: usize) -> String {
    raw.chars()
        .filter(|c| c.is_whitespace() || printable(*c))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\*\*(.+?)\*\*").unwrap());
static BOUNDARY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r": | - |; |\. |, ").unwrap());

pub(crate) fn identifier(kind: char, text: &str) -> String {
    let folded = text.chars().default_case_fold().collect::<String>();
    let hash = format!("{:x}", Sha256::digest(folded.as_bytes()));
    format!("{kind}{}", &hash[..32])
}

/// Remove the last block ID from a line, returning the rest and the ID.
/// `trailing` is false when text other than whitespace follows the ID.
pub(crate) fn split_block(raw: &str) -> (String, Option<Block>) {
    let Some((whole, id)) = blocks(raw).pop() else {
        return (raw.to_owned(), None);
    };
    let id = id.to_owned();
    let trailing = raw[whole.end..].trim().is_empty();
    let mut rest = raw[..whole.start].trim_end().to_owned();
    let after = raw[whole.end..].trim();
    if !after.is_empty() {
        rest.push(' ');
        rest.push_str(after);
    }
    (rest, Some(Block { id, trailing }))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Block {
    pub id: String,
    pub trailing: bool,
}

/// A new block ID that is not in `taken`, with at least one digit.
pub(crate) fn fresh_block(taken: &std::collections::HashSet<String>) -> Result<String> {
    const ALPHABET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    loop {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes)?;
        // Reject bytes past the largest multiple of 36 to avoid bias.
        let id: String = bytes
            .iter()
            .filter(|b| **b < 252)
            .take(6)
            .map(|b| ALPHABET[usize::from(*b % 36)] as char)
            .collect();
        if id.len() == 6 && id.bytes().any(|b| b.is_ascii_digit()) && !taken.contains(&id) {
            return Ok(id);
        }
    }
}

/// The Today ID for an inbox line with the given block ID.
pub(crate) fn block_identifier(block: &str) -> String {
    identifier('i', &format!("^{block}"))
}

fn plain(text: &str) -> String {
    let plain = LINK.replace_all(text, |m: &Captures<'_>| {
        m[1].rsplit('|')
            .next()
            .unwrap_or_default()
            .split('#')
            .next()
            .unwrap_or_default()
            .to_owned()
    });
    line(&plain.replace("**", "").replace('`', ""), 8192)
}

fn date_prefix(raw: &str) -> (Option<Date>, &str) {
    let Some(m) = DATE.captures(raw) else {
        return (None, raw);
    };
    let value = &m[1];
    let date = if value.len() == 7 {
        format!("{value}-01").parse()
    } else {
        value.parse()
    };
    (
        date.ok().filter(|d: &Date| d.year() > 0),
        &raw[m[0].len()..],
    )
}

fn split_title(text: &str, display: &str) -> (String, String) {
    if let Some(bold) = BOLD.captures(text) {
        return (plain(&bold[1]), plain(&text[bold[0].len()..]));
    }
    let offset = display
        .char_indices()
        .nth(20)
        .map(|p| p.0)
        .unwrap_or(display.len());
    for sep in BOUNDARY.find_iter(&display[offset..]) {
        let at = offset + sep.start();
        if sep.as_str() != ", " || display[..at].chars().count() >= 40 {
            return (
                display[..at].to_owned(),
                display[offset + sep.end()..].to_owned(),
            );
        }
    }
    (display.to_owned(), String::new())
}

#[derive(Debug)]
pub(crate) struct Task {
    pub id: String,
    pub tag: String,
    pub title: String,
    pub body: String,
    pub line: usize,
    pub raised: Option<Date>,
    pub due: Option<Date>,
    pub source: String,
    pub updates: Vec<(String, String)>,
    pub block: Option<Block>,
}

pub(crate) fn extract(raw: &str, number: usize) -> Option<Task> {
    let (raw, block) = split_block(raw);
    let (mut raised, rest) = date_prefix(&raw);
    let mut text = rest.to_owned();
    let tag = if let Some(tag) = TAG.captures(&text).and_then(|m| m.get(1)) {
        let name = tag.as_str()[1..].to_ascii_lowercase();
        text.replace_range(tag.range(), "");
        name
    } else {
        "fyi".into()
    };
    let marks = UPDATE.captures_iter(&text).collect::<Vec<_>>();
    let mut updates = Vec::new();
    for (i, mark) in marks.iter().enumerate() {
        let mut date = mark[1].to_owned();
        if let Some(later) = mark.get(2) {
            let at = if later.len() == 2 { 8 } else { 5 };
            date.replace_range(at.., later.as_str());
        }
        let end = marks
            .get(i + 1)
            .map_or(text.len(), |m| m.get(0).unwrap().start());
        updates.push((date, plain(&text[mark.get(0)?.end()..end])));
    }
    if let Some(mark) = marks.first() {
        text.truncate(mark.get(0)?.start());
    }
    let mut source = String::new();
    if let Some(at) = [" - [[", " \u{2014} [["]
        .into_iter()
        .filter_map(|s| text.rfind(s))
        .max()
    {
        if let Some(link) = LINK.captures(&text[at..]) {
            source = line(link[1].split('|').next()?, 180);
        }
        text.truncate(at);
    }

    let origin = date_prefix(&source).0;
    let mut due = None;
    if raised.is_none() || (origin.is_some() && raised > origin) {
        due = raised;
        raised = origin;
    }
    let display = plain(&text);
    if display.is_empty() {
        return None;
    }
    let (title, body) = split_title(&text, &display);
    Some(Task {
        id: block
            .as_ref()
            .map_or_else(|| identifier('i', &display), |b| block_identifier(&b.id)),
        tag,
        title: title.chars().take(240).collect(),
        body: body.chars().take(4000).collect(),
        line: number,
        raised,
        due,
        source,
        updates,
        block,
    })
}

fn tasks<'a>(lines: impl Iterator<Item = &'a str>) -> impl Iterator<Item = Task> {
    let mut open = false;
    lines.enumerate().filter_map(move |(index, raw)| {
        if let Some(heading) = raw.strip_prefix("## ") {
            open = heading.trim().eq_ignore_ascii_case("open");
        } else if open {
            return extract(
                raw.trim_start().strip_prefix("- [ ]")?.trim_start(),
                index + 1,
            );
        }
        None
    })
}
pub(crate) type Tasks = HashMap<String, Task>;
pub(crate) fn parse(body: &str) -> Tasks {
    let mut items = Tasks::new();
    for task in tasks(BREAK.split(body)) {
        items.entry(task.id.clone()).or_insert(task);
    }
    items
}

pub(crate) fn contents(root: &Path) -> Result<String> {
    let wiki = folder(root, Path::new("wiki"))?;
    read_at(&wiki, "inbox.md", LIMIT)
}

pub(crate) struct Item {
    pub line: usize,
    source: String,
    context: Value,
}

fn preview(raw: &str) -> String {
    let mut chars = raw.chars().filter(|&c| c == '\t' || printable(c));
    let mut text = chars.by_ref().take(4000).collect::<String>();
    if chars.next().is_some() {
        text.push('…');
    }
    text
}

fn locate(body: &str, id: &str) -> Result<Item> {
    let mut lines: Vec<_> = BREAK.split(body).collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    if let Some(task) = tasks(lines.iter().copied()).find(|t| t.id == id) {
        let first = task.line.saturating_sub(5);
        let lines = lines[first..lines.len().min(task.line + 4)]
            .iter()
            .map(|s| preview(s))
            .collect::<Vec<_>>();
        return Ok(Item {
            line: task.line,
            source: task.source,
            context: json!({"first":first+1,"focus":task.line,"lines":lines}),
        });
    }
    anyhow::bail!("This item is no longer in the inbox.")
}

pub(crate) fn item(root: &Path, id: Option<&str>) -> Result<Item> {
    let id = id
        .filter(|s| s.strip_prefix('i').is_some_and(commands::valid))
        .context("A valid inbox item is required.")?;
    locate(&contents(root)?, id)
}

impl Item {
    pub(crate) fn linked(&self, root: &Path) -> Result<(PathBuf, String)> {
        ensure!(
            !self.source.is_empty(),
            "This inbox item no longer has a source note."
        );
        let page = self.source.split('#').next().unwrap_or_default().trim();
        let mut parts: Vec<_> = page.split('/').collect();
        ensure!(
            parts.len() <= 10
                && !page.contains('\\')
                && parts.iter().all(|p| !matches!(*p, "" | "." | "..")),
            "This source link is outside the notes wiki."
        );
        let mut file = parts.pop().unwrap().to_owned();
        if !file.to_ascii_lowercase().ends_with(".md") {
            file.push_str(".md");
        }
        let mut path = PathBuf::from("wiki");
        path.extend(parts);
        let handle = folder(root, &path)?;
        let body = read_at(&handle, &file, LIMIT)
            .context("The linked source note is missing or unreadable.")?;
        Ok((root.join(path).join(file), body))
    }
}

fn read(query: &str) -> Result<Value> {
    let params: Vec<_> = url::form_urlencoded::parse(query.as_bytes())
        .filter(|(_, v)| !v.is_empty())
        .collect();
    let get = |name: &str| {
        params
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, v)| v.as_ref())
    };
    let (root, _) = super::scoped(get("scope"))?;
    let view = get("view").unwrap_or("source");
    ensure!(
        matches!(view, "source" | "inbox"),
        "Choose the linked source or the inbox line."
    );
    let item = item(&root, get("item"))?;
    if view == "inbox" {
        return Ok(json!({"title":"wiki/inbox.md","markdown":"","inbox":item.context}));
    }
    let (_, body) = item.linked(&root)?;
    let markdown = markdown(&body);
    Ok(json!({"title":item.source,"markdown":markdown}))
}

pub(crate) async fn get(
    service: &Service,
    headers: &HeaderMap,
    query: &str,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let query = query.to_owned();
    let result = tokio::task::spawn_blocking(move || read(&query))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(match result {
        Ok(v) => Json(v).into_response(),
        Err(error) => snapshot::error(StatusCode::CONFLICT, &error.to_string()),
    })
}

pub(crate) fn markdown(body: &str) -> String {
    body.chars()
        .take(100000)
        .filter(|&c| matches!(c, '\n' | '\t') || printable(c))
        .collect()
}
