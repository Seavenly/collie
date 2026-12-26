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

// Match only the suffix composed by terminal::composer::payload. A path
// typed or quoted in the body is still part of the user's message.
pub(super) fn without_uploads<'a>(source: &'a str, images: &[Attachment]) -> &'a str {
    let mut body = source.trim_end();
    for image in images.iter().rev() {
        let path = terminal::clipboard_image::quote_path(&image.path);
        let Some(prefix) = body.strip_suffix(&path) else {
            return source;
        };
        if !prefix.is_empty() && !prefix.ends_with(char::is_whitespace) {
            return source;
        }
        body = prefix.trim_end();
    }
    body
}

// Older servers include one placeholder per Codex image. Remove only
// standalone markers accounted for by the image buttons. Keep raw records
// intact for Copy, Quote and search.
fn caption(source: &str, count: u8) -> std::borrow::Cow<'_, str> {
    const MARKER: &str = "[Image attachment]";
    if count == 0 {
        return source.into();
    }
    if source == "[an image]" {
        return "".into();
    }
    if source.lines().filter(|line| *line == MARKER).count() != usize::from(count) {
        return source.into();
    }
    source
        .lines()
        .filter(|line| *line != MARKER)
        .collect::<Vec<_>>()
        .join("\n")
        .into()
}

pub(super) fn display<'a>(
    c: &'a Chat,
    entry: &'a Entry,
) -> (std::borrow::Cow<'a, str>, &'a [Attachment]) {
    if entry.images > 0 {
        return (caption(&entry.text, entry.images), &[]);
    }
    let key = (entry.offset, entry.index);
    let Some((_, images)) = c.attached.iter().find(|(k, _)| *k == key) else {
        return (entry.text.as_str().into(), &[]);
    };
    (without_uploads(&entry.text, images).into(), images)
}

// Equal bases divide spare space evenly. Once the row can no longer
// accommodate all the buttons, preserve their hit areas and scroll.
pub(super) fn preview_row() -> El {
    row().w_full().min_w(0.).gap(4.).scroll_x()
}

pub(super) fn preview_cell(button: El) -> El {
    button.w(48.).min_w(48.).grow(1.).shrink_by(0.)
}

pub(super) fn strip(key: String, prefix: &str, images: &[Attachment], target: &Target) -> El {
    let mut strip = preview_row().key(key);
    for (i, image) in images.iter().enumerate() {
        strip = strip.child(tile(&format!("{prefix}/{i}"), image, target, i));
    }
    strip
}

fn tile(key: &str, image: &Attachment, target: &Target, i: usize) -> El {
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
    .h(44.)
    .px(0.)
    .center()
    .shrink_by(0.)
    .fill(color(theme::FIELD))
    .preserve_focus_on_press(true);
    preview_cell(match &image.pixels {
        Some(p) => button.child(col().w_full().h(40.).pixels_fit(p, rune::SurfaceFit::Fit)),
        None => button.child(ui::image_glyph()),
    })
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
                .w(92.)
                .min_w(92.)
                .grow(1.)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_require_matching_attachments() {
        let raw = "Intro\n[Image attachment]\n[Image attachment]\nLast";
        assert_eq!(caption(raw, 2), "Intro\nLast");
        assert_eq!(caption(raw, 1), raw);
        assert_eq!(caption(raw, 0), raw);
        assert_eq!(caption("[an image]", 1), "");
        assert_eq!(caption("[an image]", 0), "[an image]");
        assert_eq!(
            caption("A literal [Image attachment]", 1),
            "A literal [Image attachment]"
        );
    }

    #[test]
    fn remove_only_the_complete_appended_suffix() {
        let images = ["/a.png", "/b c.png"].map(|path| Attachment {
            path: path.into(),
            pixels: None,
        });
        assert_eq!(
            without_uploads("Explain /a.png \n/a.png '/b c.png'", &images),
            "Explain /a.png"
        );
        assert_eq!(without_uploads("/a.png '/b c.png'", &images), "");
        for raw in [
            "see /a.png",
            "see /x/a.png '/b c.png'",
            "quoted /a.png '/b c.png' inside",
        ] {
            assert_eq!(without_uploads(raw, &images), raw);
        }
    }
}
