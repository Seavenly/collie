//! Token counts from the Claude Code sessions Collie started, read from their
//! session logs. Only each reply's model, effort, speed, token counts and time
//! are read; message content is skipped without being kept.
use super::store::{self, Tokens, Use};
use anyhow::Result;
use rusqlite::Connection;
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// A reply longer than this is skipped; usage records are far smaller.
const LINE: u64 = 32 * 1024 * 1024;
/// Claude Code keeps session logs for about 30 days. Replies older than this
/// that appear later, as in a copied session, were counted or predate Collie.
pub(super) const RECENT: i64 = 35 * 86400;

/// List prices in dollars per million tokens: input, output, cache read.
/// Cache writes cost 1.25x input for five minutes and 2x for an hour.
fn price(model: &str) -> Option<(f64, f64, f64)> {
    const PRICES: [(&str, (f64, f64, f64)); 16] = [
        ("fable-5-2", (8.0, 40.0, 0.2)),
        ("mythos-5-2", (8.0, 40.0, 0.2)),
        ("fable-5-1", (10.0, 50.0, 1.0)),
        ("mythos-5-1", (10.0, 50.0, 1.0)),
        ("fable-5", (10.0, 50.0, 1.0)),
        ("opus-5-5", (4.0, 20.0, 0.2)),
        ("opus-5", (5.0, 25.0, 0.5)),
        ("opus-4-8", (5.0, 25.0, 0.5)),
        ("opus-4-7", (5.0, 25.0, 0.5)),
        ("opus-4-6", (5.0, 25.0, 0.5)),
        ("sonnet-5-5", (2.0, 10.0, 0.1)),
        ("sonnet-5", (2.0, 10.0, 0.2)),
        ("sonnet-4-6", (3.0, 15.0, 0.3)),
        ("sonnet-4-5", (3.0, 15.0, 0.3)),
        ("haiku-5-5", (0.1, 0.5, 0.01)),
        ("haiku-4-5", (1.0, 5.0, 0.1)),
    ];
    // "claude-haiku-4-5-20251001" and "claude-opus-5-5[1m]" price as their model.
    let mut model = model.strip_prefix("claude-").unwrap_or(model);
    if let Some(at) = model.find('[') {
        model = &model[..at];
    }
    if let Some((name, date)) = model.rsplit_once('-')
        && date.len() == 8
        && date.bytes().all(|b| b.is_ascii_digit())
    {
        model = name;
    }
    PRICES
        .iter()
        .find(|(name, _)| *name == model)
        .map(|(_, price)| *price)
}

#[derive(Deserialize, Default)]
struct Creation {
    ephemeral_5m_input_tokens: Option<i64>,
    ephemeral_1h_input_tokens: Option<i64>,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<i64>,
    cache_creation_input_tokens: Option<i64>,
    cache_read_input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    speed: Option<String>,
    cache_creation: Option<Creation>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Record {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    effort: Option<String>,
    message: Option<Message>,
}

/// One reply's tokens and list-price cost in millionths of a dollar.
fn tokens(model: &str, usage: &Usage, fast: bool) -> Tokens {
    let n = |v: Option<i64>| v.unwrap_or(0).max(0);
    let write = n(usage.cache_creation_input_tokens);
    let creation = usage.cache_creation.as_ref();
    let hour = creation
        .map_or(0, |c| n(c.ephemeral_1h_input_tokens))
        .min(write);
    let minutes = creation
        .and_then(|c| c.ephemeral_5m_input_tokens)
        .map_or(write - hour, |m| m.max(0).min(write - hour));
    let mut t = Tokens {
        input: n(usage.input_tokens),
        cached: n(usage.cache_read_input_tokens),
        cache_write: write,
        output: n(usage.output_tokens),
        cost: 0,
    };
    if let Some((input, output, read)) = price(model) {
        let scale = if fast { 2.0 } else { 1.0 };
        let dollars = t.input as f64 * input
            + t.output as f64 * output
            + t.cached as f64 * read
            + minutes as f64 * input * 1.25
            + (write - minutes) as f64 * input * 2.0;
        // Dollars per million tokens times tokens is millionths of a dollar.
        t.cost = (dollars * scale).round() as i64;
    }
    t
}

/// The session logs of the given Claude sessions: each session's own log and
/// its subagents' logs.
pub(super) fn files(
    config: &Path,
    agents: &HashMap<String, (String, String)>,
) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let Ok(projects) = fs::read_dir(config.join("projects")) else {
        return found;
    };
    for project in projects.flatten() {
        let Ok(entries) = fs::read_dir(project.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(id) = name.strip_suffix(".jsonl") else {
                continue;
            };
            if !agents.contains_key(id) {
                continue;
            }
            found.push((id.to_owned(), entry.path()));
            if let Ok(subagents) = fs::read_dir(project.path().join(id).join("subagents")) {
                for log in subagents.flatten() {
                    if log
                        .file_name()
                        .to_str()
                        .is_some_and(|n| n.ends_with(".jsonl"))
                    {
                        found.push((id.to_owned(), log.path()));
                    }
                }
            }
        }
    }
    found
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct Outcome {
    pub counted: usize,
    /// Replies that looked like usage records but could not be read.
    pub unreadable: usize,
}

fn modified(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as i64)
}

pub(super) struct Scope<'a> {
    pub account: &'a str,
    /// Replies before this time are not counted.
    pub since: i64,
    pub zone: &'a jiff::tz::TimeZone,
}

/// Read what a log added since its checkpoint and count each reply once.
pub(super) fn read(
    db: &mut Connection,
    agent: &str,
    path: &Path,
    scope: &Scope,
) -> Result<Outcome> {
    let mut outcome = Outcome::default();
    let key = path.to_string_lossy();
    let mut file = fs::File::open(path)?;
    let meta = file.metadata()?;
    let (mut offset, seen): (u64, i64) = db
        .query_row(
            "SELECT offset, modified FROM claude_files WHERE path = ?",
            [&key],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)),
        )
        .unwrap_or((0, 0));
    if meta.len() == offset && modified(&meta) == seen {
        return Ok(outcome);
    }
    if meta.len() < offset {
        // Rewritten: read again; replies already counted are skipped.
        offset = 0;
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::new(file);
    let tx = db.transaction()?;
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = (&mut reader).take(LINE).read_until(b'\n', &mut line)?;
        if size == 0 || line.last() != Some(&b'\n') {
            if size as u64 == LINE {
                // Too long to be a usage record: skip to its end.
                offset += size as u64;
                let mut rest = Vec::new();
                offset += reader.read_until(b'\n', &mut rest)? as u64;
                continue;
            }
            // A partial line is read again once it is complete.
            break;
        }
        offset += size as u64;
        if !line.windows(11).any(|w| w == b"\"assistant\"") {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Record>(&line) else {
            outcome.unreadable += 1;
            continue;
        };
        if record.kind.as_deref() != Some("assistant") {
            continue;
        }
        let Some(message) = record.message else {
            outcome.unreadable += 1;
            continue;
        };
        let (Some(id), Some(model), Some(usage)) = (message.id, message.model, message.usage)
        else {
            outcome.unreadable += 1;
            continue;
        };
        if model.starts_with('<') {
            // Claude Code's own placeholder replies use no tokens.
            continue;
        }
        let Some(at) = record
            .timestamp
            .as_deref()
            .and_then(|t| t.parse::<jiff::Timestamp>().ok())
        else {
            outcome.unreadable += 1;
            continue;
        };
        if at.as_second() < scope.since {
            continue;
        }
        if tx.execute(
            "INSERT INTO claude_seen VALUES (?1, ?2) ON CONFLICT(message) DO NOTHING",
            rusqlite::params![id, at.as_second()],
        )? == 0
        {
            continue;
        }
        let speed = usage.speed.clone().unwrap_or_default();
        let t = tokens(&model, &usage, speed == "fast");
        let day = at.to_zoned(scope.zone.clone()).date().to_string();
        let effort = record.effort.unwrap_or_default();
        store::add(
            &tx,
            &Use {
                provider: "claude",
                account: scope.account,
                agent,
                day: &day,
                model: &model,
                effort: &effort,
                speed: &speed,
            },
            &t,
        )?;
        outcome.counted += 1;
    }
    if outcome.unreadable > 0 && outcome.counted == 0 {
        // Keep the checkpoint so a Collie that reads the new format counts them.
        return Ok(outcome);
    }
    tx.execute(
        "INSERT INTO claude_files VALUES (?1, ?2, ?3) ON CONFLICT(path)
        DO UPDATE SET offset = excluded.offset, modified = excluded.modified",
        rusqlite::params![key, offset as i64, modified(&meta)],
    )?;
    tx.commit()?;
    Ok(outcome)
}

/// The signed-in Claude account, for counting it once across hosts.
pub(super) fn account_id(config: Option<PathBuf>, home: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct State {
        #[serde(rename = "oauthAccount")]
        account: Option<Account>,
    }
    #[derive(Deserialize)]
    struct Account {
        #[serde(rename = "organizationUuid")]
        organization: Option<String>,
        #[serde(rename = "accountUuid")]
        account: Option<String>,
    }
    let path = config.map_or(home.join(".claude.json"), |c| c.join(".claude.json"));
    let mut raw = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(64 * 1024 * 1024)
        .read_to_end(&mut raw)
        .ok()?;
    let account = serde_json::from_slice::<State>(&raw).ok()?.account?;
    match (account.organization, account.account) {
        (None, None) => None,
        (organization, account) => Some(format!(
            "{}/{}",
            organization.unwrap_or_default(),
            account.unwrap_or_default()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_prices_match_the_model_without_its_date_or_context() {
        assert_eq!(price("claude-opus-5-5"), Some((4.0, 20.0, 0.2)));
        assert_eq!(price("claude-opus-5"), Some((5.0, 25.0, 0.5)));
        assert_eq!(price("claude-opus-5-5[1m]"), Some((4.0, 20.0, 0.2)));
        assert_eq!(price("claude-haiku-4-5-20251001"), Some((1.0, 5.0, 0.1)));
        assert_eq!(price("claude-sonnet-5-5"), Some((2.0, 10.0, 0.1)));
        assert_eq!(price("some-other-model"), None);
    }

    #[test]
    fn a_reply_costs_its_list_price_with_cache_writes_by_duration() {
        let usage: Usage = serde_json::from_value(serde_json::json!({
            "input_tokens": 1000, "output_tokens": 100, "cache_read_input_tokens": 10_000,
            "cache_creation_input_tokens": 300,
            "cache_creation": {"ephemeral_5m_input_tokens": 100, "ephemeral_1h_input_tokens": 200},
        }))
        .unwrap();
        let t = tokens("claude-opus-5-5", &usage, false);
        assert_eq!(
            (t.input, t.cached, t.cache_write, t.output),
            (1000, 10_000, 300, 100)
        );
        // 1000*4 + 100*20 + 10000*0.2 + 100*4*1.25 + 200*4*2
        assert_eq!(t.cost, 4000 + 2000 + 2000 + 500 + 1600);
        assert_eq!(tokens("claude-opus-5-5", &usage, true).cost, 2 * t.cost);
        assert_eq!(tokens("unknown", &usage, false).cost, 0);
    }

    fn reply(id: &str, at: &str, output: i64) -> String {
        format!(
            "{}\n",
            serde_json::json!({
                "type": "assistant", "timestamp": at, "effort": "high",
                "message": {"id": id, "model": "claude-sonnet-5-5", "content": [{"type": "text", "text": "not kept"}],
                    "usage": {"input_tokens": 10, "output_tokens": output, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}},
            })
        )
    }

    #[test]
    fn logs_are_read_from_their_checkpoint_and_count_each_reply_once() {
        let root = tempfile::tempdir().unwrap();
        let mut db = store::open(root.path()).unwrap();
        let zone = jiff::tz::TimeZone::UTC;
        let since = "2031-01-05T00:00:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_second();
        let scope = Scope {
            account: "acct",
            since,
            zone: &zone,
        };
        let log = root.path().join("s1.jsonl");
        // A reply before collection began, one written in two records, a
        // user line, and a reply still being written.
        let partial = reply("m3", "2031-01-05T10:00:02Z", 7);
        std::fs::write(
            &log,
            [
                reply("m0", "2031-01-04T23:59:59Z", 1),
                reply("m1", "2031-01-05T10:00:00Z", 5),
                reply("m1", "2031-01-05T10:00:00Z", 5),
                "{\"type\":\"user\",\"message\":{\"content\":\"assistant\"}}\n".into(),
                reply("m2", "2031-01-05T10:00:01Z", 3),
                partial[..20].into(),
            ]
            .concat(),
        )
        .unwrap();
        assert_eq!(
            read(&mut db, "s1", &log, &scope).unwrap(),
            Outcome {
                counted: 2,
                unreadable: 0
            }
        );
        // The rest of the partial reply, and a copy of m1 in another log.
        let mut file = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        std::io::Write::write_all(&mut file, partial[20..].as_bytes()).unwrap();
        assert_eq!(read(&mut db, "s1", &log, &scope).unwrap().counted, 1);
        assert_eq!(read(&mut db, "s1", &log, &scope).unwrap().counted, 0);
        let copy = root.path().join("s2.jsonl");
        std::fs::write(&copy, reply("m1", "2031-01-05T10:00:00Z", 5)).unwrap();
        assert_eq!(read(&mut db, "s2", &copy, &scope).unwrap().counted, 0);
        let (output, input): (i64, i64) = db
            .query_row(
                "SELECT SUM(output), SUM(input) FROM tokens WHERE day = '2031-01-05'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((output, input), (15, 30));
        // A log in a format Collie can't read keeps its checkpoint.
        let changed = root.path().join("s3.jsonl");
        std::fs::write(
            &changed,
            "{\"type\":\"assistant\",\"message\":{\"id\":\"m9\",\"tokens\":{}}}\n",
        )
        .unwrap();
        assert_eq!(
            read(&mut db, "s3", &changed, &scope).unwrap(),
            Outcome {
                counted: 0,
                unreadable: 1
            }
        );
        assert_eq!(read(&mut db, "s3", &changed, &scope).unwrap().unreadable, 1);
    }
}
