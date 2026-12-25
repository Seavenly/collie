//! Keep at most one decoded attachment in a visit, with no disk cache.
use super::*;
use crate::ui::ActionAvailability;
use crate::{
    theme,
    ui::{chrome_button, color},
};
use collie::worker::download::Content;
use rune::{El, col};

pub(super) struct Image {
    offset: u64,
    index: u8,
    count: u8,
    loading: Option<hq::chat::Pending<Content>>,
    pub(super) pixels: Option<rune::Pixels>,
}

pub(super) fn poll(c: &mut Chat, tx: &mut Tx) -> bool {
    let Some(image) = &mut c.image else {
        return false;
    };
    let Some(pending) = &image.loading else {
        return false;
    };
    match pending.try_recv() {
        Err(TryRecvError::Empty) => {
            tx.wake_after(Duration::from_millis(80));
            return false;
        }
        Ok(Ok(Content::Image {
            width,
            height,
            rgba,
        })) => image.pixels = Some(rune::Pixels::from_rgba(width, height, rgba)),
        _ => {}
    }
    image.loading = None;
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
        offset,
        index,
        count,
        loading,
        pixels: None,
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
    s.chat.as_ref().is_some_and(|c| c.image.is_some() && (c.archive || visible(s)))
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
    bar = bar.child(controls::close_button("chat-image-close", touch, close).press_on_return());
    let area = col()
        .key("chat-image-area")
        .w_full()
        .grow(1.)
        .min_h(0.)
        .center();
    let content = if let Some(p) = &im.pixels {
        area.pixels_fit(p, rune::SurfaceFit::Fit).label(&title)
    } else if im.loading.is_some() {
        area.child(
            controls::action_icon(ActionIcon::Refreshing, color(theme::LINK))
                .label("Loading image"),
        )
    } else {
        area.child(chrome_button(
            "chat-image-retry",
            "Image unavailable · Retry",
            false,
            move |s, tx| open(s, offset, index, count, tx),
        ))
    };
    Some(crate::rex_ui::reader_frame(
        bounds, title, bar, content, None, close,
    ))
}
