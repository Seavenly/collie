//! Message presentation shared by Chat and the decision inbox. The caller owns
//! navigation, selection actions and delivery to the correct conversation.
use crate::{
    command_ui, theme,
    ui::{
        self, color,
        controls::{ActionIcon, icon_button},
        font,
    },
};
use rune::{El, col, row, text};
use rune_kit::{Markdown, MarkdownStyle};

pub(crate) const LIST_PAD: f32 = 10.;
pub(crate) const MESSAGE_PAD: f32 = 4.;
pub(crate) const ROW_GAP: f32 = 6.;

pub(crate) fn style(width: f32) -> MarkdownStyle {
    ui::markdown::style(font(14., 400.).lh(21.)).text_width(width)
}

pub(crate) fn card(key: String, label: &str) -> El {
    col()
        .key(key)
        .w_full()
        .min_w(0.)
        .gap(4.)
        .role("group")
        .label(label)
        .help(label)
        .selection_group(true)
}

pub(crate) fn prompt(card: El, caption: &str, strip: Option<El>, status: Option<El>) -> El {
    prompt_surface(prompt_body(card, caption, strip, status))
}

pub(super) fn prompt_fill() -> rune::Color {
    color(theme::PANEL).mix(color(theme::ACCENT), 0.12)
}

fn prompt_text(caption: &str) -> El {
    text(caption)
        .font(font(14., 400.).lh(20.))
        .color(ui::readable_ink(color(theme::TEXT), prompt_fill(), 4.5))
        .wrap_anywhere()
        .selectable(true)
}

fn prompt_body(card: El, caption: &str, strip: Option<El>, status: Option<El>) -> El {
    if caption.is_empty()
        && let Some(images) = strip
    {
        return card.child(prompt_row(images, status));
    }
    card.child(prompt_row(prompt_text(caption), status))
        .children(strip)
}

fn prompt_row(body: El, status: Option<El>) -> El {
    row()
        .w_full()
        .min_w(0.)
        .gap(5.)
        .items_end()
        .child(body.grow(1.).min_w(0.))
        .children(status)
}

fn prompt_surface(content: El) -> El {
    col().w_full().min_w(0.).pl(22.).child(
        content
            .fill(prompt_fill())
            .border(1., color(theme::ACCENT).alpha(0.45))
            .radius(9.)
            .px(12.)
            .py(9.),
    )
}

pub(crate) fn reply(
    card: El,
    markdown: Markdown,
    code_key: String,
    touch: bool,
    style: &MarkdownStyle,
) -> El {
    card.px(MESSAGE_PAD).py(5.).child(
        markdown
            .code_frame_key((&code_key, touch))
            .code_frame(move |block, frame| {
                let source = frame.source.to_owned();
                col()
                    .w_full()
                    .min_w(0.)
                    .child(
                        row()
                            .items_center()
                            .w_full()
                            .child(
                                ui::label(frame.language.unwrap_or("Code").to_owned())
                                    .min_w(0.)
                                    .grow(1.)
                                    .truncate(),
                            )
                            .child(icon_button(
                                &format!("{code_key}/{}", frame.index),
                                "Copy code",
                                ActionIcon::Copy,
                                touch,
                                move |_, tx| {
                                    command_ui::navigation::copy_and_announce(
                                        tx,
                                        source.clone(),
                                        "Code copied",
                                    );
                                },
                            )),
                    )
                    .child(block)
            })
            .render(style),
    )
}
