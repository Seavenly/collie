//! Extract the opening and outstanding decisions from completed replies.
//! Explicitly marked questions survive anywhere in the reply. Unmarked
//! questions count only in the two trailing paragraphs.
use caseless::Caseless;
use regex::Regex;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::LazyLock,
};

macro_rules! pattern {
    ($s:literal) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($s).unwrap());
        &*RE
    }};
}

pub(super) struct Ask {
    pub text: String,
    pub label: String,
    pub recommendation: String,
}
impl Ask {
    pub(super) fn new(text: &str, label: &str) -> Self {
        Self {
            text: clip(text, 300),
            label: label.to_owned(),
            recommendation: String::new(),
        }
    }
    pub fn fingerprint(&self) -> String {
        let key = if self.label.is_empty() {
            self.text.clone()
        } else {
            format!("#{}", self.label)
        };
        super::digest(&key.chars().default_case_fold().collect::<String>())
    }
}
fn clip(text: &str, n: usize) -> String {
    text.chars()
        .take(n)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

fn lines(text: &str) -> impl Iterator<Item = String> + '_ {
    let mut fence = String::new();
    text.lines().filter_map(move |raw| {
        let cleaned = pattern!(r"[\p{C}\p{Z}&&[^\t ]]").replace_all(raw, "");
        if let Some(token) = pattern!(r"^(?:[\x60]{3,}|~{3,})").find(cleaned.trim()) {
            if fence.is_empty() {
                fence = token.as_str().into();
                return Some(String::new());
            }
            if token.as_str().starts_with(&fence) {
                fence.clear()
            }
            return None;
        }
        fence.is_empty().then(|| cleaned.into_owned())
    })
}

pub(super) fn opening(text: &str) -> Option<String> {
    let mut parts = vec![];
    for line in lines(&text.chars().take(4096).collect::<String>()) {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', '>', '|', '<']) {
            if !parts.is_empty() {
                break;
            }
            continue;
        }
        if parts.is_empty() && pattern!(r"^\*\*[^.!?*]{1,50}\*\*:?$").is_match(line) {
            continue;
        }
        parts.push(
            pattern!(r"^(?:[-*+] |[0-9]+[.)] )")
                .replace(line, "")
                .into_owned(),
        );
    }
    let excerpt = parts
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if excerpt.chars().count() <= 360 {
        return (!excerpt.is_empty()).then_some(excerpt);
    }
    let prefix = excerpt.chars().take(359).collect::<String>();
    let cut = prefix
        .rsplit_once(' ')
        .filter(|(s, _)| s.chars().count() >= 300)
        .map_or(prefix.as_str(), |(s, _)| s);
    Some(format!("{}…", cut.trim_end()))
}

fn plain(text: &str) -> String {
    let text = pattern!(r"!?\[([^\]\n]*)\]\((?:[^\s()]|\([^()]*\))*\)").replace_all(text, "$1");
    let text = pattern!(r"(?i)\b(?:https?://|www\.)[^\s<>\]]+").replace_all(&text, "");
    text.trim()
        .replace("**", "")
        .replace("__", "")
        .replace('\x60', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn item(line: &str) -> (&str, &str, bool) {
    if let Some(m) = pattern!(r"^(?:(\d{1,3}|[A-Za-z])[.)]|[-*+])\s+").captures(line) {
        (
            line[m[0].len()..].trim(),
            m.get(1).map_or("", |m| m.as_str()),
            true,
        )
    } else {
        (line, "", false)
    }
}
fn reference<'a>(text: &'a str, label: &'a str) -> (&'a str, &'a str) {
    let m = pattern!(r"^((?:[A-Z]{1,3}|q)?\d{1,3})(?:\s*[:.)–-]\s*|\s+|$)")
        .captures(text)
        .or_else(|| pattern!(r"^([A-Za-z])(?:[.)]\s+|\s+-\s+)").captures(text));
    if let Some(m) = m {
        (text[m[0].len()..].trim(), m.get(1).unwrap().as_str())
    } else {
        (text, label)
    }
}

fn sentences(text: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut start = 0;
    pattern!(r#"[.!?]+["'”’)\]]{0,3}"#)
        .find_iter(text)
        .filter(|m| {
            text[m.end()..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
        })
        .map(|m| (m.end(), m.as_str().contains('?')))
        .chain([(text.len(), false)])
        .filter_map(move |(end, question)| {
            let body = text[start..end].trim();
            start = end;
            (!body.is_empty()).then_some((body, question))
        })
}
fn questions(text: &str) -> Vec<&str> {
    sentences(text)
        .filter_map(|(body, question)| {
            (question
                && body.chars().count() >= 8
                && body.chars().any(char::is_alphabetic)
                && !pattern!(r#"[^\s?]\?[^\s?\])'"”’.,!;:]"#).is_match(body))
            .then_some(body)
        })
        .collect()
}

fn marked(text: &str, label: &str) -> Option<Ask> {
    let (body, label) = if let Some(m) = pattern!(r"^\*\*(.+?)\*\*\s*(.*)$").captures(text) {
        let lead = plain(&m[1]);
        let (head, label) = reference(&lead, label);
        let rest = plain(&m[2]);
        let rest = rest.trim_start_matches([':', '–', '-', ' ']);
        let more = questions(rest);
        let body = if head.is_empty() {
            rest.to_owned()
        } else if questions(head).is_empty() && !more.is_empty() {
            format!("{}: {}", head.trim_end_matches(['.', ':']), more.join(" "))
        } else {
            head.to_owned()
        };
        (body, label.to_owned())
    } else {
        let body = plain(text);
        let (body, label) = reference(&body, label);
        (
            sentences(body).next().map_or(body, |s| s.0).to_owned(),
            label.to_owned(),
        )
    };
    let ask = Ask::new(body.trim_end_matches(['.', ':']), &label);
    (!ask.text.is_empty()).then_some(ask)
}

fn heading(line: &str) -> Option<bool> {
    let prefix = pattern!(r"^#{1,6}\s+");
    let title = plain(&prefix.replace(line, ""));
    let name = title.trim_matches(['_', '*', ':', ' ']);
    let for_you=pattern!(r"(?i)^(?:(?:[0-9]+|one|two|three|four|five|six)\s+)?(?:(?:open\s+)?questions(?:\s+for you)?|(?:decisions?|calls?|choices?)\s+(?:for you|needed(?: from you)?|i need(?: from you)?)|(?:needs? your|waiting on your)\s+(?:calls?|inputs?|decisions?)|i need your input)$").is_match(name);
    (for_you
        || prefix.is_match(line)
        || (!name.contains('?') && pattern!(r"^(?:\*\*.+?\*\*:?|__.+?__:?)$").is_match(line)))
    .then_some(for_you)
}

pub(super) fn asks(text: &str) -> Vec<Ask> {
    let mut marked_lines = BTreeMap::<usize, Vec<Ask>>::new();
    let mut paragraphs = VecDeque::<Vec<(usize, String)>>::new();
    let (mut for_you, mut gap, mut section) = (false, true, false);
    let mut last = None;
    let mut following = 0;
    for (index, raw) in lines(text).enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(['>', '|', '<']) {
            gap = true;
            continue;
        }
        if let Some(open) = heading(line) {
            for_you = open;
            last = None;
            gap = true;
            section = true;
            continue;
        }
        let (text, label, listed) = item(line);
        let nested = raw.trim_start() != raw;
        if text.starts_with(['❓', '❔']) || (for_you && listed && !nested) {
            if let Some(ask) = marked(text.trim_start_matches(['❓', '❔', ' ']), label) {
                marked_lines.insert(index, vec![ask]);
                last = Some(index);
                following = 0;
            }
        } else {
            if let Some(previous) = last {
                following += 1;
                let advice = plain(text);
                if following<=3 && let Some(m)=pattern!(r"(?i)^(?:(?:→|➡️?|=>)\s*|(?:recommend(?:ation|ed)?|my pick|my recommendation|suggest(?:ion|ed)?)\s*[:–-]\s*)").find(&advice) {
                    last=None;
                    if let Some((part,_))=sentences(&advice[m.end()..]).next(){
                        marked_lines.get_mut(&previous).unwrap()[0].recommendation=clip(part,200);
                        gap=true;continue
                    }
                }
            }
            if for_you && listed && nested {
                gap = true;
                continue;
            }
        }
        if paragraphs.is_empty() || section || (gap && !listed) {
            if paragraphs.len() == 2 {
                paragraphs.pop_front();
            }
            paragraphs.push_back(vec![]);
        }
        paragraphs.back_mut().unwrap().push((index, raw));
        gap = false;
        section = false;
    }
    for (index, raw) in paragraphs.into_iter().flatten() {
        if marked_lines.contains_key(&index) || raw.starts_with("    ") || raw.starts_with('\t') {
            continue;
        }
        let (text, label, listed) = item(raw.trim());
        let body = plain(text);
        let (body, label) = reference(&body, label);
        let found = questions(body);
        if !found.is_empty() {
            let asks = if listed || !label.is_empty() {
                vec![Ask::new(&found.join(" "), label)]
            } else {
                found.into_iter().map(|text| Ask::new(text, "")).collect()
            };
            marked_lines.insert(index, asks);
        }
    }
    // Deduplicate before truncating. A repeated label can carry a
    // recommendation from much earlier in a long reply.
    let mut unique = HashMap::<(bool, String), (usize, Ask)>::new();
    for (index, mut ask) in marked_lines.into_values().flatten().enumerate() {
        let unlabeled = ask.label.is_empty();
        let key = (
            unlabeled,
            if unlabeled { &ask.text } else { &ask.label }
                .chars()
                .default_case_fold()
                .collect(),
        );
        if let Some((_, old)) = unique.remove(&key)
            && old.text == ask.text
            && !old.recommendation.is_empty()
            && ask.recommendation.is_empty()
        {
            ask = old;
        }
        unique.insert(key, (index, ask));
    }
    let mut ordered: Vec<_> = unique.into_values().collect();
    ordered.sort_unstable_by_key(|(index, _)| *index);
    let skip = ordered.len().saturating_sub(6);
    ordered.into_iter().skip(skip).map(|(_, ask)| ask).collect()
}
