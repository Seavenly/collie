//! Message presentation shared by Chat and the decision inbox. The caller owns
//! navigation, selection actions and delivery to the correct conversation.
pub(crate) mod composer;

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

const LIST_PAD: f32 = 10.;
const MESSAGE_PAD: f32 = 4.;
pub(crate) const ROW_GAP: f32 = 6.;

/// Callers provide message data and optional presentation elements. The renderer
/// has no access to an agent, session, transport, or decision.
pub(crate) enum Message<'a> {
    Prompt {
        text: &'a str,
        attachments: Option<El>,
        status: Option<El>,
    },
    Reply {
        markdown: Markdown,
        code_key: String,
    },
}

pub(crate) struct ConversationView {
    style: MarkdownStyle,
    touch: bool,
}

impl ConversationView {
    pub(crate) fn new(column_width: f32, touch: bool) -> Self {
        let width = column_width - 2. * (LIST_PAD + MESSAGE_PAD);
        let style = ui::markdown::style(font(14., 400.).lh(21.)).text_width(width);
        Self { style, touch }
    }

    pub(crate) fn message(&self, card: El, message: Message<'_>) -> El {
        match message {
            Message::Prompt {
                text,
                attachments,
                status,
            } => prompt(card, text, attachments, status),
            Message::Reply { markdown, code_key } => {
                reply(card, markdown, code_key, self.touch, &self.style)
            }
        }
    }
}

/// Keep the reading column separate from its scroll surface so callers can
/// interleave notices and tools, or track a history anchor on the viewport.
pub(crate) fn rows(list: El) -> El {
    list.w_full()
        .min_w(0.)
        .padding(LIST_PAD)
        .gap(ROW_GAP)
        .shrink_by(0.)
}

pub(crate) fn viewport(key: &str) -> El {
    col()
        .key(key)
        .w_full()
        .min_w(0.)
        .min_h(0.)
        .items_center()
        .scroll(rune::ScrollSpec::stick_bottom())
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

pub(crate) fn prompt_fill() -> rune::Color {
    color(theme::PANEL).mix(color(theme::ACCENT), 0.12)
}

fn prompt_text(caption: &str) -> El {
    style_prompt(text(caption))
}

fn style_prompt(body: El) -> El {
    body.font(font(14., 400.).lh(20.))
        .color(ui::readable_ink(color(theme::TEXT), prompt_fill(), 4.5))
        .wrap_anywhere()
        .selectable(true)
}

/// A prompt that ran a slash command starts with it. It shows as a chip, so a
/// skill reads apart from typed text.
static COMMAND_ICON: rune::Icon = rune::Icon {
    name: "collie-command",
    view: 16.,
    body: r#"<path fill="currentColor" d="M8 1.5Q8.6 6.6 13.5 7.4Q8.6 8.2 8 13.5Q7.4 8.2 2.5 7.4Q7.4 6.6 8 1.5Z"/>"#,
};

pub(crate) fn chat_prompt(
    card: El,
    caption: &str,
    command: &str,
    strip: Option<El>,
    status: Option<El>,
) -> El {
    let command = caption
        .strip_prefix(command)
        .filter(|rest| !command.is_empty() && rest.chars().next().is_none_or(char::is_whitespace))
        .map_or(0, |_| command.len());
    if command == 0 && !caption.contains("collie://") {
        return prompt(card, caption, strip, status);
    }
    let mut spans = Vec::new();
    let mut links = Vec::new();
    let ink = ui::readable_ink(color(theme::LINK), prompt_fill(), 4.5);
    for (span, link) in collie::terminal_screen::prose_links(caption) {
        if link.is_reference() || link.is_session() || link.report().is_some() {
            spans.push(
                rune::Span::new(span.start, span.end)
                    .color(ink)
                    .underline(ink),
            );
            links.push(rune::Link::new(span, link.url));
        }
    }
    if command > 0 {
        spans.push(rune::Span::new(0, command).mono());
    }
    let mut body = style_prompt(rune::rich(caption, spans));
    if command > 0 {
        let chip = prompt_fill().mix(color(theme::ACCENT), 0.3);
        let chip = rune::PillStyle::new()
            .bg(chip)
            .fg(ui::readable_ink(color(theme::ACCENT_TEXT), chip, 4.5))
            .icon(&COMMAND_ICON);
        body = body.pill(0..command, chip);
    }
    for link in links {
        body = body.link(link);
    }
    let body = body.on_link(crate::terminal::links::open_chat);
    prompt_surface(card.child(prompt_row(body, status)).children(strip))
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

fn reply(card: El, markdown: Markdown, code_key: String, touch: bool, style: &MarkdownStyle) -> El {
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
