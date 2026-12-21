//! Shared version-one cache for the polling service, hooks and rollback.
use super::{config, github::Linked};
use crate::commands;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Default)]
pub(super) struct Cache {
    pub version: u32,
    pub key: String,
    pub attempted: i64,
    pub updated: Option<i64>,
    pub repositories: BTreeMap<String, Vec<Value>>,
    pub errors: Vec<String>,
    #[serde(default)]
    pub search_limits: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub linked: Vec<Value>,
}

impl Cache {
    pub fn load(root: &Path, settings: &config::Settings) -> Option<Self> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(root.join("review-feed.json"))
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > LIMIT {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > LIMIT {
            return None;
        }
        let value: Value = serde_json::from_slice(&bytes).ok()?;
        value.get("updated")?;
        let mut data: Self = serde_json::from_value(value).ok()?;
        if data.version != 1 || data.key != settings.feed_key {
            return None;
        }
        data.repositories
            .retain(|k, _| settings.repositories.contains(k));
        data.search_limits
            .retain(|k, _| settings.repositories.contains(k));
        if data
            .repositories
            .values()
            .flatten()
            .any(|r| !r["updated"].is_string())
            || !data.linked.iter().all(Value::is_object)
        {
            return None;
        }
        data.linked
            .retain(|r| r["updated"].is_string() && r["key"].is_string());
        Some(data)
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() as u64 <= LIMIT {
            let mut file = tempfile::Builder::new()
                .prefix(".review-feed-")
                .tempfile_in(root)?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            file.persist(root.join("review-feed.json"))?;
        }
        Ok(())
    }

    pub fn linked_rows(&self) -> Linked {
        self.linked
            .iter()
            .filter_map(|v| Some((v["key"].as_str()?.to_owned(), v.clone())))
            .collect()
    }
}

pub(crate) fn matches(root: &Path, number: u32) -> Option<Vec<String>> {
    let settings = config::load().ok()?;
    let data = Cache::load(root, &settings)?;
    let mut result = vec![];
    for repo in settings.repositories {
        for row in data.repositories.get(&repo).into_iter().flatten() {
            if row["number"] == number {
                result.push(format!("{repo}#{number}"));
            }
        }
    }
    let suffix = format!("#{number}");
    for row in data.linked {
        if let Some(input) = row["key"].as_str()
            && input.ends_with(&suffix)
            && !input.starts_with("https://")
            && let Some(key) = commands::coordinate(input)
        {
            result.push(key);
        }
    }
    Some(result)
}
