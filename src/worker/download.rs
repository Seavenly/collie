//! Preview bounded content or save an explicitly selected file from Rex.
use super::*;
use crate::protocol::data;
use anyhow::ensure;
use image::ImageFormat;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::AsyncWriteExt;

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
/// A standalone document. Keep the randomly named directory alive for the
/// native reader, which opens the file asynchronously. In particular, WebKit
/// grants access to the containing directory, so never share it with other files.
pub struct HtmlPage(tempfile::TempDir);

impl HtmlPage {
    pub fn path(&self) -> std::path::PathBuf {
        self.0.path().join("index.html")
    }

    pub(crate) fn stage(bytes: &[u8]) -> Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("rex-page-");
        #[cfg(target_os = "android")]
        let directory = {
            let root = crate::ssh::private_directory()
                .context("Private storage is unavailable")?.join("reading-v1");
            std::fs::create_dir_all(&root)?;
            builder.tempdir_in(root)?
        };
        #[cfg(not(target_os = "android"))]
        let directory = builder.tempdir()?;
        let page = Self(directory);
        std::fs::write(page.path(), bytes)?;
        Ok(page)
    }
}

pub enum Response {
    Html(HtmlPage, u64),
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
    pub webview: bool,
    pub save: Option<Save>,
    pub path: String,
    pub version: Option<String>,
    pub saved: Option<Saved>,
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Content> {
    if matches!(
        image::guess_format(bytes),
        Ok(ImageFormat::Png | ImageFormat::Jpeg)
    ) {
        let img = crate::image_processing::preview(bytes)?;
        Ok(Content::Image {
            width: img.width(),
            height: img.height(),
            rgba: img.into_raw(),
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
    let mut socket = data::open_bytes(endpoint, ticket).await?;
    let mut data = if output.is_none() {
        Vec::with_capacity(size as usize)
    } else {
        Vec::new()
    };
    let mut received = 0u64;
    loop {
        let msg = data::read_data(&mut socket).await?;
        if msg.is_empty() {
            ensure!(received == size, "File changed during download.");
            return Ok(data);
        }
        ensure!(msg.len() as u64 <= size - received, "File grew during download.");
        received += msg.len() as u64;
        if let Some((file, progress)) = &mut output {
            file.write_all(&msg).await?;
            progress.store(received, Ordering::Relaxed);
        } else {
            data.extend_from_slice(&msg);
        }
    }
}

pub fn is_html(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")
    })
}

fn previewable(path: &str, size: u64, webview: bool) -> bool {
    if webview && is_html(path) {
        return size <= LIMIT;
    }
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

// Fresh transfers and validated Android reading copies follow the same
// type and size rules. Only an explicit HTML filename can enter a web view.
fn preview(req: &Request, version: Option<String>, bytes: &[u8]) -> Result<Response> {
    let size = bytes.len() as u64;
    if !previewable(&req.path, size, req.webview) {
        return Ok(Response::SaveOnly(size));
    }
    if req.webview && is_html(&req.path) {
        if bytes.is_empty() || bytes.contains(&0) || std::str::from_utf8(bytes).is_err() {
            return Ok(Response::SaveOnly(size));
        }
        return Ok(Response::Html(HtmlPage::stage(bytes)?, size));
    }
    Ok(match decode(bytes) {
        Ok(content) => Response::Loaded(version, content, size),
        Err(_) => Response::SaveOnly(size),
    })
}

/// Names why Rex refused to open a file when it says, such as a draft an agent never wrote.
/// Anything else, including a server without the method, keeps the general advice.
fn open_error(error: &anyhow::Error) -> anyhow::Error {
    let message = crate::protocol::request_message(error).unwrap_or_default();
    anyhow::anyhow!(if crate::protocol::target_missing(error) && message.contains("does not exist") {
        "This file doesn't exist. It may have been moved or deleted."
    } else if message.contains("is a directory") {
        "This is a folder, not a file."
    } else if message.contains("permission denied") {
        "Rex doesn't have permission to read this file."
    } else {
        "Rex couldn't open this file. Check the path and server version."
    })
}

pub(super) async fn read(endpoint: &Endpoint, target: &Target, mut req: Request) -> Result<Response> {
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
        .map_err(|error| open_error(&error))?;
    if answer["not_modified"] == true && validator.is_some() {
        if let Some((tag, bytes)) = cached {
            return tokio::task::spawn_blocking(move || {
                let response = preview(&req, Some(tag), &bytes)?;
                if let Some(store) = req.saved {
                    store.reused(&req.path, bytes.len());
                }
                Ok(response)
            })
            .await?;
        }
        return Ok(Response::Unchanged);
    }
    let size = answer["size"].as_u64().context("File size unavailable.")?;
    if req.save.is_none() && !previewable(&req.path, size, req.webview) {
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
    if let (Some(mut stage), Some(save)) = (stage, req.save.take()) {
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
        let response = preview(&req, version.clone(), &bytes)?;
        if !matches!(response, Response::SaveOnly(_))
            && let (Some(store), Some(tag)) = (req.saved, &version)
        {
            let _ = store.store(&req.path, tag, &bytes);
        }
        Ok(response)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_errors_name_the_cause_rex_gives() {
        let refusal = |status: u64, code: &str, message: &str| {
            crate::protocol::rejected(
                "com.superlogical.terminal.download_begin",
                json!({"status": status, "code": code, "message": message}),
            )
        };
        for (error, shown) in [
            (refusal(404, "not_found", "/tmp/s/draft.md does not exist"),
                "This file doesn't exist. It may have been moved or deleted."),
            (refusal(400, "bad_request", "not a regular file: /tmp/s is a directory"),
                "This is a folder, not a file."),
            (refusal(400, "bad_request", "opening /etc/sudoers: open /etc/sudoers: permission denied"),
                "Rex doesn't have permission to read this file."),
            (refusal(404, "not_found", "block block:x not found"),
                "Rex couldn't open this file. Check the path and server version."),
            (refusal(404, "not_found", "method not found"),
                "Rex couldn't open this file. Check the path and server version."),
            (anyhow::anyhow!("connection reset"),
                "Rex couldn't open this file. Check the path and server version."),
        ] {
            assert_eq!(open_error(&error).to_string(), shown);
        }
    }

    #[test]
    fn files_that_need_saving_skip_decoding() {
        assert!(previewable("gallery.HTML", LIMIT, true));
        assert!(previewable("a b.Htm", LIMIT, true));
        assert!(!previewable("gallery.html", LIMIT + 1, true));
        assert!(!previewable("gallery.html", LIMIT, false));
        assert!(!previewable("gallery.html.txt", LIMIT, true));
        let previewable = |path, size| previewable(path, size, true);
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
