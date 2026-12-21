//! Recognize only an explicit request for one review. A pasted example or
//! a second conflicting target must leave the task's existing role alone.
use super::Hook;
use crate::{commands, review};
use anyhow::Result;
use rusqlite::params;
use std::collections::HashSet;

// The hook receives text, never a command to execute. Keep #7 literal and
// handle quoted focus text without shell expansion or comment processing.
fn words(line: &str) -> Option<Vec<String>> {
    let mut result = vec![];
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' if quote.is_none() => {
                if started {
                    result.push(std::mem::take(&mut word));
                    started = false
                }
                continue;
            }
            '\'' | '"' if quote.is_none() => quote = Some(c),
            _ if quote == Some(c) => quote = None,
            '\\' if quote != Some('\'') => {
                let escaped = chars.next()?;
                if quote == Some('"') && !matches!(escaped, '"' | '\\') {
                    word.push('\\')
                }
                word.push(escaped);
            }
            _ => word.push(c),
        }
        started = true;
    }
    if started {
        result.push(word);
    }
    quote.is_none().then_some(result)
}

fn parse(prompt: &str) -> Option<(Option<String>, u32)> {
    if prompt.chars().count() > 8192 {
        return None;
    }
    let (first, tail) = prompt.split_once('\n').unwrap_or((prompt, ""));
    let mut repository = None;
    let mut targets = vec![];
    if let Some(rest) = first.strip_prefix("Walk me through PR ") {
        targets.push(rest.split_whitespace().next()?.to_owned());
    } else {
        if !prompt.starts_with('/')
            || !tail.trim().is_empty()
            || !matches!(
                first.split_whitespace().next(),
                Some("/review-flow" | "/monitor-pr")
            )
        {
            return None;
        }
        let mut args = words(first)?.into_iter().skip(1);
        while let Some(token) = args.next() {
            let (name, inline) = token
                .split_once('=')
                .map_or((token.as_str(), None), |(key, v)| (key, Some(v)));
            if matches!(name, "--repo" | "--focus" | "--depth") {
                let value = inline.map(str::to_owned).or_else(|| args.next())?;
                if value.is_empty() || (name == "--depth" && value.starts_with('-')) {
                    return None;
                }
                if name == "--repo" {
                    if repository.is_some() || value.starts_with("https://") {
                        return None;
                    }
                    commands::coordinate(&format!("{value}#1"))?;
                    repository = Some(value.to_ascii_lowercase());
                }
            } else if token.starts_with('-') {
                return None;
            } else {
                targets.push(token)
            }
        }
    }
    let mut number = None;
    for token in targets {
        let text = token
            .trim_end_matches(['.', ','])
            .trim_matches(['\x60', '<', '>']);
        let bare = text.strip_prefix('#').unwrap_or(text);
        let value = if !bare.is_empty()
            && !bare.starts_with('0')
            && bare.bytes().all(|b| b.is_ascii_digit())
        {
            bare.parse::<u32>().ok()?
        } else {
            let key = commands::coordinate(text)?;
            let (repo, n) = key.split_once('#')?;
            if repository.as_ref().is_some_and(|r| r != repo) {
                return None;
            }
            repository = Some(repo.to_owned());
            n.parse().ok()?
        };
        if value > i32::MAX as u32 || number.is_some_and(|n| n != value) {
            return None;
        }
        number = Some(value);
    }
    if repository
        .as_ref()
        .is_some_and(|r| matches!(r.rsplit('/').next(), Some("." | "..")))
    {
        return None;
    }
    Some((repository, number?))
}

impl Hook<'_> {
    pub(super) fn link_review_prompt(&self, agent: &str) -> Result<()> {
        let Some((repo, number)) = self.payload["prompt"].as_str().and_then(parse) else {
            return Ok(());
        };
        let key = if let Some(repo) = repo {
            format!("{repo}#{number}")
        } else {
            let mut candidates = self
                .db
                .prepare("SELECT DISTINCT pr FROM active_waits WHERE pr LIKE ? LIMIT 2")?
                .query_map([format!("%#{number}")], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()?;
            if candidates.len() > 1 {
                return Ok(());
            }
            candidates.extend(review::cache::matches(self.root, number).unwrap_or_default());
            if candidates.len() != 1 {
                return Ok(());
            }
            candidates.into_iter().next().unwrap()
        };
        self.db.execute(
            "UPDATE agent_sessions SET review_pr=? WHERE id=?",
            params![key, agent],
        )?;
        self.db.execute(
            "INSERT OR IGNORE INTO review_links(pr,agent) VALUES(?,?)",
            params![key, agent],
        )?;
        Ok(())
    }
}
