//! Preview bounded content or save an explicitly selected file from Rex.
use super::*;
use crate::protocol::connect_socket;
use anyhow::{bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use image::{ImageFormat, ImageReader};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::AsyncWriteExt;
use tokio_tungstenite::tungstenite::Message;

mod saved;
pub use saved::Saved;

const LIMIT: u64 = 8 * 1024 * 1024;
pub enum Content {
    Text(String),
    Image {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}
pub enum Response {
    SaveOnly(u64),
    Saved(String),
    Unchanged,
    Loaded(Option<String>, Content, u64),
}
#[derive(Debug)]
pub struct Save {
    pub expected_size: u64,
    pub destination: rune::FileHandle,
    pub received: Arc<AtomicU64>,
}

#[derive(Debug)]
pub struct Request {
    pub save: Option<Save>,
    pub path: String,
    pub version: Option<String>,
    pub saved: Option<Saved>,
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Content> {
    if matches!(
        image::guess_format(&bytes),
        Ok(ImageFormat::Png | ImageFormat::Jpeg)
    ) {
        let reader = || ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format();
        let (w, h) = reader()?.into_dimensions()?;
        ensure!(
            w > 0 && h > 0 && w <= 16384 && h <= 16384 && u64::from(w) * u64::from(h) <= 12_000_000,
            "Image dimensions exceed the preview limit."
        );
        let mut source = reader()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(96 * 1024 * 1024);
        source.limits(limits);
        let mut img = source.decode()?;
        if w.max(h) > 2048 {
            img = img.thumbnail(2048, 2048);
        }
        Ok(Content::Image {
            width: img.width(),
            height: img.height(),
            rgba: img.into_rgba8().into_raw(),
        })
    } else {
        ensure!(
            bytes.len() <= 256 * 1024,
            "Text previews are limited to 256 KiB."
        );
        let text = String::from_utf8(bytes.to_vec())
            .map_err(|_| anyhow::anyhow!("Choose UTF-8 text, PNG or JPEG."))?;
        ensure!(!text.contains('\0'), "Binary files cannot be previewed.");
        Ok(Content::Text(text))
    }
}

// Stage downloads on disk so a disconnect, cancellation or size mismatch
// cannot truncate a previously saved file. Only previews allocate by size.
async fn transfer(
    endpoint: &Endpoint,
    ticket: &str,
    size: u64,
    mut output: Option<(&mut tokio::fs::File, &AtomicU64)>,
) -> Result<Vec<u8>> {
    let ticket = URL_SAFE_NO_PAD.decode(ticket)?;
    ensure!(ticket.len() == 16, "Invalid ticket.");
    let mut socket = connect_socket(endpoint, "/api/data", "rex.data.bytes.v1").await?;
    let mut hello = vec![1];
    hello.extend(ticket);
    socket.send(Message::Binary(hello.into())).await?;
    let mut data = if output.is_none() {
        Vec::with_capacity(size as usize)
    } else {
        Vec::new()
    };
    let mut received = 0u64;
    let mut welcome = false;
    while let Some(frame) = socket.next().await {
        match frame? {
            Message::Ping(_) => socket.flush().await?,
            Message::Pong(_) => (),
            Message::Binary(msg) if !welcome => {
                ensure!(
                    msg.len() == 32 && msg[0] == 0x81,
                    "Rex declined the download."
                );
                welcome = true;
            }
            Message::Binary(msg) if msg.is_empty() => {
                ensure!(received == size, "File changed during download.");
                return Ok(data);
            }
            Message::Binary(msg) => {
                ensure!(
                    msg.len() as u64 <= size - received,
                    "File grew during download."
                );
                received += msg.len() as u64;
                if let Some((file, progress)) = &mut output {
                    file.write_all(&msg).await?;
                    progress.store(received, Ordering::Relaxed);
                } else {
                    data.extend_from_slice(&msg);
                }
            }
            _ => bail!("Incomplete download."),
        }
    }
    bail!("Connection closed during download.")
}

fn previewable(path: &str, size: u64) -> bool {
    let extension = std::path::Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "apk" | "aab" | "ipa" | "dmg" | "pkg" | "exe" | "msi" | "deb" | "rpm" | "zip" | "tar"
        | "gz" | "xz" | "bz2" | "7z" | "rar" | "zst" | "jar" | "bin" | "pdf" | "docx" | "xlsx"
        | "pptx" | "mp4" | "mp3" | "mov" | "wav" => false,
        "png" | "jpg" | "jpeg" => size <= LIMIT,
        _ => size <= 256 * 1024,
    }
}

pub(super) async fn read(endpoint: &Endpoint, target: &Target, req: Request) -> Result<Response> {
    ensure!(
        req.path.starts_with('/')
            && !req.path.starts_with("//")
            && !req.path.chars().any(char::is_control),
        "Choose an absolute Rex file path."
    );
    let mut backend = Backend::connect_reader(endpoint).await?;
    backend.attach(&target.session).await?;
    let mut args = json!({"path":req.path,"ref":format!("download:{}",uuid::Uuid::new_v4())});
    if req.save.is_some() {
        ensure!(
            req.saved.is_none() && req.version.is_none(),
            "Choose a download destination first."
        );
    }
    let saved = req.saved.clone();
    let path = req.path.clone();
    let cached = if let Some(store) = saved {
        tokio::task::spawn_blocking(move || store.lookup(&path)).await?
    } else {
        None
    };
    let validator = cached.as_ref().map(|(tag, _)| tag).or(req.version.as_ref());
    if let Some(version) = validator {
        args["if_none_match"] = json!(version);
    }
    let answer = backend
        .terminal_call(target, "download_begin", args)
        .await
        .map_err(|_| {
            anyhow::anyhow!("Rex couldn't open this file. Check the path and server version.")
        })?;
    if answer["not_modified"] == true && validator.is_some() {
        if let Some((tag, bytes)) = cached {
            return tokio::task::spawn_blocking(move || {
                let content = decode(&bytes)?;
                if let Some(store) = req.saved {
                    store.reused(&req.path, bytes.len());
                }
                Ok(Response::Loaded(Some(tag), content, bytes.len() as u64))
            })
            .await?;
        }
        return Ok(Response::Unchanged);
    }
    let size = answer["size"].as_u64().context("File size unavailable.")?;
    if req.save.is_none() && !previewable(&req.path, size) {
        return Ok(Response::SaveOnly(size));
    }
    if req
        .save
        .as_ref()
        .is_some_and(|save| save.expected_size != size)
    {
        return Ok(Response::SaveOnly(size));
    }
    let ticket = answer["ticket"].as_str().context("Missing ticket.")?;
    let mut stage = if req.save.is_some() {
        #[cfg(target_os = "android")]
        let file = tempfile::tempfile_in(
            crate::ssh::private_directory().context("Private storage is unavailable")?,
        )?;
        #[cfg(not(target_os = "android"))]
        let file = tempfile::tempfile()?;
        Some(tokio::fs::File::from_std(file))
    } else {
        None
    };
    let bytes = {
        let output = stage
            .as_mut()
            .zip(req.save.as_ref().map(|save| save.received.as_ref()));
        let pending = transfer(endpoint, ticket, size, output);
        tokio::pin!(pending);
        let bytes = loop {
            tokio::select! {
                result = &mut pending => break result?,
                event = backend.control.service_idle() => event?,
            }
        };
        bytes
    };
    if let (Some(mut stage), Some(save)) = (stage, req.save) {
        stage.flush().await?;
        let mut file = stage.into_std().await;
        return tokio::task::spawn_blocking(move || {
            use std::io::{Seek, Write};
            file.rewind()?;
            let mut writer = save
                .destination
                .writer()
                .context("Could not open the selected destination")?;
            ensure!(
                std::io::copy(&mut file, &mut writer)? == size,
                "Incomplete file."
            );
            writer.flush()?;
            Ok(Response::Saved(save.destination.name().to_owned()))
        })
        .await?;
    }
    let version = answer["version"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let Ok(content) = decode(&bytes) else {
            return Ok(Response::SaveOnly(size));
        };
        if let (Some(store), Some(tag)) = (req.saved, &version) {
            let _ = store.store(&req.path, tag, &bytes);
        }
        Ok(Response::Loaded(version, content, size))
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn files_that_need_saving_skip_decoding() {
        assert!(!previewable("app.APK", 1));
        assert!(!previewable("archive.tar.gz", 12));
        assert!(previewable("notes.md", 256 * 1024));
        assert!(!previewable("notes.md", 256 * 1024 + 1));
        assert!(previewable("photo.jpg", LIMIT));
        assert!(!previewable("photo.jpg", LIMIT + 1));
    }
    #[test]
    fn inert_and_bounded() {
        assert!(matches!(
            decode(b"<script>alert(1)</script>"),
            Ok(Content::Text(_))
        ));
        assert!(decode(&vec![0; 30]).is_err());
        assert!(decode(&vec![b'a'; 256 * 1024 + 1]).is_err());
        let mut png = std::io::Cursor::new(vec![]);
        image::DynamicImage::new_rgb8(3, 4)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        assert!(matches!(
            decode(&png.into_inner()),
            Ok(Content::Image {
                width: 3,
                height: 4,
                ..
            })
        ));
    }
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("File preview")
    }
}
