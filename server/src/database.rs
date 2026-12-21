//! Startup handles first use and one-time migrations. Readers and writers
//! must only open an existing database with the supported schema.
mod migration;
use anyhow::{Result, ensure};
pub(crate) use migration::{check_upgrade, verify};
use rusqlite::{Connection, OpenFlags};
use std::{path::Path, time::Duration};

const SCHEMA: i64 = 11;
pub const RETENTION: i64 = 7 * 86400;

pub fn open(root: &Path, flags: OpenFlags) -> Result<Connection> {
    let db = Connection::open_with_flags(root.join("attention.sqlite3"), flags)?;
    db.busy_timeout(Duration::from_secs(10))?;
    Ok(db)
}

pub fn check(db: &Connection) -> Result<()> {
    let version = version(db)?;
    ensure!(
        version == SCHEMA,
        "Unsupported workspace schema {version}, expected {SCHEMA}"
    );
    Ok(())
}

pub fn reply_batch(key: &str) -> Option<&str> {
    if !key.starts_with("reply:") {
        return None;
    }
    let (end, _) = key.match_indices(':').nth(3)?;
    Some(&key[..=end])
}

// Retain one idle reader and its prepared statements per workload. Concurrent
// requests never wait behind another reader doing filesystem or archive work.
// Cache connections only, never transactions or previous query results.
#[derive(Default)]
pub struct Reader(std::sync::Mutex<Option<(u64, u64, Connection)>>);

impl Reader {
    pub fn with<T>(
        &self,
        root: &Path,
        read: impl FnOnce(&mut Connection) -> Result<T>,
    ) -> Result<T> {
        use std::os::unix::fs::MetadataExt;
        let file = root.join("attention.sqlite3").metadata()?;
        let idle = self.0.lock().unwrap().take();
        let mut db = match idle {
            Some((dev, ino, conn)) if dev == file.dev() && ino == file.ino() => conn,
            _ => open(root, OpenFlags::SQLITE_OPEN_READ_ONLY)?,
        };
        let value = read(&mut db)?;
        if db.is_autocommit() {
            *self.0.lock().unwrap() = Some((file.dev(), file.ino(), db));
        }
        Ok(value)
    }
}

// Only explicit startup and local commands may initialize or upgrade state.
// Recheck under the writer lock so simultaneous hooks share one migration.
pub fn initialize(root: &Path) -> Result<Connection> {
    crate::host::create(root)?;
    let mut db = open(
        root,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )?;
    ensure_current(&mut db)?;
    Ok(db)
}

fn version(db: &Connection) -> Result<i64> {
    Ok(db.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

fn ensure_current(db: &mut Connection) -> Result<()> {
    let current = version(db)?;
    ensure!(
        current <= SCHEMA,
        "Unsupported workspace schema {current}, expected {SCHEMA}"
    );
    if current < SCHEMA {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        match version(&tx)? {
            SCHEMA => (),
            0 if !tx.prepare("SELECT 1 FROM sqlite_schema")?.exists([])? => {
                tx.execute_batch(include_str!("schema.sql"))?;
            }
            old => migration::upgrade(&tx, old)?,
        }
        check(&tx)?;
        tx.commit()?;
    }
    Ok(())
}

pub(crate) async fn with_connection<T: Send + 'static>(
    root: &Path,
    operation: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
) -> Result<T> {
    let root = root.to_owned();
    tokio::task::spawn_blocking(move || {
        let db = open(&root, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        check(&db)?;
        operation(&db)
    })
    .await?
}
