//! Keep upload references out of the text editor. Only compose them at send time.
use super::*;
use crate::ui::ActionAvailability;
use crate::{
    theme,
    ui::{self, color, controls},
};
use rune::{El, col, row};

#[derive(Clone)]
pub(crate) struct Attachment {
    pub path: String,
    pub pixels: Option<rune::Pixels>,
}

pub(crate) fn draft_images<'a>(s: &'a State, review: bool, target: &Target) -> &'a [Attachment] {
    if review {
        return &[];
    }
    s.compact_images
        .get(target)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(crate) fn attach(
    s: &mut State,
    target: &Target,
    owner: &str,
    path: String,
    pixels: Option<rune::Pixels>,
    tx: &mut Tx,
) -> bool {
    if !visible(s) || !agent(s).is_some_and(|a| a.id == owner && a.target == *target) {
        return false;
    }
    s.compact_drafts.entry(target.clone()).or_default();
    s.compact_images
        .entry(target.clone())
        .or_default()
        .push(Attachment { path, pixels });
    terminal::composer::draft_changed(s, false, target);
    tx.focus_when_shown("compact-terminal-input", false);
    true
}

pub(super) fn display<'a>(
    c: &'a Chat,
    source: &'a str,
) -> (std::borrow::Cow<'a, str>, Vec<&'a Attachment>) {
    let mut text = std::borrow::Cow::Borrowed(source);
    let mut images = Vec::new();
    for image in &c.attached {
        let path = terminal::clipboard_image::quote_path(&image.path);
        if let Some(i) = text.find(&path) {
            text.to_mut().replace_range(i..i + path.len(), "");
            images.push(image);
        }
    }
    if let std::borrow::Cow::Owned(t) = &mut text {
        t.truncate(t.trim_end().len());
    }
    (text, images)
}

pub(super) fn tile(key: &str, image: &Attachment, target: &Target, i: usize) -> El {
    let target = target.clone();
    let path = image.path.clone();
    let button = ui::chrome_button(key, "", false, move |s, tx| {
        if s.snapshot.selected.as_ref() == Some(&target)
            && let Some(link) = collie::terminal_screen::WebLink::file(std::path::Path::new(&path))
        {
            crate::rex_ui::preview(s, &target, &link, tx);
        }
    })
    .label(format!("Preview image {}", i + 1))
    .help("Preview image")
    .size(52., 44.)
    .px(0.)
    .center()
    .shrink_by(0.)
    .fill(color(theme::FIELD))
    .preserve_focus_on_press(true);
    match &image.pixels {
        Some(p) => button.child(col().size(48., 40.).pixels_fit(p, rune::SurfaceFit::Fit)),
        None => button.child(ui::image_glyph()),
    }
}

pub(crate) fn view(s: &State, target: &Target, sending: bool) -> El {
    let mut strip = row()
        .key("chat-draft-images")
        .w_full()
        .min_w(0.)
        .gap(6.)
        .px(8.)
        .py(2.)
        .scroll_x();
    for (i, a) in draft_images(s, false, target).iter().enumerate() {
        let target = target.clone();
        let path = a.path.clone();
        let remove = if i == 0 {
            "chat-remove-attachment".to_owned()
        } else {
            format!("chat-remove-attachment/{i}")
        };
        strip = strip.child(
            row()
                .key(format!("draft-image/{i}"))
                .items_center()
                .shrink_by(0.)
                .fill(color(theme::FIELD))
                .radius(6.)
                .child(tile(&format!("chat-preview-attachment/{i}"), a, &target, i))
                .child(
                    controls::icon_button(
                        &remove,
                        &format!("Remove image {}", i + 1),
                        controls::ActionIcon::Close,
                        true,
                        move |s, tx| {
                            let Some(images) = s.compact_images.get_mut(&target) else {
                                return;
                            };
                            if images.get(i).is_none_or(|a| a.path != path) {
                                return;
                            }
                            images.remove(i);
                            if images.is_empty() {
                                s.compact_images.remove(&target);
                            }
                            terminal::composer::draft_changed(s, false, &target);
                            tx.focus_when_shown("compact-terminal-input", false);
                        },
                    )
                    .disable_action_if(sending),
                ),
        );
    }
    strip
}
