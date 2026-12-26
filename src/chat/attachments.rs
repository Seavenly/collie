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

// Codex CLI puts metadata in text blocks on each side of the binary
// part. Strip only a complete, numbered wrapper tied to an actual image.
// Its temporary path is never a download source.
fn codex_caption(mut source: &str, count: u8) -> Option<&str> {
    for index in 1..=count {
        let prefix = format!("<image name=[Image #{index}] path=\"");
        let header = source.strip_prefix(&prefix)?;
        let (path, rest) = header.split_once("\">\n[Image attachment]\n</image>")?;
        if path.is_empty() || path.contains(['\n', '\r', '"']) {
            return None;
        }
        source = rest.trim_start();
    }
    for index in 1..=count {
        let label = format!("[Image #{index}]");
        let Some(rest) = source.strip_prefix(&label) else {
            break;
        };
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            break;
        }
        source = rest.trim_start();
    }
    Some(source)
}

// Older servers include one placeholder per Codex image. Remove only
// standalone markers accounted for by the image buttons. Keep raw records
// intact for Copy, Quote and search.
fn caption(source: &str, count: u8) -> std::borrow::Cow<'_, str> {
    const MARKER: &str = "[Image attachment]";
    if count == 0 {
        return source.into();
    }
    if let Some(text) = codex_caption(source, count) {
        return text.into();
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

// Terminal paste places the reference before the caption. Chat appends it.
// On a later visit only recover complete Collie upload tokens at either edge.
// They are links, never permission to fetch a path while rendering history.
fn upload_path(token: &str) -> Option<&str> {
    let path = token
        .strip_prefix('\'')
        .and_then(|t| t.strip_suffix('\''))
        .unwrap_or(token);
    let (root, name) = path.rsplit_once("/clipboard-images/collie-")?;
    let id = if let Some(file) = name.strip_prefix("file-") {
        let (id, extension) = file.split_once('.')?;
        if !(1..=12).contains(&extension.len())
            || !extension.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return None;
        }
        id
    } else {
        name.strip_prefix("image-")?.strip_suffix(".png")?
    };
    (root.starts_with('/')
        && !root.split('/').any(|part| matches!(part, "." | ".."))
        && !root.contains(char::is_control)
        && id.len() == 32
        && id.bytes().all(|c| c.is_ascii_hexdigit()))
    .then_some(path)
}

fn historical(mut text: &str) -> (&str, Vec<Attachment>) {
    let mut images = Vec::new();
    if !text.contains("/clipboard-images/collie-") {
        return (text, images);
    }
    while images.len() < 24 {
        let token = text.split_whitespace().next().unwrap_or("");
        let Some(path) = upload_path(token.trim_end_matches('.')) else {
            break;
        };
        images.push(Attachment {
            path: path.into(),
            pixels: None,
        });
        text = text[token.len()..].trim_start();
    }
    let first = images.len();
    while images.len() < 24 {
        let Some(token) = text.split_whitespace().next_back() else {
            break;
        };
        let Some(path) = upload_path(token) else {
            break;
        };
        let Some(body) = text.strip_suffix(token) else {
            break;
        };
        if body.trim_end().ends_with(':') || body.starts_with('>') {
            break;
        }
        images.push(Attachment {
            path: path.into(),
            pixels: None,
        });
        text = body.trim_end();
    }
    images[first..].reverse();
    (text, images)
}

pub(super) fn copy_text(entry: &Entry) -> std::borrow::Cow<'_, str> {
    let body = caption(&entry.text, entry.images);
    if entry.images > 0 && body.is_empty() {
        return "[Image attachment]".into();
    }
    body
}

pub(super) fn display<'a>(
    c: &'a Chat,
    entry: &'a Entry,
) -> (
    std::borrow::Cow<'a, str>,
    std::borrow::Cow<'a, [Attachment]>,
) {
    if entry.images > 0 {
        return (
            caption(&entry.text, entry.images),
            std::borrow::Cow::Borrowed(&[]),
        );
    }
    let key = (entry.offset, entry.index);
    let Some((_, images)) = c.attached.iter().find(|(k, _)| *k == key) else {
        if entry.kind == collie_protocol::chat::Kind::User && !c.archive {
            let (body, links) = historical(&entry.text);
            return (body.into(), links.into());
        }
        return (entry.text.as_str().into(), std::borrow::Cow::Borrowed(&[]));
    };
    (
        without_uploads(&entry.text, images).into(),
        images.as_slice().into(),
    )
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
    let file = image.path.contains("/clipboard-images/collie-file-");
    let label = if file { "Open file" } else { "Preview image" };
    let path = image.path.clone();
    let button = ui::chrome_button(key, "", false, move |s, tx| {
        if s.snapshot.selected.as_ref() == Some(&target)
            && let Some(link) = collie::terminal_screen::WebLink::file(std::path::Path::new(&path))
        {
            crate::rex_ui::preview(s, &target, &link, tx);
        }
    })
    .label(format!("{label} {}", i + 1))
    .help(label)
    .h(44.)
    .px(0.)
    .center()
    .shrink_by(0.)
    .fill(color(theme::FIELD))
    .preserve_focus_on_press(true);
    preview_cell(match &image.pixels {
        Some(p) => button.child(col().w_full().h(40.).pixels_fit(p, rune::SurfaceFit::Fit)),
        None if file => button.child(
            row()
                .items_center()
                .gap(4.)
                .child(controls::action_icon(
                    controls::ActionIcon::Document,
                    color(theme::LINK),
                ))
                .child(
                    ui::label(
                        image
                            .path
                            .rsplit('.')
                            .next()
                            .unwrap_or("file")
                            .to_ascii_uppercase(),
                    )
                    .truncate()
                    .min_w(0.),
                ),
        ),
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
                        &format!("Remove attachment {}", i + 1),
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
    fn terminal_uploads_are_links_only_at_message_boundaries() {
        let path = "/home/demo/.local/state/collie-hq/clipboard-images/collie-image-0123456789abcdef0123456789abcdef.png";
        for value in [format!("{path}. Check this"), format!("Check this {path}")] {
            let (body, images) = historical(&value);
            assert_eq!(body, "Check this");
            assert_eq!(images[0].path, path);
            assert!(images[0].pixels.is_none());
        }
        for raw in [
            format!("Literal reference: {path}"),
            format!("Read {path} tomorrow"),
            format!("> {path}"),
            format!("{path}.bak"),
            format!("/../{path}"),
        ] {
            assert!(historical(&raw).1.is_empty());
        }
    }

    #[test]
    fn codex_clipboard_caption_preserves_user_text() {
        let header = "<image name=[Image #1] path=\"/tmp/codex-clipboard-test.png\">\n[Image attachment]\n</image>";
        let raw = format!("{header}\n[Image #1] See [Image #1] for details.");
        assert_eq!(caption(&raw, 1), "See [Image #1] for details.");
        assert_eq!(caption(&raw, 0), raw);
        assert_eq!(caption(header, 1), "");
        assert_eq!(
            caption("Explain <image> and [Image #1]", 1),
            "Explain <image> and [Image #1]"
        );
    }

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
