//! Image bytes stay out of normal history pages. An explicit request may
//! read embedded images or thumbnail private uploads from visible messages.
use super::{File, parse};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use collie_protocol::chat::Kind;
use serde_json::Value;

pub(super) fn images(record: &Value, codex: bool) -> Vec<&str> {
    let parts = if codex {
        let p = &record["payload"];
        match p["type"].as_str() {
            Some("message") => &p["content"],
            Some("function_call_output" | "custom_tool_call_output") => &p["output"],
            _ => return vec![],
        }
    } else {
        &record["message"]["content"]
    };
    let mut found = Vec::new();
    for block in parts.as_array().into_iter().flatten() {
        if block["type"] == "tool_result" {
            found.extend(
                block["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(data),
            );
        } else if let Some(encoded) = data(block) {
            found.push(encoded)
        }
    }
    found.truncate(8);
    found
}

fn data(b: &Value) -> Option<&str> {
    match b["type"].as_str()? {
        "image" if b["source"]["type"] == "base64" => b["source"]["data"].as_str(),
        "input_image" | "output_image" => {
            let url = b["image_url"].as_str()?;
            let (kind, data) = url.strip_prefix("data:image/")?.split_once(";base64,")?;
            matches!(kind, "png" | "jpeg" | "webp" | "gif").then_some(data)
        }
        _ => None,
    }
}

pub(super) fn read(
    file: &mut File,
    id: &str,
    codex: bool,
    offset: u64,
    index: usize,
    thumbnail_root: Option<&std::path::Path>,
) -> Result<Vec<u8>> {
    let record = super::record(file, offset)?;
    let entries = parse::parse(&record, codex, id, offset);
    if let Some(root) = thumbnail_root
        && let Some(user) = entries
            .iter()
            .find(|e| e.kind == Kind::User && e.images == 0)
    {
        let (_, refs) = collie_protocol::chat::upload_references(&user.text);
        return crate::clipboard::preview_image(root, refs.get(index).context("Missing upload")?);
    }
    ensure!(
        entries.iter().any(|e| matches!(
            e.kind,
            Kind::User | Kind::Assistant | Kind::Progress | Kind::Result
        )),
        "Not a visible message"
    );
    let data = images(&record, codex);
    let bytes = STANDARD.decode(data.get(index).context("Missing attachment")?)?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Ok(bytes);
    }
    // Clients show PNG and JPEG. Agents also read WebP and GIF files, such
    // as screen capture contact sheets, so convert those here once rather
    // than teach every client another decoder.
    ensure!(
        (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
            || bytes.starts_with(b"GIF87a")
            || bytes.starts_with(b"GIF89a"),
        "Unsupported image"
    );
    let image = decode(&bytes)?;
    let png = encode(&image, image::ImageFormat::Png)?;
    // Clients download at most 4 MiB. A photo can grow past that as PNG.
    if png.len() <= 4 * 1024 * 1024 {
        return Ok(png);
    }
    encode(&image.to_rgb8().into(), image::ImageFormat::Jpeg)
}

pub(super) fn thumbnail(bytes: &[u8]) -> Result<Vec<u8>> {
    encode(
        &decode(bytes)?.thumbnail(288, 192).into_rgba8().into(),
        image::ImageFormat::Png,
    )
}

fn decode(bytes: &[u8]) -> Result<image::DynamicImage> {
    let reader = || image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format();
    let (w, h) = reader()?.into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w.max(h) <= 16384 && u64::from(w) * u64::from(h) <= 12_000_000,
        "Oversized image"
    );
    let mut source = reader()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(96 * 1024 * 1024);
    source.limits(limits);
    Ok(source.decode()?)
}

fn encode(image: &image::DynamicImage, format: image::ImageFormat) -> Result<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, format)?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Seek, SeekFrom, Write};
    #[test]
    fn upload_thumbnails_require_a_private_file_and_visible_user_record() -> Result<()> {
        use std::{
            fs,
            os::unix::fs::{PermissionsExt, symlink},
        };
        let root = tempfile::tempdir()?;
        let dir = root.path().join("clipboard-images");
        fs::create_dir(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let path = dir.join("collie-image-0123456789abcdef0123456789abcdef.png");
        image::RgbImage::new(512, 400).save(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let mut file = tempfile::tempfile()?;
        let record = json!({"sessionId":"one","type":"user","message":{"content":format!("{}. Caption",path.display())}});
        writeln!(file, "{record}")?;
        let host = Some(root.path());
        let bytes = read(&mut file, "one", false, 0, 0, host)?;
        let preview = image::load_from_memory(&thumbnail(&bytes)?)?;
        assert_eq!(preview.height(), 192);
        assert!(read(&mut file, "one", false, 0, 0, None).is_err());
        assert!(read(&mut file, "two", false, 0, 0, host).is_err());
        assert!(read(&mut file, "one", false, 0, 1, host).is_err());
        assert!(read(&mut file, "one", false, 0, 0, Some(&dir)).is_err());
        let other = root.path().join("other.png");
        fs::hard_link(&path, &other)?;
        assert!(read(&mut file, "one", false, 0, 0, host).is_err());
        fs::remove_file(&path)?;
        symlink(&other, &path)?;
        assert!(read(&mut file, "one", false, 0, 0, host).is_err());
        Ok(())
    }

    #[test]
    fn attachments_require_a_visible_complete_record_boundary() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        let block = json!({"type":"image","source":{"type":"base64","data":"iVBORw0KGgo="}});
        let record = json!({"sessionId":"one","type":"user","message":{"content":[block]}});
        writeln!(file, "{record}")?;
        assert_eq!(
            read(&mut file, "one", false, 0, 0, None)?,
            b"\x89PNG\r\n\x1a\n"
        );
        assert!(read(&mut file, "two", false, 0, 0, None).is_err());
        assert!(read(&mut file, "one", false, 1, 0, None).is_err());
        assert!(read(&mut file, "one", false, 0, 1, None).is_err());
        let codex = json!({"type":"response_item","payload":{"type":"message","role":"user","content":[
            {"type":"input_image","image_url":"https://example.invalid/remote.jpg"},
            {"type":"input_image","image_url":"data:image/jpeg;base64,/9j/"}
        ]}});
        let offset = file.seek(SeekFrom::End(0))?;
        writeln!(file, "{codex}")?;
        assert_eq!(
            read(&mut file, "test", true, offset, 0, None)?,
            [255, 216, 255]
        );
        Ok(())
    }

    #[test]
    fn webp_and_gif_attachments_reach_clients_as_png() -> Result<()> {
        let encoded = |format| -> Result<String> {
            let picture = image::RgbaImage::from_pixel(640, 360, image::Rgba([40, 90, 200, 255]));
            Ok(STANDARD.encode(encode(&picture.into(), format)?))
        };
        let mut file = tempfile::tempfile()?;
        let block = json!({"type":"tool_result","content":[{"type":"image","source":{
            "type":"base64","media_type":"image/webp","data":encoded(image::ImageFormat::WebP)?}}]});
        writeln!(
            file,
            "{}",
            json!({"sessionId":"one","type":"user","message":{"content":[block]}})
        )?;
        let offset = file.seek(SeekFrom::End(0))?;
        let url = format!(
            "data:image/gif;base64,{}",
            encoded(image::ImageFormat::Gif)?
        );
        let codex = json!({"type":"response_item","payload":{"type":"message","role":"user","content":[
            {"type":"input_image","image_url":url}]}});
        writeln!(file, "{codex}")?;
        for (codex, offset) in [(false, 0), (true, offset)] {
            let bytes = read(
                &mut file,
                if codex { "test" } else { "one" },
                codex,
                offset,
                0,
                None,
            )?;
            assert_eq!(image::guess_format(&bytes)?, image::ImageFormat::Png);
            assert_eq!(image::load_from_memory(&bytes)?.width(), 640);
            assert_eq!(image::load_from_memory(&thumbnail(&bytes)?)?.height(), 162);
        }
        Ok(())
    }
}
