//! Keep the same event identity as foreground attention, including the oldest
//! card ID for a grouped reply. Only project fields the Android client needs.
use super::{TTL, devices};
use crate::{database, projection};
use anyhow::Result;
use regex::Regex;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::LazyLock,
};

fn excerpt(text: &str, limit: usize) -> String {
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\([^)]+\)").unwrap());
    let text = LINK
        .replace_all(text, "$1")
        .replace("**", "")
        .replace('`', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.chars().count() <= limit {
        return text;
    }
    format!(
        "{}…",
        text.chars().take(limit - 1).collect::<String>().trim_end()
    )
}

struct Event {
    at: i64,
    fields: Value,
}

fn events(db: &Connection) -> Result<HashMap<String, Event>> {
    let mut result = HashMap::new();
    let mut stmt = db.prepare_cached(
        "SELECT s.id,s.title,s.provider,s.cwd,a.revision,coalesce(a.changed_at,0),
        coalesce(p.prompt,''),coalesce(p.reply,'')
        FROM agent_sessions s JOIN agent_activity a ON a.agent=s.id
        LEFT JOIN push_previews p ON p.agent=s.id AND p.revision=a.revision
        WHERE s.archived_at IS NULL AND NOT s.background_viewer AND a.phase='done'",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id = format!(
            "done-{}-{}",
            row.get::<_, String>(0)?,
            row.get::<_, i64>(4)?
        );
        let mut provider = row.get::<_, String>(2)?.to_ascii_lowercase();
        if let Some(first) = provider.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        let title = format!("{provider} finished · {}", row.get::<_, String>(1)?);
        let reply = row.get::<_, String>(7)?;
        let mut fields = json!({"title":excerpt(&title,100)});
        if !reply.is_empty() {
            fields["reply"] = excerpt(&reply, 260).into();
            fields["prompt"] = excerpt(&row.get::<_, String>(6)?, 120).into();
            let cwd = row.get::<_, String>(3)?;
            fields["space"] = excerpt(
                cwd.trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or_default(),
                48,
            )
            .into();
        }
        result.insert(
            id,
            Event {
                at: row.get(5)?,
                fields,
            },
        );
    }
    for item in projection::notifications::alerts(db)? {
        if !item["dismissed"].is_null() {
            continue;
        }
        let eligible = match item["source"].as_str() {
            Some("agent") => item["question"].as_str().is_some_and(|q| !q.is_empty()),
            Some("wait") => item["target"].is_object(),
            _ => false,
        };
        if eligible
            && let (Some(id), Some(at), Some(title)) = (
                item["id"].as_str(),
                item["at"].as_i64(),
                item["title"].as_str(),
            )
        {
            let title: String = title.chars().take(120).collect();
            result.insert(
                id.to_owned(),
                Event {
                    at,
                    fields: json!({"title":title}),
                },
            );
        }
    }
    Ok(result)
}

pub type Pair = (String, String);
struct Pending {
    event: Event,
    due: i64,
    attempts: u32,
}

pub struct Delivery {
    pub pair: Pair,
    pub fields: Value,
    pub at: i64,
    pub attempt: u32,
}

pub struct Watch {
    db: Connection,
    registry: PathBuf,
    previous: Option<HashSet<String>>,
    version: Option<i64>,
    prune_at: i64,
    pending: HashMap<Pair, Pending>,
    pub(super) health: Vec<(collie_protocol::health::Kind, i64)>,
}

impl Watch {
    pub fn new(root: &Path, registry: PathBuf, now: i64) -> Result<Self> {
        let db = database::open(root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        database::check(&db)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS push_previews(
            agent TEXT PRIMARY KEY,revision INTEGER,prompt TEXT,reply TEXT,updated INTEGER)",
        )?;
        let mut watch = Self {
            db,
            registry,
            previous: None,
            version: None,
            prune_at: 0,
            pending: HashMap::new(),
            health: Vec::new(),
        };
        watch.scan(now)?;
        Ok(watch)
    }

    pub fn scan(&mut self, now: i64) -> Result<Vec<Delivery>> {
        if now >= self.prune_at {
            self.db
                .execute("DELETE FROM push_previews WHERE updated<?", [now - 86400])?;
            self.prune_at = now + 3600;
        }
        let version = self
            .db
            .pragma_query_value(None, "data_version", |row| row.get::<_, i64>(0))?;
        if Some(version) == self.version && self.pending.is_empty() && self.health.is_empty() {
            return Ok(vec![]);
        }
        let devices = devices::active(&self.registry, now)?;
        if Some(version) != self.version {
            let tx = self.db.transaction()?;
            database::check(&tx)?;
            let latest = events(&tx)?;
            tx.commit()?;
            if let Some(prev) = &self.previous {
                for (id, event) in &latest {
                    if prev.contains(id) || now.saturating_sub(event.at) >= TTL {
                        continue;
                    }
                    for (binding, _) in devices.iter().filter(|(_, since)| **since <= event.at) {
                        self.pending.insert(
                            (binding.clone(), id.clone()),
                            Pending {
                                event: Event {
                                    at: event.at,
                                    fields: event.fields.clone(),
                                },
                                due: now,
                                attempts: 0,
                            },
                        );
                    }
                }
            }
            self.previous = Some(latest.into_keys().collect());
            self.version = Some(version);
        }
        for (kind, at) in self.health.drain(..) {
            use collie_protocol::health::Kind;
            let (code, recovered) = match kind {
                Kind::Disk => ("disk", false),
                Kind::DiskRecovered => ("disk", true),
                Kind::Memory => ("memory", false),
                Kind::MemoryRecovered => ("memory", true),
                Kind::BuildPressure => ("build", false),
                Kind::BuildRecovered => ("build", true),
                Kind::Oom => ("oom", false),
                _ => continue,
            };
            let prefix = format!("health-{code}-");
            if recovered {
                self.pending.retain(|(_, id), _| !id.starts_with(&prefix));
                continue;
            }
            let id = format!("{prefix}{at}");
            let title = kind.label();
            for (binding, _) in devices.iter().filter(|(_, since)| **since <= at) {
                self.pending.insert(
                    (binding.clone(), id.clone()),
                    Pending {
                        event: Event {
                            at,
                            fields: json!({"title":title}),
                        },
                        due: now,
                        attempts: 0,
                    },
                );
            }
        }
        let mut deliveries = vec![];
        self.pending.retain(|pair, item| {
            let Some(&registered) = devices.get(&pair.0) else {
                return false;
            };
            if !pair.1.starts_with("health-")
                && !self
                    .previous
                    .as_ref()
                    .is_some_and(|ids| ids.contains(&pair.1))
                || registered > item.event.at
                || now.saturating_sub(item.event.at) >= TTL
            {
                return false;
            }
            if item.due <= now {
                deliveries.push(Delivery {
                    pair: pair.clone(),
                    at: item.event.at,
                    fields: item.event.fields.clone(),
                    attempt: item.attempts + 1,
                });
            }
            true
        });
        Ok(deliveries)
    }

    pub fn retry(&mut self, pair: &Pair, now: i64) {
        if let Some(item) = self.pending.get_mut(pair) {
            item.due = now + (5i64 << item.attempts.min(4)).min(60);
            item.attempts += 1;
        }
    }

    pub fn finish(&mut self, pair: &Pair) {
        self.pending.remove(pair);
    }
}
