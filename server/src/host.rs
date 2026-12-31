//! Host-side paths shared by the service and commands invoked by agent hooks.
use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    env,
    fs::{self, DirBuilder},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

// Resolve old launchd, systemd and agent settings at the point of use.
// An explicit empty value can disable a setting such as push credentials.
fn configured(key: &str) -> Option<std::ffi::OsString> {
    env::var_os(key)
        .or_else(|| env::var_os(format!("COLLIE_HQ_{}", key.strip_prefix("COLLIE_SERVER_")?)))
        .or_else(|| env::var_os(format!("RUNE_HQ_{}", key.strip_prefix("COLLIE_SERVER_")?)))
        .or_else(|| env::var_os(format!("RUNE_REX_{}", key.strip_prefix("COLLIE_")?)))
        .filter(|v| !v.is_empty())
}

pub fn variable(key: &str) -> Option<PathBuf> {
    configured(key).map(PathBuf::from)
}

pub fn setting(key: &str) -> Option<String> {
    configured(key)?.into_string().ok()
}

pub fn home() -> Result<PathBuf> {
    variable("HOME").context("Missing home directory")
}

/// The directory to name in `key` for a provider started with `config`, or
/// None when `config` is the provider's default directory. Claude Code reads
/// its global settings, including user-scoped MCP servers, from ~/.claude.json
/// only while CLAUDE_CONFIG_DIR is unset, so callers remove the variable when
/// this returns None.
pub fn provider_config(key: &str, config: &Path) -> Result<Option<PathBuf>> {
    let name = if key == "CLAUDE_CONFIG_DIR" {
        ".claude"
    } else {
        ".codex"
    };
    let default = home()?.join(name);
    let resolve = |p: &Path| p.canonicalize().or_else(|_| std::path::absolute(p));
    Ok((resolve(config)? != resolve(&default)?).then(|| config.to_owned()))
}

/// This executable's resolved path. Linux reports it resolved through
/// /proc/self/exe. macOS reports the path it was started through, such as
/// the ~/.local/bin symlink, so resolve it there too. Callers find files
/// beside the binary in its own release.
pub fn current_exe() -> Result<PathBuf> {
    let exe = env::current_exe()?;
    Ok(exe.canonicalize().unwrap_or(exe))
}

pub fn create(path: &Path) -> Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    Ok(())
}

pub fn state() -> Result<PathBuf> {
    // The workspace has historically used the first nonempty path.
    // Keep an empty override from moving an existing database.
    if let Some(path) = [
        "COLLIE_SERVER_STATE",
        "COLLIE_HQ_STATE",
        "RUNE_HQ_STATE",
        "RUNE_REX_HQ_STATE",
    ]
    .into_iter()
    .find_map(|key| env::var_os(key).filter(|v| !v.is_empty()))
    {
        return Ok(path.into());
    }
    let parent = variable("XDG_STATE_HOME").unwrap_or(home()?.join(".local/state"));
    let root = parent.join("collie/server");
    if !root.exists() {
        for old in ["collie-hq", "rune-rex-hq"].map(|name| parent.join(name)) {
            anyhow::ensure!(
                !old.is_dir(),
                "Run the Collie Server installer to migrate the existing workspace first."
            );
        }
    }
    create(&root)?;
    Ok(root)
}

pub fn executable(name: &str) -> Option<PathBuf> {
    use rustix::fs::{Access, access};
    let home = home().ok()?;
    let mise = variable("MISE_DATA_DIR").unwrap_or_else(|| {
        variable("XDG_DATA_HOME")
            .unwrap_or_else(|| home.join(".local/share"))
            .join("mise")
    });
    let shim = mise.join("shims").join(name);
    let path = env::var_os("PATH").unwrap_or_default();
    let mut candidates: Vec<_> = env::split_paths(&path).map(|dir| dir.join(name)).collect();
    candidates.push(home.join(".local/bin").join(name));
    if matches!(name, "codex" | "claude") {
        candidates.insert(0, shim);
    } else {
        candidates.push(shim);
    }
    candidates
        .into_iter()
        .find(|p| p.is_file() && access(p, Access::EXEC_OK).is_ok())
        .and_then(|p| std::path::absolute(p).ok())
}

pub fn random_hex<const N: usize>() -> Result<String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn prepare() -> Result<PathBuf> {
    use std::io::Write;
    let root = state()?;
    let mut db = crate::database::initialize(&root)?;
    crate::database::verify(&db)?;
    crate::terminal::decisions::batch::initialize(&mut db)?;
    let token = root.join("token");
    if !token.try_exists()? {
        let mut pending = tempfile::NamedTempFile::new_in(&root)?;
        writeln!(pending, "{}", random_hex::<32>()?)?;
        pending.as_file().sync_all()?;
        if let Err(err) = pending.persist_noclobber(&token)
            && err.error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(err.into());
        }
    }
    Ok(root.canonicalize()?)
}

// Compatibility with json.dumps(ensure_ascii=True) for persisted identities.
pub(crate) fn ascii_json(compact: &str) -> Result<String> {
    use std::fmt::Write;
    let mut ascii = String::with_capacity(compact.len());
    for unit in compact.encode_utf16() {
        if unit < 127 {
            ascii.push(unit as u8 as char)
        } else {
            write!(ascii, "\\u{unit:04x}")?;
        }
    }
    Ok(ascii)
}

// json.dumps(sort_keys=True) includes spaces between fields and values.
// Do not replace punctuation inside the shell commands themselves.
pub(crate) fn shape(value: &Value) -> String {
    match value {
        Value::Array(a) => format!("[{}]", a.iter().map(shape).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", Value::String(k.clone()), shape(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => value.to_string(),
    }
}

pub(crate) fn legacy_json(value: &Value) -> Result<String> {
    ascii_json(&shape(value))
}

pub(crate) fn legacy_digest(value: &Value) -> Result<String> {
    use sha2::{Digest, Sha256};
    Ok(format!(
        "{:x}",
        Sha256::digest(legacy_json(value)?.as_bytes())
    ))
}

/// First use may race the service, a publish and an offline CLI invocation.
/// Install a complete ID without overwriting another process's winner.
pub(crate) fn reference_id(root: &Path) -> Result<String> {
    use std::io::Write;
    let file = root.join("reference-host");
    if !file.try_exists()? {
        let alphabet = b"abcdefghijklmnopqrstuvwxyz0123456789";
        let mut id = String::new();
        while id.len() < 4 {
            let mut byte = [0];
            getrandom::fill(&mut byte)?;
            if byte[0] < 252 {
                id.push(alphabet[(byte[0] % 36) as usize] as char);
            }
        }
        let mut pending = tempfile::NamedTempFile::new_in(root)?;
        pending.write_all(id.as_bytes())?;
        pending.as_file().sync_all()?;
        if let Err(error) = pending.persist_noclobber(&file)
            && error.error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
    }
    let value = fs::read_to_string(file)?;
    anyhow::ensure!(
        collie_protocol::reference::valid_host(&value),
        "Invalid Collie reference host"
    );
    Ok(value)
}
