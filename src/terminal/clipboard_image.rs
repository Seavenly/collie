use collie::hq::ImageDestination;
use image::{DynamicImage, ImageDecoder, ImageFormat, codecs::jpeg::JpegDecoder};
use rune::{Tx, Waker, clipboard::ClipboardImage};
use std::io::{Cursor, Read};
use tokio::sync::oneshot;

use super::{follow_clipboard, paste_event, routes::RoutedTerminal};
use crate::{State, command_ui::navigation};

#[derive(Default)]
pub(crate) struct Paste {
    wake: Option<Waker>,
    pending: Option<Pending>,
}

type Thumbnail = (u32,u32,Vec<u8>);

struct Pending {
    visit: RoutedTerminal,
    revision: u64,
    from_picker: bool,
    chat_owner: Option<String>,
    reply: oneshot::Receiver<Result<(String, Option<Thumbnail>), String>>,
}

fn current(s: &State, visit: &RoutedTerminal, owner: Option<&str>) -> bool {
    if let (RoutedTerminal::Main(v), Some(owner)) = (visit, owner) {
        return v.epoch == s.snapshot.connection_epoch && v.selection == s.selection_request
            && crate::chat::ready(s) && crate::chat::input_owner(s, &v.target) == Some(owner);
    }
    visit.current(s)
}

impl Paste {
    pub(crate) fn set_wake(&mut self, wake: Waker) {
        self.wake = Some(wake);
    }
}

pub(super) fn pending_for(s: &State, target: &collie::backend::Target) -> bool {
    s.clipboard_image
        .pending
        .as_ref()
        .is_some_and(|pending| pending.visit.target() == target)
}

pub(crate) fn uploading_here(s: &State) -> bool {
    !s.today.open
        && !s.epic.open
        && !s.show_notifications
        && !s.connection_details.open
        && s.clipboard_image
            .pending
            .as_ref()
            .is_some_and(|pending| current(s, &pending.visit, pending.chat_owner.as_deref()))
}

pub(super) fn stage(
    s: &mut State,
    visit: RoutedTerminal,
    revision: u64,
    image: &ClipboardImage,
    tx: &mut Tx,
) {
    if s.terminal_interaction_revision != revision {
        return;
    }
    if image.png().len() > ImageDestination::MAX_BYTES {
        navigation::set_feedback(s, "The clipboard image is larger than 16 MiB.".into(), tx);
        return;
    }
    let image = image.clone();
    stage_image(s, visit, revision, false, tx, || Ok(image));
}

pub(super) fn hq_available(s: &State, target: &collie::backend::Target) -> bool {
    let server = collie::server_id::server_of(&target.session);
    s.hq_worker.as_ref().is_some_and(|worker| {
        worker.last_read_for(server).is_some() && worker.error_for(server).is_none()
    }) && s.clipboard_image.wake.is_some()
}

pub(super) fn pick(s: &State, visit: RoutedTerminal, tx: &mut Tx) {
    let revision = s.terminal_interaction_revision;
    let owner = crate::chat::input_owner(s, visit.target()).map(str::to_owned);
    // Chat replaces the terminal surface. Its composer is the only valid
    // return target even when the image button was tapped before typing.
    let from_draft = owner.is_some() || super::picker_from_draft(s, tx);
    let options =
        rune::FileDialogOptions::new().filter("PNG or JPEG image", &["png", "jpg", "jpeg"]);
    tx.pick_file(options, move |s: &mut State, result, tx| {
        let file = match result {
            Ok(Some(file)) => file,
            Ok(None) => return,
            Err(error) => {
                navigation::set_feedback(
                    s,
                    format!("Could not open the image picker. {error}"),
                    tx,
                );
                return;
            }
        };
        if !current(s, &visit, owner.as_deref()) || s.terminal_interaction_revision != revision {
            navigation::set_feedback(s, "Terminal changed. Select the image again.".into(), tx);
            return;
        }
        if let Some(id) = &owner
            && (!crate::chat::ready(s) || !hq_available(s, visit.target())
                || crate::chat::input_owner(s, visit.target()) != Some(id.as_str()))
        {
            navigation::set_feedback(s, "Reconnect to the same chat and select the image again.".into(), tx);
            return;
        }
        if matches!(&visit, RoutedTerminal::Main(_)) && !hq_available(s, visit.target()) {
            if super::file_upload::uploading(s) {
                navigation::set_feedback(s, "A file is already being uploaded to Rex.".into(), tx);
            } else if super::input_target(s).as_ref() == Some(visit.target()) {
                super::file_upload::upload(s, visit.target().clone(), file, tx);
            } else {
                navigation::set_feedback(
                    s,
                    "Reconnect the terminal to attach an image.".into(),
                    tx,
                );
            }
            return;
        }
        tx.focus_when_shown(
            if from_draft {
                "compact-terminal-input"
            } else {
                visit.focus()
            },
            false,
        );
        stage_image(s, visit, revision, true, tx, move || read_image(file));
    });
}

fn read_image(file: rune::FileHandle) -> Result<ClipboardImage, String> {
    let mut bytes = Vec::new();
    file.reader()
        .and_then(|reader| {
            reader
                .take(ImageDestination::MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|error| format!("Could not read the selected image. {error}"))?;
    if bytes.len() > ImageDestination::MAX_BYTES {
        return Err("The selected image is larger than 16 MiB.".into());
    }
    match image::guess_format(&bytes) {
        Ok(ImageFormat::Png) => {
            ClipboardImage::from_png(bytes).ok_or_else(|| "Could not read the PNG image.".into())
        }
        Ok(ImageFormat::Jpeg) => convert_jpeg(bytes),
        _ => Err("Choose a PNG or JPEG image.".into()),
    }
}

fn convert_jpeg(bytes: Vec<u8>) -> Result<ClipboardImage, String> {
    const MAX_DECODE_PIXELS: u64 = 16 * 1024 * 1024;
    const FIT_SIDE: u32 = 2000;

    let mut decoder = JpegDecoder::new(Cursor::new(bytes))
        .map_err(|error| format!("Could not read the JPEG image. {error}"))?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_DECODE_PIXELS {
        return Err("The selected JPEG has unsupported dimensions.".into());
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)
        .map_err(|error| format!("Could not decode the JPEG image. {error}"))?;
    image.apply_orientation(orientation);
    let mut png = encode_png(&image)?;
    if png.len() > ImageDestination::MAX_BYTES {
        png = encode_png(&image.thumbnail(FIT_SIDE, FIT_SIDE))?;
    }
    if png.len() > ImageDestination::MAX_BYTES {
        return Err("The converted image is larger than 16 MiB.".into());
    }
    ClipboardImage::from_png(png).ok_or_else(|| "Could not prepare the JPEG for upload.".into())
}

fn encode_png(image: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut buffer = Cursor::new(Vec::new());
    image
        .write_to(&mut buffer, ImageFormat::Png)
        .map_err(|error| format!("Could not convert the image to PNG. {error}"))?;
    Ok(buffer.into_inner())
}

fn stage_image(
    s: &mut State,
    visit: RoutedTerminal,
    revision: u64,
    from_picker: bool,
    tx: &mut Tx,
    load: impl FnOnce() -> Result<ClipboardImage, String> + Send + 'static,
) {
    if s.terminal_interaction_revision != revision {
        return;
    }
    if s.clipboard_image.pending.is_some() {
        navigation::set_feedback(s, "An image is already being saved on Rex.".into(), tx);
        return;
    }
    let Some((worker, wake)) = s.hq_worker.as_ref().zip(s.clipboard_image.wake.as_ref()) else {
        navigation::set_feedback(s, "Connect to Collie Server to paste an image.".into(), tx);
        return;
    };
    let chat_owner = crate::chat::input_owner(s, visit.target()).map(str::to_owned);
    let preview=chat_owner.is_some();
    let destination = worker.image_destination();
    let wake = wake.clone();
    let target = visit.target().clone();
    let (deliver, reply) = oneshot::channel();
    match std::thread::Builder::new()
        .name("rex-clipboard-image".into())
        .spawn(move || {
            let saved = load().and_then(|image| {
                let path=destination.save(&target,image.png()).map_err(|error|error.to_string())?;
                let thumb=if preview {
                    match crate::worker::download::decode(image.png()){
                        Ok(crate::worker::download::Content::Image{width,height,rgba})=>image::RgbaImage::from_raw(width,height,rgba)
                            .map(|img|image::DynamicImage::ImageRgba8(img).thumbnail(160,160).into_rgba8())
                            .map(|img|(img.width(),img.height(),img.into_raw())),
                        _=>None,
                    }
                }else{None};
                Ok((path,thumb))
            });
            let _ = deliver.send(saved);
            wake();
        }) {
        Ok(_) => {
            navigation::clear_upload_receipt(s);
            s.clipboard_image.pending = Some(Pending {
                visit,
                revision,
                from_picker,
                chat_owner,
                reply,
            })
        }
        Err(error) => {
            navigation::set_feedback(s, format!("Could not start saving the image. {error}"), tx)
        }
    }
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(pending) = &mut s.clipboard_image.pending else {
        return false;
    };
    let result = match pending.reply.try_recv() {
        Ok(result) => result,
        Err(oneshot::error::TryRecvError::Empty) => return false,
        Err(oneshot::error::TryRecvError::Closed) => Err("The image upload ended early.".into()),
    };
    let was_visible = uploading_here(s);
    let pending = s
        .clipboard_image
        .pending
        .take()
        .expect("clipboard image request");
    if !current(s, &pending.visit, pending.chat_owner.as_deref()) {
        if pending.from_picker {
            navigation::set_feedback(s, "Terminal changed. Image not attached.".into(), tx);
            return true;
        }
        return was_visible;
    }
    // Android can return focus to either input surface of this visit.
    // Ordinary clipboard pastes still require the original terminal focus.
    let focused = tx.focused() == Some(pending.visit.focus())
        || (pending.from_picker && tx.focused() == Some("compact-terminal-input"));
    if !pending.from_picker && !focused {
        return was_visible;
    }
    // A picker can finish before Android restores focus. Chat only edits
    // a draft and rechecks the owner and target in attach(). Direct terminal
    // input and clipboard pastes still require their original focus.
    let chat_picker = pending.from_picker && pending.chat_owner.is_some();
    if result.is_ok() && ((!focused && !chat_picker) || s.terminal_interaction_revision != pending.revision) {
        navigation::set_feedback(
            s,
            "Terminal input changed. Image saved on Rex but not attached.".into(),
            tx,
        );
        return true;
    }
    match result {
        Ok((path,thumb)) => {
            if let Some(owner)=pending.chat_owner {
                let pixels=thumb.map(|(w,h,rgba)|rune::Pixels::from_rgba(w,h,rgba));
                if !crate::chat::attach(s,pending.visit.target(),&owner,path,pixels,tx){
                    navigation::set_feedback(s,"Image saved on Rex. Reattach from the original Chat draft.".into(),tx);
                }
                return true;
            }
            // Keep consecutive attachments and the typed prompt separate.
            let text = format!("{} ", quote_path(&path));
            if pending.visit.input(s, paste_event(&text).into()) {
                follow_clipboard(s, tx, pending.visit.preview());
                if let RoutedTerminal::Main(_) = &pending.visit {
                    let destination = navigation::upload_destination(s, pending.visit.target());
                    navigation::confirm_upload(s, &destination, tx);
                }
            } else {
                navigation::set_feedback(
                    s,
                    "Image saved on Rex but not attached. Retry after reconnecting.".into(),
                    tx,
                );
            }
        }
        Err(error) => {
            navigation::set_feedback(s, format!("Could not attach the image. {error}"), tx)
        }
    }
    true
}

pub(crate) fn quote_path(path: &str) -> String {
    if path
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte))
    {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}
