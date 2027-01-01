//! One full image and a bounded, memory cache of small previews.
use super::*;
use crate::ui::ActionAvailability;
use crate::{
    theme,
    ui::{chrome_button, color},
};
use collie::worker::download::Content;
use rune::{El, col};
use std::sync::{Arc, mpsc};

type Key = (u64, u8);

#[derive(Default)]
pub(super) struct Thumbnails {
    wanted: std::collections::BTreeSet<Key>,
    cache: std::collections::VecDeque<(Key, Option<rune::Pixels>)>,
    pending: Option<(Key, server_api::chat::Pending<Content>)>,
}

impl Thumbnails {
    pub(super) fn park(&mut self) {
        self.pending = None;
        self.wanted.clear();
        self.cache.retain(|(_, pixels)| pixels.is_some());
        self.cache.truncate(8);
    }

    pub(super) fn start(
        &mut self,
        worker: Option<&server_api::Worker>,
        owner: &str,
        generation: &str,
        tx: &mut Tx,
    ) {
        if self.pending.is_some() || crate::polling::current().saver {
            return;
        }
        while let Some(key) = self.wanted.pop_first() {
            if self.cache.iter().any(|(k, _)| *k == key) {
                continue;
            }
            if let Some(rx) =
                worker.and_then(|w| w.chat_thumbnail(owner, generation, key.0, key.1).ok())
            {
                self.pending = Some((key, rx));
                tx.wake_after(Duration::from_millis(60));
                break;
            }
        }
    }

    pub(super) fn poll(&mut self, tx: &mut Tx) -> bool {
        let Some((key, rx)) = self.pending.take() else {
            return false;
        };
        let pixels = match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                self.pending = Some((key, rx));
                tx.wake_after(Duration::from_millis(80));
                return false;
            }
            Ok(Ok(Content::Image {
                width,
                height,
                rgba,
            })) if width <= 288 && height <= 192 => {
                Some(rune::Pixels::from_rgba(width, height, rgba))
            }
            _ => None,
        };
        self.cache.push_front((key, pixels));
        self.cache.truncate(48);
        tx.wake_after(Duration::ZERO);
        true
    }

    pub(super) fn loaded(&self, key: Key) -> Option<&rune::Pixels> {
        self.cache.iter().find(|(k, _)| *k == key)?.1.as_ref()
    }
}

pub(super) struct Image {
    zoom: crate::ui::image_reader::Zoom,
    offset: u64,
    pub(super) index: u8,
    count: u8,
    loading: Option<server_api::chat::Pending<server_api::chat::AttachmentImage>>,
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
        .server_worker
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

/// All conversation images share one preview size and visibility policy.
/// Prefer the draft pixels while they are still available.
/// A sent image's thumbnail height. The cell keeps the same inset on every
/// side, so its width follows the picture instead of filling the row.
const THUMB_HEIGHT: f32 = 88.;
const THUMB_INSET: f32 = 8.;
const THUMB_CELL: f32 = THUMB_HEIGHT + 2. * THUMB_INSET;

/// The thumbnail's width at full height. Panoramas and slivers stay within
/// three heights and half a height.
fn thumbnail_width(pixels: &rune::Pixels) -> f32 {
    let (w, h) = pixels.size();
    if w == 0 || h == 0 {
        return THUMB_HEIGHT;
    }
    (THUMB_HEIGHT * w as f32 / h as f32).clamp(THUMB_HEIGHT / 2., THUMB_HEIGHT * 3.)
}

/// Size a conversation image button around its picture. A scrolling row
/// never shrinks its children, so each cell grows from the minimum hit area
/// up to its picture's width. A short row shares its space evenly, then
/// scrolls once every cell is at the minimum.
pub(super) fn thumbnail(
    mut button: El,
    icon: El,
    local: Option<&rune::Pixels>,
    source: Option<(&Chat, Key)>,
) -> El {
    if let Some(pixels) = local.or_else(|| source.and_then(|(c, key)| c.thumbnails.loaded(key))) {
        let width = thumbnail_width(pixels) + 2. * THUMB_INSET;
        return button
            .w(48.)
            .min_w(48.)
            .max_w(width)
            .grow(1.)
            .shrink_by(0.)
            .h(THUMB_CELL)
            .padding(THUMB_INSET)
            .child(
                col()
                    .w_full()
                    .h(THUMB_HEIGHT)
                    .pixels_fit(pixels, rune::SurfaceFit::Fit),
            );
    }
    button = button.child(icon);
    if let Some((c, key)) = source
        && !crate::polling::current().saver
        && !c.thumbnails.cache.iter().any(|(k, _)| *k == key)
    {
        let identity = (c.owner.clone(), c.generation.clone());
        // Hold a square slot of the loaded height so the row barely moves.
        button = button
            .w(48.)
            .max_w(THUMB_CELL)
            .grow(1.)
            .h(THUMB_CELL)
            .on_drawn_layout_tx(move |s: &mut State, [_, y, _, height], tx| {
                tx.live_only();
                let Some(c) = s.chat.as_mut() else { return };
                if c.owner != identity.0
                    || c.generation != identity.1
                    || c.image.is_some()
                    || c.thumbnails
                        .pending
                        .as_ref()
                        .is_some_and(|(k, _)| *k == key)
                    || c.thumbnails.cache.iter().any(|(k, _)| *k == key)
                    || y + height <= c.viewport_top
                    || y >= c.viewport_top + c.viewport_height
                {
                    return;
                }
                if c.thumbnails.wanted.len() < 48 && c.thumbnails.wanted.insert(key) {
                    tx.wake_after(Duration::ZERO);
                }
            });
    } else {
        button = button.w(48.);
    }
    button.min_w(48.).shrink_by(0.)
}

/// Which of a record's thumbnails a build would show or request: loaded,
/// or already settled in the cache. A cached transcript row rebuilds when
/// either changes.
pub(super) fn stamp(c: &Chat, offset: u64) -> u64 {
    c.thumbnails.cache.iter().filter(|((at, i), _)| *at == offset && *i < 32).fold(0, |bits, ((_, i), pixels)| {
        bits | (u64::from(pixels.is_some()) << (2 * i)) | (1 << (2 * i + 1))
    })
}

pub(super) fn view(c: &Chat, e: &Entry, _touch: bool) -> El {
    let mut strip = attachments::preview_row();
    let offset = e.offset;
    let count = e.images;
    for index in 0..count {
        let owner = c.owner.clone();
        let generation = c.generation.clone();
        let label = format!("View image {} of {count}", index + 1);
        let button = chrome_button(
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
        .h(44.)
        .px(3.)
        .center()
        .fill(color(theme::FIELD));
        let mut icon = rune::row()
            .items_center()
            .gap(4.)
            .child(crate::ui::image_glyph());
        if count > 1 {
            icon = icon.child(crate::ui::label((index + 1).to_string()));
        }
        strip = strip.child(thumbnail(button, icon, None, Some((c, (offset, index)))));
    }
    strip
}

pub(crate) fn viewer_open(s: &State) -> bool {
    s.chat
        .as_ref()
        .is_some_and(|c| c.image.is_some() && (c.archive || visible(s)))
}

pub(crate) fn viewer(s: &State, bounds: [f32; 4], touch: bool, titlebar: f32) -> Option<El> {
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
    if !c.archive
        && let Some(pixels) = &im.pixels
    {
        bar = bar.child(markup::edit_button(pixels, None, touch));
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
    Some(crate::rex_ui::reader_frame(
        bounds, titlebar, title, bar, content, im.error, close,
    ))
}
