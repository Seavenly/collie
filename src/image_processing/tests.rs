use super::*;
use image::{ImageEncoder, RgbImage, Rgba, codecs::jpeg::JpegEncoder};

#[test]
fn dimensions_are_checked_before_decoding_pixels() {
    for policy in [Policy::Preview, Policy::Markup, Policy::PickedJpeg] {
        assert!(policy.check(0, 100).is_err());
        assert!(policy.check(u32::MAX, u32::MAX).is_err());
        assert!(policy.decode(b"\x89PNG\r\n\x1a\n").is_err());
    }
    let wide = png(&DynamicImage::new_rgba8(16_385, 1)).unwrap();
    assert!(preview(&wide).is_err());
    assert!(clipboard_thumbnail(&wide).is_err());
    assert!(prepare_attachment(&wide).is_err());
    assert!(Policy::Preview.check(4000, 3000).is_ok());
    assert!(Policy::Preview.check(4001, 3000).is_err());
    assert!(Policy::Markup.check(4000, 4000).is_ok());
    assert!(Policy::Markup.check(4001, 4000).is_err());
    assert!(Policy::PickedJpeg.check(4096, 4096).is_ok());
    assert!(Policy::PickedJpeg.check(4097, 4096).is_err());
}

#[test]
fn picked_jpeg_applies_orientation_before_encoding() -> Result<()> {
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new(&mut bytes);
    // Little-endian TIFF with one Orientation (6 = rotate clockwise) entry.
    encoder.set_exif_metadata(vec![
        73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
    ])?;
    encoder.encode_image(&RgbImage::new(24, 16))?;
    let png = picked_jpeg(&bytes)?;
    assert_eq!(image::guess_format(&png)?, ImageFormat::Png);
    assert_eq!(preview(&png)?.dimensions(), (16, 24));
    Ok(())
}

#[test]
fn previews_and_attachments_keep_alpha_aspect_and_full_markup_resolution() -> Result<()> {
    let original = RgbaImage::from_pixel(256, 128, Rgba([11, 22, 33, 123]));
    let (bytes, thumb) = marked_attachment(original.clone())?;
    assert_eq!(preview(&bytes)?, original);
    let (copy, again) = prepare_attachment(&bytes)?;
    assert_eq!(preview(&copy)?, original);
    assert_eq!(thumb, again);
    assert_eq!((thumb.0, thumb.1), (192, 96));
    let (w, h, rgba) = clipboard_thumbnail(&bytes)?;
    assert_eq!((w, h), (160, 80));
    assert!(rgba.chunks_exact(4).all(|px| px == [11, 22, 33, 123]));
    let tall = png(&DynamicImage::new_rgb8(32, 4096))?;
    assert_eq!(preview(&tall)?.dimensions(), (16, 2048));
    Ok(())
}

/// Run each variant in a fresh process so fixture creation, prior tests and
/// allocator reuse do not contribute to the high-water mark.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "12 MP thumbnail memory comparison"]
fn thumbnail_peak_memory() -> Result<()> {
    use std::{env, fs, process::Command};
    if let Ok(mode) = env::var("COLLIE_THUMBNAIL_BENCH_MODE") {
        let bytes = fs::read(env::var("COLLIE_THUMBNAIL_BENCH_PNG")?)?;
        let start = std::time::Instant::now();
        let thumb = match mode.as_str() {
            "via-preview" => thumbnail(&DynamicImage::ImageRgba8(preview(&bytes)?), 160),
            "direct" => clipboard_thumbnail(&bytes)?,
            _ => anyhow::bail!("Unknown thumbnail benchmark mode"),
        };
        let elapsed = start.elapsed();
        assert_eq!((thumb.0, thumb.1), (160, 120));
        let status = fs::read_to_string("/proc/self/status")?;
        let peak = status
            .lines()
            .find(|line| line.starts_with("VmHWM:"))
            .unwrap();
        eprintln!("{mode} {peak} elapsed {elapsed:?}");
        return Ok(());
    }
    let file = tempfile::NamedTempFile::new()?;
    let photo = RgbaImage::from_fn(4000, 3000, |x, y| {
        Rgba([x as u8, y as u8, ((x + y) / 2) as u8, 255])
    });
    photo.save_with_format(file.path(), ImageFormat::Png)?;
    drop(photo);
    for mode in ["via-preview", "direct"] {
        let status = Command::new(env::current_exe()?)
            .args([
                "--ignored",
                "--nocapture",
                "--exact",
                "image_processing::tests::thumbnail_peak_memory",
            ])
            .env("COLLIE_THUMBNAIL_BENCH_MODE", mode)
            .env("COLLIE_THUMBNAIL_BENCH_PNG", file.path())
            .status()?;
        ensure!(status.success(), "{mode} benchmark failed");
    }
    Ok(())
}
