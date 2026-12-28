//! Usage history, in its own database next to the workspace so its schema
//! moves on its own. It holds numbers only: token counts, costs, spend
//! readings, and where collection reached. Never prompts, replies or paths
//! beyond the session files' own checkpoints.
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::Path, time::Duration};

const SCHEMA: i64 = 1;

pub(super) fn open(root: &Path) -> Result<Connection> {
    let db = Connection::open(root.join("usage.sqlite3"))?;
    db.busy_timeout(Duration::from_secs(10))?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    match version {
        0 => {
            db.execute_batch(
                "BEGIN;
                CREATE TABLE state(key TEXT PRIMARY KEY, value INTEGER NOT NULL);
                CREATE TABLE notes(key TEXT PRIMARY KEY, value TEXT NOT NULL);
                -- The last spend reading of each billing period, per account.
                CREATE TABLE readings(
                    provider TEXT NOT NULL, account TEXT NOT NULL,
                    period_start INTEGER NOT NULL, period_end INTEGER NOT NULL,
                    captured_at INTEGER NOT NULL, used REAL NOT NULL, lim REAL NOT NULL,
                    unit TEXT NOT NULL, PRIMARY KEY(provider, account, period_start));
                -- What Collie's own sessions used, by local day. Input is
                -- uncached input; cost is in millionths of a credit (Codex) or
                -- of a list-price dollar (Claude).
                CREATE TABLE tokens(
                    provider TEXT NOT NULL, account TEXT NOT NULL, agent TEXT NOT NULL,
                    day TEXT NOT NULL, model TEXT NOT NULL, effort TEXT NOT NULL,
                    speed TEXT NOT NULL, input INTEGER NOT NULL, cached INTEGER NOT NULL,
                    cache_write INTEGER NOT NULL, output INTEGER NOT NULL, cost INTEGER NOT NULL,
                    PRIMARY KEY(provider, account, agent, day, model, effort, speed));
                CREATE TABLE agents(
                    provider TEXT NOT NULL, agent TEXT NOT NULL, title TEXT NOT NULL,
                    repo TEXT NOT NULL, PRIMARY KEY(provider, agent));
                -- Account-wide tokens by day, where the provider reports them.
                CREATE TABLE account_days(
                    provider TEXT NOT NULL, account TEXT NOT NULL, day TEXT NOT NULL,
                    tokens INTEGER NOT NULL, PRIMARY KEY(provider, account, day));
                -- Codex reports a thread's usage so far; the change since the
                -- last reading is what the thread used in between.
                CREATE TABLE codex_threads(
                    thread TEXT NOT NULL, model TEXT NOT NULL, effort TEXT NOT NULL,
                    speed TEXT NOT NULL, input INTEGER NOT NULL, cached INTEGER NOT NULL,
                    output INTEGER NOT NULL, credits INTEGER NOT NULL,
                    PRIMARY KEY(thread, model, effort, speed));
                CREATE TABLE codex_polls(thread TEXT PRIMARY KEY, modified INTEGER NOT NULL);
                CREATE TABLE claude_files(
                    path TEXT PRIMARY KEY, offset INTEGER NOT NULL, modified INTEGER NOT NULL);
                CREATE TABLE claude_seen(message TEXT PRIMARY KEY, at INTEGER NOT NULL);
                PRAGMA user_version = 1;
                COMMIT;",
            )?;
        }
        SCHEMA => {}
        _ => bail!("Unsupported usage history schema {version}, expected {SCHEMA}"),
    }
    // Additive so older servers can still open the history on rollback.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS codex_task_days(
            agent TEXT NOT NULL, day TEXT NOT NULL, tokens INTEGER NOT NULL,
            PRIMARY KEY(agent, day));",
    )?;
    Ok(db)
}

pub(super) fn state(db: &Connection, key: &str) -> Result<Option<i64>> {
    Ok(db
        .query_row("SELECT value FROM state WHERE key = ?", [key], |r| r.get(0))
        .optional()?)
}

pub(super) fn set_state(db: &Connection, key: &str, value: i64) -> Result<()> {
    db.execute(
        "INSERT INTO state VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// The first time `key` is asked for, it is set to `now`.
pub(super) fn since(db: &Connection, key: &str, now: i64) -> Result<i64> {
    db.execute(
        "INSERT INTO state VALUES (?1, ?2) ON CONFLICT(key) DO NOTHING",
        params![key, now],
    )?;
    Ok(state(db, key)?.unwrap_or(now))
}

pub(super) fn note(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT value FROM notes WHERE key = ?", [key], |r| r.get(0))
        .optional()?)
}

pub(super) fn set_note(db: &Connection, key: &str, value: Option<&str>) -> Result<()> {
    match value {
        Some(value) => db.execute(
            "INSERT INTO notes VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?,
        None => db.execute("DELETE FROM notes WHERE key = ?", [key])?,
    };
    Ok(())
}

pub(super) struct Reading<'a> {
    pub provider: &'a str,
    pub account: &'a str,
    pub period: (i64, i64),
    pub captured_at: i64,
    pub used: f64,
    pub limit: f64,
    pub unit: &'a str,
}

/// Keep the newest reading of each billing period.
pub(super) fn record_reading(db: &Connection, r: &Reading) -> Result<()> {
    db.execute(
        "INSERT INTO readings VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(provider, account, period_start) DO UPDATE SET
            period_end = excluded.period_end, captured_at = excluded.captured_at,
            used = excluded.used, lim = excluded.lim, unit = excluded.unit
        WHERE excluded.captured_at >= readings.captured_at",
        params![
            r.provider,
            r.account,
            r.period.0,
            r.period.1,
            r.captured_at,
            r.used,
            r.limit,
            r.unit
        ],
    )?;
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Tokens {
    pub input: i64,
    pub cached: i64,
    pub cache_write: i64,
    pub output: i64,
    pub cost: i64,
}

impl Tokens {
    pub fn total(&self) -> i64 {
        self.input + self.cached + self.cache_write + self.output
    }
    pub fn is_empty(&self) -> bool {
        self.total() == 0 && self.cost == 0
    }
}

pub(super) struct Use<'a> {
    pub provider: &'a str,
    pub account: &'a str,
    pub agent: &'a str,
    pub day: &'a str,
    pub model: &'a str,
    pub effort: &'a str,
    pub speed: &'a str,
}

pub(super) fn add(db: &Connection, key: &Use, t: &Tokens) -> Result<()> {
    if t.is_empty() {
        return Ok(());
    }
    db.execute(
        "INSERT INTO tokens VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
        ON CONFLICT(provider, account, agent, day, model, effort, speed) DO UPDATE SET
            input = input + excluded.input, cached = cached + excluded.cached,
            cache_write = cache_write + excluded.cache_write,
            output = output + excluded.output, cost = cost + excluded.cost",
        params![
            key.provider,
            key.account,
            key.agent,
            key.day,
            key.model,
            key.effort,
            key.speed,
            t.input,
            t.cached,
            t.cache_write,
            t.output,
            t.cost
        ],
    )?;
    Ok(())
}

pub(super) fn name_agent(
    db: &Connection,
    provider: &str,
    agent: &str,
    title: &str,
    repo: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO agents VALUES (?1, ?2, ?3, ?4) ON CONFLICT(provider, agent)
        DO UPDATE SET title = excluded.title, repo = excluded.repo",
        params![provider, agent, title, repo],
    )?;
    Ok(())
}

pub(super) fn account_day(
    db: &Connection,
    provider: &str,
    account: &str,
    day: &str,
    tokens: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO account_days VALUES (?1, ?2, ?3, ?4) ON CONFLICT(provider, account, day)
        DO UPDATE SET tokens = excluded.tokens",
        params![provider, account, day, tokens],
    )?;
    Ok(())
}
