//! Disjoint tiers. A completed source bucket is merged once and removed in
//! the same transaction. This retains extrema and weights partial buckets.
use anyhow::{Result, ensure};
use collie_protocol::health::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::{collections::BTreeMap, path::Path, time::Duration};

const AGE: [i64; 4] = [3600, 86400, 604800, 2592000];
const WIDTH: [i64; 4] = [5, 30, 60, 300];
const MAX_EVENTS: usize = 128;
#[derive(Default, Clone, Copy, Debug)]
struct Stat {
    lo: u32,
    hi: u32,
    sum: u64,
    n: u32,
}
impl Stat {
    fn merge(&mut self, b: Self) {
        if b.n == 0 {
            return;
        }
        if self.n == 0 {
            *self = b;
            return;
        }
        self.lo = self.lo.min(b.lo);
        self.hi = self.hi.max(b.hi);
        self.sum += b.sum;
        self.n += b.n;
    }
    fn triple(self) -> Option<[u32; 3]> {
        (self.n > 0).then(|| {
            [
                self.lo,
                ((self.sum + self.n as u64 / 2) / self.n as u64) as u32,
                self.hi,
            ]
        })
    }
}
#[derive(Default)]
struct Bucket([Stat; METRICS]);
impl Bucket {
    fn merge(&mut self, other: Self) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            a.merge(b)
        }
    }
    fn raw(s: &Sample) -> Self {
        Self(s.values.map(|v| {
            v.map_or(Stat::default(), |x| Stat {
                lo: x,
                hi: x,
                sum: x as u64,
                n: 1,
            })
        }))
    }
    // Only present fields cost space. Counts never exceed 60 in storage.
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for v in self.0 {
            out.push(v.n as u8);
            if v.n > 0 {
                out.extend(v.lo.to_le_bytes());
            }
            if v.n > 1 {
                out.extend(v.hi.to_le_bytes());
                out.extend(v.sum.to_le_bytes());
            }
        }
        out
    }
    fn decode(mut bytes: &[u8]) -> Result<Self> {
        let mut out = Self::default();
        for v in &mut out.0 {
            let n = bytes
                .first()
                .copied()
                .ok_or_else(|| anyhow::anyhow!("short health record"))?;
            bytes = &bytes[1..];
            ensure!(
                n <= 60
                    && bytes.len()
                        >= match n {
                            0 => 0,
                            1 => 4,
                            _ => 16,
                        },
                "invalid health record"
            );
            if n == 0 {
                continue;
            }
            let lo = u32::from_le_bytes(bytes[..4].try_into()?);
            bytes = &bytes[4..];
            *v = Stat {
                lo,
                hi: lo,
                sum: lo as u64,
                n: n as u32,
            };
            if n > 1 {
                v.hi = u32::from_le_bytes(bytes[..4].try_into()?);
                v.sum = u64::from_le_bytes(bytes[4..12].try_into()?);
                ensure!(
                    v.sum <= v.hi as u64 * n as u64 && v.sum >= v.lo as u64 * n as u64,
                    "invalid aggregate"
                );
                bytes = &bytes[12..];
            }
        }
        ensure!(bytes.is_empty(), "unexpected record length");
        Ok(out)
    }
}
pub struct Store {
    db: Connection,
    minute: Option<i64>,
    buffer: Vec<(i64, Bucket)>,
}
impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        // SQLite NOFOLLOW checks every path component, including macOS /var.
        // Resolve only the state directory so both opens still reject a linked file.
        let path = root.canonicalize()?.join("health.sqlite3");
        use rusqlite::OpenFlags;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        ensure!(file.metadata()?.is_file(), "invalid health database");
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_millis(250))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
          PRAGMA wal_autocheckpoint=128; PRAGMA journal_size_limit=524288;
          CREATE TABLE IF NOT EXISTS readings(t INTEGER PRIMARY KEY, tier INTEGER NOT NULL, data BLOB NOT NULL);
          CREATE INDEX IF NOT EXISTS by_tier ON readings(tier,t);
          CREATE TABLE IF NOT EXISTS events(t INTEGER NOT NULL, kind TEXT NOT NULL,PRIMARY KEY(t,kind)) WITHOUT ROWID;
          CREATE TABLE IF NOT EXISTS state(id INTEGER PRIMARY KEY, json TEXT NOT NULL);")?;
        Ok(Self {
            db,
            minute: None,
            buffer: Vec::new(),
        })
    }
    pub fn state(&self) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT json FROM state WHERE id=1", [], |row| row.get(0))
            .optional()?)
    }
    pub fn record(&mut self, s: &Sample, events: &[Kind], state: Option<&str>) -> Result<()> {
        let t = s.at / 5 * 5;
        // Keep the most recent half-minute immediately queryable without
        // writing a new WAL page on every tick. Incident transitions flush now.
        self.buffer.retain(|(at, _)| *at < t);
        self.buffer.push((t, Bucket::raw(s)));
        if self.buffer.len() < 6
            && state.is_none()
            && events.is_empty()
            && self.minute == Some(t / 60)
            && t - self.buffer[0].0 < 30
        {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        for (at, bucket) in &self.buffer {
            tx.execute(
                "INSERT OR REPLACE INTO readings VALUES(?,0,?)",
                params![at, bucket.encode()],
            )?;
        }
        if self.minute != Some(t / 60) {
            tx.execute(
                "DELETE FROM readings WHERE t<? OR t>?",
                params![t - AGE[3], t],
            )?;
            tx.execute(
                "DELETE FROM events WHERE t<? OR t>?",
                params![t - AGE[3], s.at],
            )?;
            for tier in 0..3 {
                let width = WIDTH[tier + 1];
                let end = (t - AGE[tier]) / width * width;
                let mut buckets = BTreeMap::<i64, Bucket>::new();
                {
                    let mut stmt =
                        tx.prepare("SELECT t,data FROM readings WHERE t<? AND tier=?")?;
                    let mut rows = stmt.query(params![end, tier])?;
                    while let Some(row) = rows.next()? {
                        let at = row.get::<_, i64>(0)?;
                        buckets
                            .entry(at / width * width)
                            .or_default()
                            .merge(Bucket::decode(row.get_ref(1)?.as_blob()?)?);
                    }
                }
                if !buckets.is_empty() {
                    tx.execute(
                        "DELETE FROM readings WHERE t<? AND tier=?",
                        params![end, tier],
                    )?;
                    for (at, b) in buckets {
                        tx.execute(
                            "INSERT INTO readings VALUES(?,?,?)",
                            params![at, tier + 1, b.encode()],
                        )?;
                    }
                }
            }
        }

        for kind in events {
            tx.execute(
                "INSERT OR IGNORE INTO events VALUES(?,?)",
                params![s.at, serde_json::to_string(kind)?],
            )?;
        }
        if let Some(state) = state {
            tx.execute("INSERT OR REPLACE INTO state VALUES(1,?)", [state])?;
        }
        tx.commit()?;
        self.buffer.clear();
        self.minute = Some(t / 60);
        Ok(())
    }
    pub fn range(&self, now: i64, index: usize) -> Result<History> {
        let step = STEPS[index] as i64;
        let start = now - RANGES[index] as i64;
        let mut stmt = self
            .db
            .prepare("SELECT t,data FROM readings WHERE t BETWEEN ? AND ? ORDER BY t")?;
        let mut rows = stmt.query(params![start, now])?;
        let mut groups = BTreeMap::<i64, Bucket>::new();
        while let Some(row) = rows.next()? {
            let t = row.get::<_, i64>(0)?;
            groups
                .entry(t / step * step)
                .or_default()
                .merge(Bucket::decode(row.get_ref(1)?.as_blob()?)?);
        }
        for (t, b) in &self.buffer {
            if (start..=now).contains(t) {
                groups
                    .entry(t / step * step)
                    .or_default()
                    .merge(Bucket(b.0));
            }
        }
        let points = groups
            .into_iter()
            .map(|(t, b)| Point(t, b.0.map(Stat::triple)))
            .collect();
        let mut stmt = self
            .db
            .prepare("SELECT t,kind FROM events WHERE t BETWEEN ? AND ? ORDER BY t DESC LIMIT ?")?;
        let mut rows = stmt.query(params![start, now, MAX_EVENTS + 1])?;
        let mut events = vec![];
        while let Some(row) = rows.next()? {
            events.push(Event {
                at: row.get(0)?,
                kind: serde_json::from_str(row.get_ref(1)?.as_str()?)?,
            });
        }
        let truncated = events.len() > MAX_EVENTS;
        events.truncate(MAX_EVENTS);
        Ok(History {
            points,
            events,
            truncated,
        })
    }
}
