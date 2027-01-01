use collie::server_api::ImageDestination;
use crate::image_processing::{self, Thumbnail};
use image::ImageFormat;
use rune::{Tx, Waker, clipboard::ClipboardImage};
use std::io::Read;
use tokio::sync::oneshot;

use super::{follow_clipboard, paste_event, routes::RoutedTerminal};
use crate::{State, command_ui::navigation};

#[derive(Default)]
pub(crate) struct Paste {
    wake: Option<Waker>,
    pending: Option<Pending>,
}

struct SavedImage {
    path: String,
    thumbnail: Option<Thumbnail>,
}

struct Pending {
    visit: RoutedTerminal,
    revision: u64,
    from_picker: bool,
    chat_owner: Option<String>,
    reply: oneshot::Receiver<Result<Vec<SavedImage>, String>>,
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
        && !s.trails.open && !s.epic.open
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
    stage_images(s, visit, revision, false, tx, std::iter::once(Ok(image)));
}

pub(super) fn server_available(s: &State, target: &collie::backend::Target) -> bool {
    let server = collie::server_id::server_of(&target.session);
    s.server_worker.as_ref().is_some_and(|worker| {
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
    tx.pick_files(options, move |s: &mut State, result, tx| {
        let files = match result {
            Ok(Some(files)) if files.is_empty() => return,
            Ok(Some(files)) => files,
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
            navigation::set_feedback(s, "Terminal changed. Choose images again.".into(), tx);
            return;
        }
        if let Some(id) = &owner
            && (!crate::chat::ready(s) || !server_available(s, visit.target())
                || crate::chat::input_owner(s, visit.target()) != Some(id.as_str()))
        {
            navigation::set_feedback(s, "Reconnect to the same chat and choose images again.".into(), tx);
            return;
        }
        if matches!(&visit, RoutedTerminal::Main(_)) && !server_available(s, visit.target()) {
            if super::file_upload::uploading(s) {
                navigation::set_feedback(s, "A file is already being uploaded to Rex.".into(), tx);
            } else if super::input_target(s).as_ref() == Some(visit.target()) {
                super::file_upload::upload_files(s, visit.target().clone(), files, tx);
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
        stage_images(s, visit, revision, true, tx, files.into_iter().map(read_image));
    });
}

/// Chat's composer attaches a pasted image, or copied PNG and JPEG files, to
/// its draft as the picker does. Anything else returns false and pastes as text.
pub(crate) fn paste_to_chat(
    s: &mut State,
    target: &collie::backend::Target,
    content: &rune::ClipboardContent,
    tx: &mut Tx,
) -> bool {
    let files = content.files();
    let picked = !files.is_empty() && files.iter().all(|path| {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ["png", "jpg", "jpeg"].contains(&ext.to_ascii_lowercase().as_str()))
    });
    // Copied files also offer their names as text. A bare image offers none.
    let image = content.image().filter(|_| !picked && content.text().trim().is_empty());
    if !picked && image.is_none() {
        return false;
    }
    if s.snapshot.selected.as_ref() != Some(target)
        || crate::chat::input_owner(s, target).is_none()
        || !crate::chat::ready(s)
    {
        navigation::set_feedback(s, "Wait for Chat to connect before attaching an image.".into(), tx);
        return true;
    }
    if super::composer::attaching(s, target)
        || super::composer::sending(s, false, target)
        || super::composer::retry_needed(s, false, target)
    {
        navigation::set_feedback(s, "Wait for the message to send before attaching an image.".into(), tx);
        return true;
    }
    let visit = RoutedTerminal::Main(super::TerminalVisit::capture(s, target.clone()));
    let revision = s.terminal_interaction_revision;
    if let Some(image) = image {
        if image.png().len() > ImageDestination::MAX_BYTES {
            navigation::set_feedback(s, "The clipboard image is larger than 16 MiB.".into(), tx);
            return true;
        }
        // Like a pick, the result belongs to the Chat draft rather than to terminal focus.
        stage_images(s, visit, revision, true, tx, std::iter::once(Ok(image.clone())));
    } else {
        let files: Vec<_> = files.iter().map(rune::FileHandle::from_path).collect();
        stage_images(s, visit, revision, true, tx, files.into_iter().map(read_image));
    }
    true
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
        Ok(ImageFormat::Jpeg) => {
            let png = image_processing::picked_jpeg(&bytes)
                .map_err(|error| error.to_string())?;
            ClipboardImage::from_png(png).ok_or_else(|| "Could not prepare the JPEG for upload.".into())
        }
        _ => Err("Choose a PNG or JPEG image.".into()),
    }
}

fn stage_images(
    s: &mut State,
    visit: RoutedTerminal,
    revision: u64,
    from_picker: bool,
    tx: &mut Tx,
    images: impl ExactSizeIterator<Item = Result<ClipboardImage, String>> + Send + 'static,
) {
    if s.terminal_interaction_revision != revision {
        return;
    }
    if s.clipboard_image.pending.is_some() {
        navigation::set_feedback(s, "An image is already being saved on Rex.".into(), tx);
        return;
    }
    let Some((worker, wake)) = s.server_worker.as_ref().zip(s.clipboard_image.wake.as_ref()) else {
        navigation::set_feedback(s, "Connect to Collie Server to paste an image.".into(), tx);
        return;
    };
    let chat_owner = crate::chat::input_owner(s, visit.target()).map(str::to_owned);
    let preview = chat_owner.is_some();
    let destination = worker.image_destination();
    let wake = wake.clone();
    let target = visit.target().clone();
    let (deliver, reply) = oneshot::channel();
    match std::thread::Builder::new()
        .name("rex-clipboard-image".into())
        .spawn(move || {
            // Decode one file at a time. Only paths and small previews survive
            // until we can recheck the destination and apply the whole selection.
            let count = images.len();
            let save = |image: ClipboardImage| {
                let path = destination.save(&target, image.png()).map_err(|e| e.to_string())?;
                let thumbnail = if preview {
                    image_processing::clipboard_thumbnail(image.png()).ok()
                } else {
                    None
                };
                Ok(SavedImage { path, thumbnail })
            };
            let saved = images
                .enumerate()
                .map(|(index, image)| {
                    image.and_then(&save).map_err(|error| {
                        if count == 1 {
                            error
                        } else {
                            format!("Image {} of {count} failed. {error}", index + 1)
                        }
                    })
                })
                .collect::<Result<Vec<_>, _>>();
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
            navigation::set_feedback(s, "Terminal changed. Nothing attached.".into(), tx);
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
            "Terminal input changed. Saved on Rex but not attached.".into(),
            tx,
        );
        return true;
    }
    match result {
        Ok(images) => {
            if let Some(owner) = pending.chat_owner {
                let attachments = images.into_iter().map(|image| crate::chat::Attachment {
                    path: image.path,
                    pixels: image.thumbnail.map(|(w, h, rgba)| rune::Pixels::from_rgba(w, h, rgba)),
                });
                if !crate::chat::attach(s, pending.visit.target(), &owner, attachments, tx) {
                    navigation::set_feedback(s, "Reattach from the original Chat draft.".into(), tx);
                }
                return true;
            }
            // Keep consecutive attachments and the typed prompt separate.
            let count = images.len();
            let mut text = String::new();
            for image in images {
                text.push_str(&quote_path(&image.path));
                text.push(' ');
            }
            if pending.visit.input(s, paste_event(&text).into()) {
                follow_clipboard(s, tx, pending.visit.preview());
                if let RoutedTerminal::Main(_) = &pending.visit {
                    let destination = navigation::upload_destination(s, pending.visit.target());
                    navigation::confirm_upload(s, &destination, count, tx);
                }
            } else {
                navigation::set_feedback(
                    s,
                    "Saved on Rex but not attached. Retry after reconnecting.".into(),
                    tx,
                );
            }
        }
        Err(error) => {
            navigation::set_feedback(s, format!("Could not attach selection. {error}"), tx)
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

#[cfg(test)]
mod tests {
    // The image picker, image saving and file uploads all open native dialogs.
    // Without Rune's feature every dialog fails at runtime with an error.
    #[cfg(all(feature = "desktop", any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    #[test]
    fn desktop_builds_open_native_file_dialogs() {
        let _ = rune::FileDialogs::native();
    }
}
