//! The same private SQLite registry is shared with old installations.
use super::{Device, LEASE};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

impl Device {
    pub fn parse(data: &Value, binding: &str, project: &str, now: i64) -> Result<Self> {
        ensure!(data["project"] == project, "Firebase project mismatch");
        let token = data["token"]
            .as_str()
            .filter(|t| {
                (20..=4096).contains(&t.len())
                    && t.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_:.-".contains(&b))
            })
            .context("Invalid push token")?;
        let encoded = data["secret"]
            .as_str()
            .filter(|s| s.len() == 44)
            .context("Invalid push key")?;
        let mut secret = zeroize::Zeroizing::new([0u8; 32]);
        ensure!(
            STANDARD.decode_slice(encoded, &mut *secret).ok() == Some(32),
            "Invalid push key"
        );
        Ok(Self {
            binding: binding.to_owned(),
            token: token.to_owned(),
            secret,
            registered: now,
            health: data["health"] == true,
        })
    }
}

pub fn init(path: &Path) -> Result<()> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    ensure!(file.metadata()?.is_file(), "Invalid push storage");
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    open(path)?.execute_batch(
        "CREATE TABLE IF NOT EXISTS devices(
        binding TEXT PRIMARY KEY, token TEXT NOT NULL UNIQUE, secret BLOB NOT NULL,
        registered INTEGER NOT NULL, expires INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS health_opt_in(binding TEXT PRIMARY KEY)",
    )?;
    Ok(())
}

fn open(path: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?)
}

pub fn save(path: &Path, device: &Device) -> Result<()> {
    let mut db = open(path)?;
    let tx = db.transaction()?;
    tx.execute(
        "DELETE FROM devices WHERE expires<=? OR (token=? AND binding<>?)",
        params![device.registered, device.token, device.binding],
    )?;
    tx.execute("INSERT INTO devices(binding,token,secret,registered,expires) VALUES(?,?,?,?,?)
        ON CONFLICT(binding) DO UPDATE SET token=excluded.token,secret=excluded.secret,expires=excluded.expires",
        params![device.binding,device.token,&device.secret[..],device.registered,device.registered+LEASE])?;
    tx.execute(
        "DELETE FROM health_opt_in WHERE binding NOT IN (SELECT binding FROM devices) OR binding=?",
        [&device.binding],
    )?;
    if device.health {
        tx.execute("INSERT INTO health_opt_in VALUES(?)", [&device.binding])?;
    }
    tx.commit()?;
    Ok(())
}

pub fn remove(path: &Path, binding: &str, token: Option<&str>) -> Result<()> {
    open(path)?.execute(
        "DELETE FROM devices WHERE binding=?1 AND (?2 IS NULL OR token=?2)",
        params![binding, token],
    )?;
    Ok(())
}

pub fn active(path: &Path, now: i64) -> Result<HashMap<String, i64>> {
    let db = open(path)?;
    let mut stmt =
        db.prepare("SELECT binding,registered FROM devices WHERE expires>? AND length(secret)=32")?;
    let rows = stmt.query_map([now], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn destination(path: &Path, binding: &str, now: i64) -> Result<Option<Device>> {
    Ok(open(path)?.query_row(
        "SELECT token,secret,registered,binding IN (SELECT binding FROM health_opt_in) FROM devices WHERE binding=? AND expires>? AND length(secret)=32",
        params![binding,now], |row| Ok(Device {
            binding: binding.to_owned(),
            token: row.get(0)?,
            secret: zeroize::Zeroizing::new(row.get(1)?),
            registered: row.get(2)?,
            health: row.get(3)?,
        })
    ).optional()?)
}
