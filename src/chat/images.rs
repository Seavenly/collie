//! Keep at most one decoded attachment in a visit, with no disk cache.
use super::*;
use crate::{
    theme,
    ui::{chrome_button, color},
};
use collie::worker::download::Content;
use rune::{El, col};

pub(super) struct Image {
    offset: u64,
    index: u8,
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

pub(super) fn view(c: &Chat, e: &Entry, touch: bool) -> El {
    let mut list = col().w_full().gap(4.);
    for index in 0..e.images {
        let offset = e.offset;
        let current = c
            .image
            .as_ref()
            .filter(|im| im.offset == offset && im.index == index);
        let text = match current {
            Some(im) if im.loading.is_some() => "Cancel image",
            Some(im) if im.pixels.is_some() => "Hide image",
            Some(_) => "Image unavailable · Retry",
            None => "View image",
        };
        let owner = c.owner.clone();
        let generation = c.generation.clone();
        let title = if e.images > 1 {
            format!("{text} {}", index + 1)
        } else {
            text.into()
        };
        list = list.child(
            chrome_button(
                &format!("chat-image/{offset}/{index}"),
                &title,
                false,
                move |s, tx| {
                    if !visible(s) && !s.chat.as_ref().is_some_and(|c| c.archive) {
                        return;
                    }
                    let Some(chat) = s
                        .chat
                        .as_mut()
                        .filter(|c| c.owner == owner && c.generation == generation)
                    else {
                        return;
                    };
                    if chat.image.take().is_some_and(|im| {
                        im.offset == offset
                            && im.index == index
                            && (im.loading.is_some() || im.pixels.is_some())
                    }) {
                        return;
                    }
                    let loading = s
                        .hq_worker
                        .as_ref()
                        .and_then(|w| w.chat_image(&owner, &generation, offset, index).ok());
                    chat.image = Some(Image {
                        offset,
                        index,
                        loading,
                        pixels: None,
                    });
                    tx.wake_after(Duration::from_millis(80));
                },
            )
            .h(if touch { 44. } else { 28. }),
        );
        if let Some(pixels) = current.and_then(|im| im.pixels.as_ref()) {
            let (w, h) = pixels.size();
            list = list.child(
                col()
                    .w_full()
                    .h((420. * h as f32 / w as f32).clamp(100., 440.))
                    .fill(color(theme::FIELD))
                    .pixels_fit(pixels, rune::SurfaceFit::Fit)
                    .label("Conversation image"),
            );
        }
    }
    list
}
