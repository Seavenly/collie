//! Short-lived clipboard PNGs for live Rex panes. Hold the directory descriptor
//! across accounting, pruning and creation. Ignore unrelated and linked files.
use crate::{Service, commands, rex, snapshot};
use anyhow::{Context, Result, ensure};
use axum::{
    Json,
    body::Body,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use rustix::{
    fs::{self, AtFlags, Mode, OFlags},
    io::Errno,
    process::getuid,
};
use serde_json::json;
use std::{
    fs::File,
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;

const MIB: u64 = 1024 * 1024;
const INVALID: &str = "Expected a PNG clipboard image under 16 MiB.";
const PRIVATE: &str = "The Rex clipboard image folder must be private.";
static UPLOADS: Semaphore = Semaphore::const_new(3);
static STORAGE: Mutex<()> = Mutex::new(());

fn validate(data: &[u8]) -> Result<()> {
    ensure!(
        (33..=16 * MIB as usize).contains(&data.len())
            && data.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR"),
        INVALID
    );
    let width = u32::from_be_bytes(data[16..20].try_into()?);
    let height = u32::from_be_bytes(data[20..24].try_into()?);
    ensure!(
        (1..=64 * MIB).contains(&(u64::from(width) * u64::from(height))),
        "The clipboard image dimensions are out of range."
    );
    Ok(())
}

fn managed(name: &str) -> bool {
    if let Some((id, ext)) = name
        .strip_prefix("collie-file-")
        .and_then(|n| n.split_once('.'))
    {
        return commands::valid(id) && valid_extension(ext);
    }
    name.strip_prefix("collie-image-")
        .or_else(|| name.strip_prefix("rune-image-"))
        .and_then(|s| s.strip_suffix(".png"))
        .is_some_and(commands::valid)
}

fn prune(dir: &File) -> Result<(usize, u64)> {
    let meta = dir.metadata()?;
    ensure!(
        meta.uid() == getuid().as_raw() && meta.mode() & 0o077 == 0,
        PRIVATE
    );
    let cutoff = jiff::Timestamp::now().as_second() - 86400;
    let (mut count, mut size) = (0, 0u64);
    for entry in fs::Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if !name.to_str().is_ok_and(managed) {
            continue;
        }
        let stat = match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => continue,
            other => other?,
        };
        if stat.st_uid != getuid().as_raw()
            || fs::FileType::from_raw_mode(stat.st_mode) != fs::FileType::RegularFile
        {
            continue;
        }
        if stat.st_mtime <= cutoff {
            match fs::unlinkat(dir, name, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => (),
                Err(e) => return Err(e.into()),
            }
        } else {
            count += 1;
            size = size.saturating_add(stat.st_size as u64);
        }
    }
    Ok((count, size))
}

fn folder(path: &Path) -> rustix::io::Result<File> {
    fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
}

/// The transcript is untrusted. Only open a single managed PNG relative to
/// our private directory, and check the opened file before reading any bytes.
pub(crate) fn preview_image(root: &Path, reference: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    let folder_path = std::path::absolute(root)?.join("clipboard-images");
    let path = Path::new(reference);
    let name = path.file_name().and_then(|n| n.to_str()).context(INVALID)?;
    ensure!(
        path.parent() == Some(folder_path.as_path())
            && name.starts_with("collie-image-")
            && managed(name),
        INVALID
    );
    let dir = folder(&folder_path)?;
    let meta = dir.metadata()?;
    ensure!(
        meta.uid() == getuid().as_raw() && meta.mode() & 0o077 == 0,
        PRIVATE
    );
    let file = File::from(fs::openat(
        &dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == getuid().as_raw()
            && meta.mode() & 0o077 == 0
            && meta.len() <= 16 * MIB
            && meta.mtime() > jiff::Timestamp::now().as_second() - 86400,
        INVALID
    );
    let mut data = Vec::new();
    file.take(16 * MIB + 1).read_to_end(&mut data)?;
    validate(&data)?;
    Ok(data)
}

fn save(root: &Path, data: &[u8]) -> Result<PathBuf> {
    validate(data)?;
    store(root, data, None)
}

fn valid_extension(ext: &str) -> bool {
    (1..=12).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn store(root: &Path, data: &[u8], ext: Option<&str>) -> Result<PathBuf> {
    ensure!(
        (1..=16 * MIB as usize).contains(&data.len()),
        "Invalid file size"
    );
    ensure!(ext.is_none_or(valid_extension), "Invalid file type");
    let _guard = STORAGE.lock().unwrap();
    let path = std::path::absolute(root)?.join("clipboard-images");
    match fs::mkdir(&path, Mode::RWXU) {
        Ok(()) | Err(Errno::EXIST) => (),
        Err(e) => return Err(e.into()),
    }
    let dir = folder(&path).context(PRIVATE)?;
    let (count, size) = prune(&dir)?;
    let space = fs::fstatvfs(&dir)?;
    let free = space.f_bavail.saturating_mul(space.f_frsize);
    let length = data.len() as u64;
    ensure!(
        count < 128 && size <= 64 * MIB - length && free >= 64 * MIB + length,
        "The Rex clipboard image folder is out of space."
    );
    let id = uuid::Uuid::new_v4().simple();
    let name = match ext {
        Some(ext) => format!("collie-file-{id}.{ext}"),
        None => format!("collie-image-{id}.png"),
    };
    let mut file = File::from(fs::openat(
        &dir,
        name.as_str(),
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    if let Err(error) = file.write_all(data) {
        let _ = fs::unlinkat(&dir, name.as_str(), AtFlags::empty());
        return Err(error.into());
    }
    Ok(path.join(name))
}

pub(super) fn start(root: Arc<PathBuf>) {
    let root = Arc::downgrade(&root);
    tokio::spawn(async move {
        while let Some(state) = root.upgrade() {
            let _ = tokio::task::spawn_blocking(move || {
                let Ok(_guard) = STORAGE.lock() else {
                    return;
                };
                if let Ok(dir) = folder(&state.join("clipboard-images"))
                    && let Err(err) = prune(&dir)
                {
                    eprintln!("Clipboard expiry failed: {err}");
                }
            })
            .await;
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    });
}

async fn upload(root: Arc<PathBuf>, request: Request) -> Result<PathBuf> {
    let mut target = json!({});
    let query = request.uri().query().unwrap_or_default();
    ensure!(
        query.split('&').count() == 2,
        "A Rex session and block are required."
    );
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        target[key.as_ref()] = json!(value);
    }
    let session = rex::target("session", target["session"].as_str())?;
    let block = rex::target("block", target["block"].as_str())?;
    let headers = request.headers();
    let ext = if request.uri().path() == "/v1/terminals/draft-file" {
        Some(
            headers
                .get("collie-extension")
                .and_then(|s| s.to_str().ok())
                .filter(|e| valid_extension(e))
                .context("Invalid attachment extension")?
                .to_owned(),
        )
    } else {
        None
    };
    let length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| (1..=16 * MIB as usize).contains(n))
        .context(INVALID)?;
    ensure!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case(if ext.is_some() {
                "application/octet-stream"
            } else {
                "image/png"
            })),
        INVALID
    );
    let _permit = UPLOADS
        .try_acquire()
        .context("Clipboard uploads are busy. Try again shortly.")?;
    let process = rex::call(
        "com.superlogical.terminal.process",
        json!({"session_id":session,"block_id":block,"args":{}}),
    )
    .await?;
    ensure!(
        process.is_object() && process["last_exit"].is_null(),
        "The Rex terminal has exited."
    );
    // Keep accepting a progressing cellular upload, but bound both idle
    // time and total time holding one of the three upload slots.
    let data = tokio::time::timeout(
        Duration::from_secs(120),
        read_image(request.into_body(), length, Duration::from_secs(15)),
    )
    .await
    .context("Image upload took too long. Try a smaller image.")??;
    tokio::task::spawn_blocking(move || match ext {
        Some(ext) => store(&root, &data, Some(&ext)),
        None => save(&root, &data),
    })
    .await?
}

async fn read_image(body: Body, length: usize, idle: Duration) -> Result<Vec<u8>> {
    let mut stream = body.into_data_stream();
    let mut data = Vec::new();
    let incomplete = "The clipboard image transfer was incomplete.";
    loop {
        let next = tokio::time::timeout(idle, stream.next())
            .await
            .context("Image upload stalled. Check the connection and try again.")?;
        let Some(chunk) = next else { break };
        let chunk = chunk.context(incomplete)?;
        ensure!(chunk.len() <= length - data.len(), INVALID);
        data.extend_from_slice(&chunk);
    }
    ensure!(data.len() == length, incomplete);
    Ok(data)
}

pub(super) async fn handle(service: &Service, request: Request) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(match upload(service.root.clone(), request).await {
        Ok(path) => (
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"path":path})),
        )
            .into_response(),
        Err(e) => snapshot::error(StatusCode::CONFLICT, &e.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs as disk,
        os::unix::fs::{PermissionsExt, symlink},
        time::SystemTime,
    };

    #[tokio::test]
    async fn image_upload_limits_idle_time_and_declared_size() {
        let idle = Duration::from_secs(1);
        let chunks = futures_util::stream::iter([Ok::<_, std::io::Error>("ab"), Ok("c")]);
        assert_eq!(
            read_image(Body::from_stream(chunks), 3, idle)
                .await
                .unwrap(),
            b"abc"
        );
        assert!(read_image(Body::from("ab"), 3, idle).await.is_err());
        assert!(read_image(Body::from("abcd"), 3, idle).await.is_err());
        let stalled = futures_util::stream::pending::<std::io::Result<String>>();
        assert!(
            read_image(Body::from_stream(stalled), 3, Duration::from_millis(10))
                .await
                .unwrap_err()
                .to_string()
                .contains("stalled")
        );
    }

    #[tokio::test]
    async fn startup_expires_only_owned_images_without_an_upload() {
        let home = tempfile::tempdir().unwrap();
        let root = Arc::new(home.path().to_owned());
        let dir = root.join("clipboard-images");
        disk::create_dir(&dir).unwrap();
        disk::set_permissions(&dir, disk::Permissions::from_mode(0o700)).unwrap();
        let image = |prefix: &str| {
            dir.join(format!(
                "{prefix}-image-{}.png",
                uuid::Uuid::new_v4().simple()
            ))
        };
        let expired = image("collie");
        let legacy = image("rune");
        let unrelated = image("other");
        let link = image("collie");
        symlink(&unrelated, &link).unwrap();
        for path in [&expired, &legacy, &unrelated] {
            File::create(path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(10))
                .unwrap();
        }
        let recent = image("collie");
        File::create(&recent).unwrap();
        start(root.clone());
        tokio::time::timeout(Duration::from_secs(3), async {
            while expired.exists() || legacy.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(unrelated.exists() && recent.exists() && link.is_symlink());
    }
}
