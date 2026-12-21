//! Shared Today configuration and descriptor-relative access to notes.
pub(crate) mod inbox;
use crate::host;
use anyhow::{Context, Result, ensure};
use rustix::fs::{CWD, Mode, OFlags, openat};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{ErrorKind, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
};

pub struct Settings {
    pub root: Option<PathBuf>,
    pub options: Value,
}

pub fn read(path: &Path, limit: u64) -> Result<String> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    read_file(file, limit)
}

pub fn read_at(folder: &File, name: &str, limit: u64) -> Result<String> {
    let fd = openat(
        folder,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    read_file(fd.into(), limit)
}

fn read_file(file: File, limit: u64) -> Result<String> {
    ensure!(file.metadata()?.is_file(), "Expected a regular notes file.");
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "This notes file is too large to display."
    );
    Ok(String::from_utf8(bytes)?)
}

pub(crate) fn config_directory() -> Result<PathBuf> {
    let home = host::home()?;
    let config = host::variable("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    let folder = if config.join("collie").exists() {
        "collie"
    } else {
        "rune-rex"
    };
    Ok(config.join(folder))
}

pub fn settings() -> Result<Settings> {
    let home = host::home()?;
    let options: Value = match read(&config_directory()?.join("today.json"), 65536) {
        Ok(raw) => serde_json::from_str(&raw)?,
        Err(err)
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
        {
            json!({})
        }
        Err(err) => return Err(err),
    };
    ensure!(
        options.is_object(),
        "Today settings must contain a JSON object."
    );
    let configured = match &options["notes_root"] {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        v => Some(PathBuf::from(
            v.as_str()
                .context("Set notes_root to an absolute path on the Rex host.")?,
        )),
    };
    let root = configured
        .or_else(|| host::variable("COLLIE_NOTES_DIR"))
        .map(|path| -> Result<_> {
            let path = path.strip_prefix("~").map(|s| home.join(s)).unwrap_or(path);
            ensure!(
                path.is_absolute() && path.is_dir(),
                "The configured notes directory is unavailable on the Rex host."
            );
            Ok(path.canonicalize()?)
        })
        .transpose()?;
    Ok(Settings { root, options })
}

pub fn folder(root: &Path, relative: &Path) -> Result<File> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    let mut fd = openat(CWD, root, flags, Mode::empty())?;
    for component in relative.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(name) => fd = openat(&fd, name, flags, Mode::empty())?,
            _ => anyhow::bail!("Expected a relative path inside notes."),
        }
    }
    Ok(fd.into())
}

pub(crate) fn scope(root: &Path) -> String {
    format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()))
}

pub(crate) fn scoped(expected: Option<&str>) -> Result<(PathBuf, Value)> {
    let Settings { root, options } = settings()?;
    let root = root
        .filter(|path| expected.is_some_and(|id| id == scope(path)))
        .context("The notes directory changed. Refresh Today before opening the source.")?;
    Ok((root, options))
}
