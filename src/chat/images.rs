//! Keep at most one decoded attachment in a visit, with no disk cache.
use super::*;
use crate::ui::ActionAvailability;
use crate::{
    theme,
    ui::{chrome_button, color},
};
use collie::worker::download::Content;
use rune::{El, col};
use std::sync::{Arc, mpsc};

pub(super) struct Image {
    zoom: crate::ui::image_reader::Zoom,
    offset: u64,
    pub(super) index: u8,
    count: u8,
    loading: Option<hq::chat::Pending<hq::chat::AttachmentImage>>,
    original: Option<(Arc<[u8]>, &'static str)>,
    saving: Option<mpsc::Receiver<bool>>,
    pub(super) saved: bool,
    error: Option<&'static str>,
    pub(super) pixels: Option<rune::Pixels>,
}

pub(super) fn poll(c: &mut Chat, tx: &mut Tx) -> bool {
    let Some(image) = &mut c.image else {
        return false;
    };
    if let Some(pending) = &image.saving {
        match pending.try_recv() {
            Err(TryRecvError::Empty) => {
                tx.wake_after(Duration::from_millis(80));
                return false;
            }
            Ok(true) => {
                image.saved = true;
                tx.announce("Image saved", rune::LiveRegion::Polite);
            }
            _ => image.error = Some("Couldn’t save the image. Choose a different destination."),
        }
        image.saving = None;
        return true;
    }
    let Some(pending) = &image.loading else {
        return false;
    };
    match pending.try_recv() {
        Err(TryRecvError::Empty) => {
            tx.wake_after(Duration::from_millis(80));
            return false;
        }
        Ok(Ok(attachment)) => {
            image.original = Some((attachment.original, attachment.extension));
            if let Some(Content::Image {
                width,
                height,
                rgba,
            }) = attachment.preview
            {
                image.pixels = Some(rune::Pixels::from_rgba(width, height, rgba));
            }
        }
        _ => {}
    }
    image.loading = None;
    true
}

fn save(s: &mut State, tx: &mut Tx) {
    let Some(im) = s.chat.as_ref().and_then(|c| c.image.as_ref()) else {
        return;
    };
    let Some((bytes, ext)) = &im.original else {
        return;
    };
    let bytes = bytes.clone();
    let options = rune::FileDialogOptions {
        title: "Download image".into(),
        file_name: Some(format!(
            "collie-image-{}-{}.{}",
            im.offset,
            im.index + 1,
            ext
        )),
        ..Default::default()
    };
    tx.pick_save_file(options, move |s: &mut State, result, tx| {
        let Some(im) = s.chat.as_mut().and_then(|c| c.image.as_mut()) else {
            return;
        };
        // Discard a stale picker result after navigation or visit replacement.
        if im.saving.is_some()
            || !im
                .original
                .as_ref()
                .is_some_and(|(b, _)| Arc::ptr_eq(b, &bytes))
        {
            return;
        }
        let file = match result {
            Ok(Some(file)) => file,
            Ok(None) => return,
            Err(_) => {
                im.error = Some("Couldn’t choose a destination.");
                return;
            }
        };
        let (send, receive) = mpsc::channel();
        im.saved = false;
        im.error = None;
        let task = std::thread::Builder::new()
            .name("chat-image-save".into())
            .spawn(move || {
                let _ = send.send(file.write_bytes(&bytes).is_ok());
            });
        if task.is_ok() {
            im.saving = Some(receive);
            tx.wake_after(Duration::from_millis(50));
        } else {
            im.error = Some("Couldn’t start saving the image.");
        }
    });
}

pub(crate) fn navigate(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    let Some(im) = s.chat.as_ref().and_then(|c| c.image.as_ref()) else {
        return false;
    };
    let next = match event.key {
        rune::Key::Left => im.index.saturating_sub(1),
        rune::Key::Right => (im.index + 1).min(im.count - 1),
        _ => return false,
    };
    if next != im.index && !tx.key_repeat() {
        let (offset, count) = (im.offset, im.count);
        open(s, offset, next, count, tx);
    }
    true
}

pub(super) fn close(s: &mut State, tx: &mut Tx) {
    if let Some(c) = &mut s.chat
        && let Some(im) = c.image.take()
    {
        tx.focus_when_shown(
            &format!("chat-image/{}/{}", im.offset, im.index),
            tx.by_keys(),
        );
    }
}

fn open(s: &mut State, offset: u64, index: u8, count: u8, tx: &mut Tx) {
    if !visible(s) && !s.chat.as_ref().is_some_and(|c| c.archive) {
        return;
    }
    let Some(c) = &mut s.chat else { return };
    let loading = s
        .hq_worker
        .as_ref()
        .and_then(|w| w.chat_image(&c.owner, &c.generation, offset, index).ok());
    c.image = Some(Image {
        zoom: Default::default(),
        offset,
        index,
        count,
        loading,
        pixels: None,
        original: None,
        saving: None,
        saved: false,
        error: None,
    });
    tx.wake_after(Duration::from_millis(80));
}

pub(super) fn view(c: &Chat, e: &Entry, _touch: bool) -> El {
    let mut strip = rune::row().w_full().min_w(0.).gap(4.).scroll_x();
    let offset = e.offset;
    let count = e.images;
    for index in 0..count {
        let owner = c.owner.clone();
        let generation = c.generation.clone();
        let label = format!("View image {} of {count}", index + 1);
        let mut button = chrome_button(
            &format!("chat-image/{offset}/{index}"),
            "",
            false,
            move |s, tx| {
                if s.chat
                    .as_ref()
                    .is_some_and(|c| c.owner == owner && c.generation == generation)
                {
                    open(s, offset, index, count, tx)
                }
            },
        )
        .label(&label)
        .help(&label)
        .shrink_by(0.)
        .h(44.)
        .w(if count > 1 { 54. } else { 44. })
        .px(8.)
        .center()
        .fill(color(theme::FIELD));
        let mut icon = rune::row()
            .items_center()
            .gap(4.)
            .child(crate::ui::image_glyph());
        if count > 1 {
            icon = icon.child(crate::ui::label((index + 1).to_string()));
        }
        button = button.child(icon);
        strip = strip.child(button);
    }
    strip
}

pub(crate) fn viewer_open(s: &State) -> bool {
    s.chat
        .as_ref()
        .is_some_and(|c| c.image.is_some() && (c.archive || visible(s)))
}

pub(crate) fn viewer(s: &State, bounds: [f32; 4], touch: bool) -> Option<El> {
    use crate::ui::{
        self,
        controls::{self, ActionIcon, icon_button},
    };
    let c = s.chat.as_ref()?;
    if !c.archive && !visible(s) {
        return None;
    }
    let im = c.image.as_ref()?;
    let (offset, index, count) = (im.offset, im.index, im.count);
    let title = if count > 1 {
        format!("Image {} of {count}", index + 1)
    } else {
        "Image".into()
    };
    let mut bar = rune::row()
        .w_full()
        .items_center()
        .px(8.)
        .py(2.)
        .gap(4.)
        .child(ui::label(&title).grow(1.).min_w(0.).truncate());
    if count > 1 {
        bar = bar
            .child(
                icon_button(
                    "chat-image-prev",
                    "Previous image",
                    ActionIcon::PreviousPage,
                    touch,
                    move |s, tx| open(s, offset, index.saturating_sub(1), count, tx),
                )
                .disable_action_if(index == 0),
            )
            .child(
                icon_button(
                    "chat-image-next",
                    "Next image",
                    ActionIcon::NextPage,
                    touch,
                    move |s, tx| open(s, offset, index + 1, count, tx),
                )
                .disable_action_if(index + 1 == count),
            );
    }
    if im.original.is_some() {
        let (label, icon) = if im.saving.is_some() {
            ("Saving image", ActionIcon::Refreshing)
        } else if im.saved {
            ("Saved · Download again", ActionIcon::Check)
        } else {
            ("Download image", ActionIcon::Download)
        };
        bar = bar.child(
            icon_button("chat-image-save", label, icon, touch, save)
                .disable_action_if(im.saving.is_some()),
        );
    }
    bar = bar.child(controls::close_button("chat-image-close", touch, close).press_on_return());
    let area = col()
        .key("chat-image-area")
        .w_full()
        .grow(1.)
        .min_h(0.)
        .center();
    let content = if let Some(p) = &im.pixels {
        ui::image_reader::view(area, p, &title, &im.zoom, |s| {
            Some(&mut s.chat.as_mut()?.image.as_mut()?.zoom)
        })
    } else if im.loading.is_some() {
        area.child(
            controls::action_icon(ActionIcon::Refreshing, color(theme::LINK))
                .label("Loading image"),
        )
    } else if im.original.is_some() {
        area.child(
            ui::label("Preview unavailable. Download to view the original.")
                .wrap()
                .px(12.),
        )
    } else {
        area.child(
            rune::row()
                .items_center()
                .gap(6.)
                .child(ui::label("Image unavailable"))
                .child(icon_button(
                    "chat-image-retry",
                    "Retry",
                    ActionIcon::Refresh,
                    touch,
                    move |s, tx| open(s, offset, index, count, tx),
                )),
        )
    };
    Some(crate::rex_ui::reader_frame(bounds, title, bar, content, im.error, close))
}
