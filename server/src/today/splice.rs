//! Line-preserving inbox edits. Undo finds the current task by identity,
//! retaining annotations added after completion and the original line ending.
//! A block ID stays at the end of the line through every edit.
use crate::notes::inbox::{self, Task};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{ops::Range, sync::LazyLock};

static CLOSED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[ \t]\*\*(?:Done \d{4}-\d{2}-\d{2}\.\*\*|Dropped \d{4}-\d{2}-\d{2}(?:\.\*\*|:\*\*[^*]*))([ \t]*)$")
        .unwrap()
});
const MISSING: &str = "That item is no longer open.";
const INVALID: &str = "Invalid inbox edit record.";

pub(crate) struct Document {
    pub lines: Vec<String>,
    ending: bool,
    pub eol: &'static str,
}
pub(crate) fn strip(raw: &str) -> &str {
    raw.trim_end_matches(['\r', '\n'])
}
pub(crate) fn eol(raw: &str) -> Option<&'static str> {
    ["\r\n", "\n", "\r"].into_iter().find(|s| raw.ends_with(s))
}
/// The display-text identity of a line, ignoring its block ID.
pub(crate) fn text_id(raw: &str) -> Option<String> {
    task(&inbox::split_block(raw).0).map(|t| t.id)
}
pub(crate) fn task(raw: &str) -> Option<Task> {
    inbox::extract(
        strip(raw).trim_start().strip_prefix("- [ ]")?.trim_start(),
        0,
    )
}
impl Document {
    pub fn new(text: &str) -> Self {
        let mut start = 0;
        let mut lines = Vec::new();
        for end in inbox::BREAK.find_iter(text) {
            lines.push(text[start..end.end()].to_string());
            start = end.end();
        }
        if start < text.len() {
            lines.push(text[start..].to_string());
        }
        let ending = eol(text).is_some();
        let eol = lines.iter().find_map(|s| eol(s)).unwrap_or("\n");
        Self { lines, ending, eol }
    }
    pub fn section(&self, name: &str) -> Result<Option<Range<usize>>> {
        let mut start = None;
        let mut end = None;
        for (index, raw) in self.lines.iter().enumerate() {
            let Some(heading) = raw.strip_prefix("## ") else {
                continue;
            };
            if start.is_some() {
                end.get_or_insert(index);
            }
            if heading.trim().eq_ignore_ascii_case(name) {
                ensure!(
                    start.is_none(),
                    "wiki/inbox.md needs one ## {name} section."
                );
                start = Some(index + 1);
            }
        }
        Ok(start.map(|i| i..end.unwrap_or(self.lines.len())))
    }
    pub fn open(&self) -> Result<Range<usize>> {
        self.section("Open")?
            .context("wiki/inbox.md needs one ## Open section.")
    }
    pub fn items(&self) -> Result<Vec<(usize, Task)>> {
        Ok(self
            .open()?
            .filter_map(|i| Some((i, task(&self.lines[i])?)))
            .collect())
    }
    pub fn insert(&mut self, at: usize, mut raw: String) {
        if at > 0 && eol(&self.lines[at - 1]).is_none() {
            self.lines[at - 1].push_str(self.eol);
        }
        if eol(&raw).is_none() {
            raw.push_str(self.eol);
        }
        self.lines.insert(at, raw);
    }
    pub fn finish(self) -> String {
        let mut text = self.lines.concat();
        if !self.ending
            && let Some(ending) = eol(&text)
        {
            text.truncate(text.len() - ending.len());
        }
        text
    }
    pub fn first(&self, mut range: Range<usize>) -> usize {
        range
            .find(|i| !self.lines[*i].trim().is_empty())
            .unwrap_or(range.end)
    }
    /// Every block ID anywhere in the file.
    pub fn taken(&self) -> std::collections::HashSet<String> {
        self.lines
            .iter()
            .flat_map(|l| inbox::blocks(l).into_iter().map(|(_, id)| id.to_owned()))
            .collect()
    }
}

/// How a task leaves `## Open`.
#[derive(Clone, Copy)]
pub(crate) enum Close<'a> {
    Done,
    Drop(Option<&'a str>),
}

/// Rewrite an open line as closed, keeping its block ID last.
pub(crate) fn closed(original: &str, day: &str, how: Close) -> String {
    let (text, block) = inbox::split_block(strip(original));
    let (mark, stamp) = match how {
        Close::Done => ("- [x]", format!("**Done {day}.**")),
        Close::Drop(None) => ("- [-]", format!("**Dropped {day}.**")),
        Close::Drop(Some(reason)) => ("- [-]", format!("**Dropped {day}:** {reason}")),
    };
    let mut line = format!("{} {stamp}", text.trim_end().replacen("- [ ]", mark, 1));
    if let Some(block) = block {
        line.push_str(" ^");
        line.push_str(&block.id);
    }
    line
}

/// A drop reason fit for one inbox line: plain text without emphasis or IDs.
pub(crate) fn reason(raw: &str) -> Option<String> {
    let mut text = inbox::line(&raw.replace('*', ""), 200);
    for (range, _) in inbox::blocks(&text.clone()).into_iter().rev() {
        text.replace_range(range, "");
    }
    let text = inbox::line(&text, 200);
    (!text.is_empty()).then_some(text)
}

pub(crate) fn complete(content: &str, item: &Value, day: &str) -> Result<(String, Value)> {
    close(content, item, day, Close::Done)
}

pub(crate) fn close(content: &str, item: &Value, day: &str, how: Close) -> Result<(String, Value)> {
    let mut doc = Document::new(content);
    let pos = item["line"]
        .as_u64()
        .and_then(|i| i.checked_sub(1))
        .context(MISSING)? as usize;
    let open = doc.open()?;
    ensure!(
        open.contains(&pos) && task(&doc.lines[pos]).is_some_and(|t| item["id"] == t.id),
        MISSING
    );
    let original = doc.lines.remove(pos);
    let previous = (pos > open.start).then(|| doc.lines[pos - 1].clone());
    let done = closed(&original, day, how);
    let mut created = None;
    if doc.section("Done")?.is_none() {
        let padding = doc.lines.last().is_some_and(|s| !s.trim().is_empty());
        created = Some(padding);
        if padding {
            doc.insert(doc.lines.len(), doc.eol.to_owned());
        }
        doc.insert(doc.lines.len(), "## Done".into());
        doc.insert(doc.lines.len(), doc.eol.to_owned());
    }
    let to = doc.first(doc.section("Done")?.context(INVALID)?);
    doc.insert(to, format!("{done}{}", eol(&original).unwrap_or(doc.eol)));
    Ok((
        doc.finish(),
        json!({"original":original,"done":done,"position":pos,"previous":previous,"created_done":created}),
    ))
}

pub(crate) fn reopen(content: &str, id: &str, edit: &Value) -> Result<String> {
    let mut doc = Document::new(content);
    let done = doc
        .section("Done")?
        .context("wiki/inbox.md needs one ## Done section.")?;
    let original = edit["original"].as_str().context(INVALID)?;
    let mut matches = Vec::new();
    for i in done.clone() {
        let raw = &doc.lines[i];
        let line = strip(raw);
        let trimmed = line.trim_start();
        if !["- [x]", "- [X]", "- [-]"]
            .iter()
            .any(|m| trimmed.starts_with(m))
        {
            continue;
        }
        let (text, block) = inbox::split_block(line);
        let Some(stamp) = CLOSED.captures(&text) else {
            continue;
        };
        let mut reopened = format!("{}{}", &text[..stamp.get(0).unwrap().start()], &stamp[1]);
        let mark = line.len() - trimmed.len() + 3;
        reopened.replace_range(mark..mark + 1, " ");
        if let Some(block) = block {
            reopened = format!("{} ^{}", reopened.trim_end(), block.id);
        }
        if let Some(parsed) = task(&reopened)
            && parsed.id == id
        {
            if edit["done"] == line || reopened == original.trim_end() {
                reopened = original.to_owned();
            } else {
                reopened.push_str(&raw[line.len()..]);
            }
            matches.push((i, reopened, parsed.tag));
        }
    }
    ensure!(
        matches.len() == 1,
        "That exact item is no longer in the Done section."
    );
    let (index, line, tag) = matches.pop().unwrap();
    doc.lines.remove(index);
    let mut header = done.start - 1;
    if !edit["created_done"].is_null()
        && doc.lines[header] == format!("## Done{}", doc.eol)
        && doc.lines[done.start..done.end - 1] == [doc.eol]
    {
        if edit["created_done"] == true && header > 0 && doc.lines[header - 1] == doc.eol {
            header -= 1;
        }
        doc.lines.drain(header..done.end - 1);
    }
    let opened = doc.open()?;
    let items = doc.items()?;
    ensure!(
        !items.iter().any(|(_, t)| t.id == id),
        "That item already appears in the Open section."
    );
    let mut destination = opened.start;
    if let Some(prior) = edit["previous"].as_str() {
        let pos = edit["position"].as_u64().context(INVALID)? as usize;
        if pos > 0 && opened.contains(&(pos - 1)) && doc.lines[pos - 1] == prior {
            destination = pos;
        } else {
            let anchors = opened
                .filter(|i| doc.lines[*i] == prior)
                .collect::<Vec<_>>();
            if anchors.len() == 1 {
                destination = anchors[0] + 1;
            } else if let Some((i, _)) = items
                .iter()
                .rev()
                .find(|(_, t)| t.tag == tag)
                .or_else(|| items.last())
            {
                destination = i + 1;
            }
        }
    }
    doc.insert(destination, line);
    Ok(doc.finish())
}

fn link(r: &Value) -> Option<String> {
    let mut address = r["value"].clone();
    match r["kind"].as_str()? {
        "pr" => {
            let (repo, n) = address.as_str()?.split_once('#')?;
            address = format!("https://github.com/{repo}/pull/{n}").into();
        }
        "url" => (),
        _ => return None,
    }
    let mut url = super::document::url(&address)?.to_owned();
    for c in ['(', ')', '<', '>'] {
        url = url.replace(c, &format!("%{:02X}", c as u32));
    }
    let label = r["label"].as_str()?.replace(['[', ']'], "");
    (!label.is_empty()).then(|| format!(" [{label}]({url})"))
}

/// Where a new line with this tag goes: after its tag group, which is
/// ordered #mine, #waiting, #fyi.
pub(crate) fn slot(doc: &Document, items: &[(usize, Task)], tag: &str) -> Result<usize> {
    let rank = |name: &str| match name {
        "mine" => 0,
        "waiting" => 1,
        _ => 2,
    };
    Ok(
        if let Some((i, _)) = items.iter().rev().find(|(_, t)| t.tag == tag) {
            i + 1
        } else if let Some((i, _)) = items.iter().find(|(_, t)| rank(&t.tag) > rank(tag)) {
            *i
        } else if let Some((i, _)) = items.last() {
            i + 1
        } else {
            doc.first(doc.open()?)
        },
    )
}

pub(super) fn keep(content: &str, item: &Value, day: &str) -> Result<(String, Value)> {
    let mut doc = Document::new(content);
    let tag = item["tag"].as_str().context(INVALID)?;
    let title = item["title"]
        .as_str()
        .context(INVALID)?
        .replace('\u{2014}', "-");
    let source = item["source"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("brief")
        .replace('\u{2014}', "-");
    let mut line = format!("- [ ] {day} #{tag} {title} ({source}; morning brief)");
    for s in item["refs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(link)
    {
        line.push_str(&s);
    }
    let same = text_id(&line).context("The brief item has no text to keep.")?;
    let items = doc.items()?;
    ensure!(
        !items
            .iter()
            .any(|(i, _)| text_id(strip(&doc.lines[*i])).as_ref() == Some(&same)),
        "That item is already in the inbox."
    );
    line.push_str(" ^");
    line.push_str(&inbox::fresh_block(&doc.taken())?);
    let kept = task(&line).context("The brief item has no text to keep.")?;
    let at = slot(&doc, &items, tag)?;
    doc.insert(at, line.clone());
    Ok((doc.finish(), json!({"kept":kept.id,"line":line})))
}

pub(super) fn unkeep(content: &str, edit: &Value) -> Result<String> {
    let mut doc = Document::new(content);
    let matches = doc
        .items()?
        .into_iter()
        .filter(|(_, t)| edit["kept"] == t.id)
        .collect::<Vec<_>>();
    ensure!(
        matches.len() == 1 && edit["line"] == strip(&doc.lines[matches[0].0]),
        "The kept item changed or is no longer unique in the inbox."
    );
    doc.lines.remove(matches[0].0);
    Ok(doc.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    const OPEN: &str = "## Open\r\n\r\n- [ ] 2026-11-16 #waiting Ask ops about DNS\r\n- [ ] 2026-11-05 #fyi Watch releases";
    const DAY: &str = "2026-11-24";

    #[test]
    fn undo_preserves_line_endings_and_external_edits() -> Result<()> {
        let id = Document::new(OPEN).items()?[0].1.id.clone();
        let item = json!({"id":id,"line":3});
        for suffix in ["", "\r\n\r\n## Done", "\r\n\r\n## Done\r\n"] {
            let text = format!("{OPEN}{suffix}");
            let (changed, edit) = complete(&text, &item, DAY)?;
            assert!(changed.contains("DNS **Done 2026-11-24.**"));
            assert_eq!(reopen(&changed, &id, &edit)?, text);
            let edited = changed
                .replace(DAY, "2026-11-25")
                .replace("Watch", "Review");
            assert_eq!(
                reopen(&edited, &id, &edit)?,
                text.replace("Watch", "Review")
            );
        }
        assert!(complete(&format!("{OPEN}\n## Open"), &item, DAY).is_err());
        Ok(())
    }

    #[test]
    fn keep_requires_a_unique_unchanged_line_to_undo() -> Result<()> {
        let item = json!({"tag":"waiting","title":"Nudge security","source":"standup",
            "refs":[{"kind":"pr","value":"sample/alpha#5","label":"[PR]"}]});
        let (kept, edit) = keep(OPEN, &item, DAY)?;
        let line = edit["line"].as_str().unwrap();
        assert!(
            Regex::new(r"\[PR\]\(https://github.com/sample/alpha/pull/5\) \^[a-z0-9]{6}$")?
                .is_match(line)
        );
        assert!(kept.contains(&format!("{line}\r\n- [ ] 2026-11-05")));
        assert_eq!(edit["kept"], task(line).unwrap().id);
        assert!(task(line).unwrap().block.is_some());
        assert!(keep(&kept, &item, DAY).is_err());
        assert!(unkeep(&kept.replace("Nudge", "Ping"), &edit).is_err());
        assert_eq!(unkeep(&kept, &edit)?, OPEN);
        Ok(())
    }
}
