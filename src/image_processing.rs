//! Image limits and transforms for client-side previews and attachments.
//! Callers keep the original bytes for file saves and unedited PNG uploads.
use anyhow::{Result, ensure};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use std::io::Cursor;

pub(crate) type Thumbnail = (u32, u32, Vec<u8>);

#[derive(Clone, Copy)]
enum Policy {
    Preview,
    Markup,
    PickedJpeg,
}

impl Policy {
    fn check(self, width: u32, height: u32) -> Result<()> {
        let area = u64::from(width) * u64::from(height);
        let bounded = area != 0 && width.max(height) <= 16_384;
        match self {
            Self::Preview => ensure!(
                bounded && area <= 12_000_000,
                "Image dimensions exceed the preview limit."
            ),
            Self::Markup => ensure!(bounded && area <= 16_000_000, "Image is too large to edit"),
            Self::PickedJpeg => ensure!(
                (1..=16 * 1024 * 1024).contains(&area),
                "The selected JPEG has unsupported dimensions."
            ),
        }
        Ok(())
    }

    fn decode(self, bytes: &[u8]) -> Result<DynamicImage> {
        let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        if matches!(self, Self::Preview) {
            limits.max_alloc = Some(96 * 1024 * 1024);
        }
        reader.limits(limits.clone());
        let mut decoder = reader.into_decoder()?;
        let (w, h) = decoder.dimensions();
        self.check(w, h)?;
        // Match ImageReader::decode's budget for the output plus decoder
        // scratch space while checking dimensions before allocating pixels.
        limits.reserve(decoder.total_bytes())?;
        decoder.set_limits(limits)?;
        let orientation = if matches!(self, Self::PickedJpeg) {
            decoder.orientation().ok()
        } else {
            None
        };
        let mut image = DynamicImage::from_decoder(decoder)?;
        if let Some(orientation) = orientation {
            image.apply_orientation(orientation);
        }
        Ok(image)
    }
}

fn thumbnail(image: &DynamicImage, side: u32) -> Thumbnail {
    let small = image.thumbnail(side, side).into_rgba8();
    (small.width(), small.height(), small.into_raw())
}

pub(crate) fn clipboard_thumbnail(png: &[u8]) -> Result<Thumbnail> {
    Ok(thumbnail(&Policy::Preview.decode(png)?, 160))
}

pub(crate) fn preview(bytes: &[u8]) -> Result<RgbaImage> {
    let image = Policy::Preview.decode(bytes)?;
    Ok(if image.width().max(image.height()) > 2048 {
        image.thumbnail(2048, 2048).into_rgba8()
    } else {
        image.into_rgba8()
    })
}

fn png(image: &DynamicImage) -> Result<Vec<u8>> {
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, ImageFormat::Png)?;
    Ok(output.into_inner())
}

pub(crate) fn picked_jpeg(bytes: &[u8]) -> Result<Vec<u8>> {
    let max_bytes = crate::server_api::ImageDestination::MAX_BYTES;
    let image = Policy::PickedJpeg.decode(bytes)?;
    let mut data = png(&image)?;
    if data.len() > max_bytes {
        drop(data);
        data = png(&image.thumbnail(2000, 2000))?;
    }
    ensure!(
        data.len() <= max_bytes,
        "The converted image is larger than 16 MiB."
    );
    Ok(data)
}

pub(crate) fn prepare_attachment(bytes: &[u8]) -> Result<(Vec<u8>, Thumbnail)> {
    attachment(&Policy::Markup.decode(bytes)?)
}

pub(crate) fn marked_attachment(image: RgbaImage) -> Result<(Vec<u8>, Thumbnail)> {
    Policy::Markup.check(image.width(), image.height())?;
    attachment(&DynamicImage::ImageRgba8(image))
}

fn attachment(image: &DynamicImage) -> Result<(Vec<u8>, Thumbnail)> {
    Ok((png(image)?, thumbnail(image, 192)))
}

#[cfg(test)]
mod tests;
