use super::Hook;
use crate::{commands, host};
use anyhow::Result;
use regex::Regex;
use rusqlite::params;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

fn texts<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|v| texts(v, out)),
        Value::Object(o) => o.values().for_each(|v| texts(v, out)),
        _ => (),
    }
}

fn page(name: &str, cwd: Option<&str>) -> Option<PathBuf> {
    if name.chars().count() > 4096 || name.contains('\0') {
        return None;
    }
    let path = if let Some(rest) = name.strip_prefix("~/") {
        host::home().ok()?.join(rest.trim_start_matches('/'))
    } else if Path::new(name).is_absolute() {
        PathBuf::from(name)
    } else {
        Path::new(cwd?).join(name)
    };
    if !path.is_absolute()
        || !matches!(
            path.extension()?.to_str()?.to_ascii_lowercase().as_str(),
            "html" | "htm"
        )
    {
        return None;
    }
    let resolved = path.canonicalize().ok()?;
    resolved.is_file().then_some(resolved)
}

impl Hook<'_> {
    pub(super) fn links(&self, agent: &str) -> Result<()> {
        let input = &self.payload["tool_input"];
        if self.tool == "Bash" {
            static CREATE: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"\bgh\b[^\n;&|]*?\bpr\s+(?:create|new)\b").unwrap());
            if !input["command"]
                .as_str()
                .is_some_and(|c| CREATE.is_match(c))
            {
                return Ok(());
            }
            let mut output = vec![];
            texts(&self.payload["tool_response"], &mut output);
            texts(&self.payload["error"], &mut output);
            let mut found = vec![];
            for line in output.into_iter().flat_map(str::lines).map(str::trim) {
                if line.starts_with("https://github.com/")
                    && !line.contains(['?', '#'])
                    && let Some(key) = commands::coordinate(line)
                    && !found.contains(&key)
                {
                    self.db.execute(
                        "INSERT OR IGNORE INTO review_links(pr,agent) VALUES(?,?)",
                        params![key, agent],
                    )?;
                    found.push(key);
                    if found.len() == 20 {
                        break;
                    }
                }
            }
            return Ok(());
        }
        if self.event != "PostToolUse" {
            return Ok(());
        }
        let mut names = vec![];
        match self.tool {
            "Write" | "Edit" | "MultiEdit" => names.extend(input["file_path"].as_str()),
            "apply_patch" => {
                static FILE: LazyLock<Regex> = LazyLock::new(|| {
                    Regex::new(r"(?m)^\*\*\* (?:Add File|Update File|Move to): (.+?)\s*$").unwrap()
                });
                let mut contents = vec![];
                texts(input, &mut contents);
                for text in contents {
                    names.extend(
                        FILE.captures_iter(text)
                            .map(|cap| cap.get(1).unwrap().as_str()),
                    );
                }
            }
            _ => return Ok(()),
        }
        let paths = names
            .into_iter()
            .filter_map(|n| page(n, self.payload["cwd"].as_str()));
        self.keep(agent, paths)
    }

    fn keep(&self, agent: &str, paths: impl Iterator<Item = PathBuf>) -> Result<()> {
        let now = jiff::Timestamp::now().as_millisecond();
        let mut changed = false;
        for path in paths {
            if let Some(path) = path.to_str() {
                self.db.execute(
                    "INSERT INTO task_pages(agent,path,created,seen) VALUES(?1,?2,?3,?3)
                    ON CONFLICT(agent,path) DO UPDATE SET seen=excluded.seen",
                    params![agent, path, now],
                )?;
                changed = true;
            }
        }
        if changed {
            self.db.execute("DELETE FROM task_pages WHERE agent=?1 AND path NOT IN
                (SELECT path FROM task_pages WHERE agent=?1 ORDER BY seen DESC, created DESC LIMIT 30)",[agent])?;
        }
        Ok(())
    }
}

impl Hook<'_> {
    pub(super) fn mentioned(&self, agent: &str, reply: &str) -> Result<()> {
        use percent_encoding::percent_decode_str;
        static URL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?i)file://(?:localhost)?(/[^\s<>"'\x60)\]]+)"#).unwrap()
        });
        static QUOTED: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)\x60([~/][^\x60\n]+?\.html?)\x60").unwrap());
        static BARE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"(?i)[~/][^\s<>"'\x60()\[\]]*\.html?"#).unwrap());
        let mut paths = Vec::new();
        let mut add = |name: &str| {
            if paths.len() < 30
                && let Some(path) = page(name, None)
                && !paths.contains(&path)
            {
                paths.push(path);
            }
        };
        for m in URL.captures_iter(reply) {
            add(
                &percent_decode_str(m[1].trim_end_matches(['.', ',', ';', ':']))
                    .decode_utf8_lossy(),
            )
        }
        for m in QUOTED.captures_iter(reply) {
            add(&m[1]);
        }
        for m in BARE.find_iter(reply) {
            if reply[..m.start()]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || "_/:.~\x60".contains(c))
                || reply[m.end()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric() || "_/".contains(c))
            {
                continue;
            }
            add(m.as_str());
        }
        self.keep(agent, paths.into_iter())
    }
}
