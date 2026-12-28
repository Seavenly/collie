//! Shared multiline editor. Bind editing and submission at the call site so
//! displaying the same editor never grants a route to a different conversation.
use crate::{
    theme,
    ui::{color, font},
};
use rune::{Align, El, ScrollSpec, TextEdit, TextStyle, col, text_input};

pub(crate) const LINE_HEIGHT: f32 = 21.;
const PAD_Y: f32 = 5.;
const MIN_HEIGHT: f32 = 44.;

pub(crate) fn draft_font() -> TextStyle {
    font(15., 450.).lh(LINE_HEIGHT)
}

pub(crate) fn field(key: &str, name: &str, placeholder: &str, draft: &TextEdit) -> El {
    text_input(draft, draft_font())
        .key(key)
        .label(name)
        .placeholder(placeholder, color(theme::MUTED))
        .align_y(Align::Center)
        .w_full()
        .min_w(0.0)
        .min_h(MIN_HEIGHT)
        .px(10.0)
        .py(PAD_Y)
        .wrap_anywhere()
        .reveal_caret_on_focus(true)
        .color(color(theme::TEXT))
}

pub(crate) enum Height {
    Fixed,
    Growing { lines: usize, limit: f32 },
}

impl Height {
    pub(crate) fn lines(lines: usize) -> Self {
        Self::Growing {
            lines,
            limit: lines as f32 * LINE_HEIGHT + 2. * PAD_Y,
        }
    }
}

pub(crate) fn viewport(field: El, key: &str, height: Height) -> El {
    let editor = match height {
        Height::Growing { lines, limit } => rune::auto_grow(field, 1, lines)
            .min_h(MIN_HEIGHT)
            .max_h(limit.max(MIN_HEIGHT)),
        Height::Fixed => col()
            .h(MIN_HEIGHT)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(field),
    };
    editor
        .key(key)
        .min_w(0.)
        .fill(color(theme::FIELD))
        .radius(6.)
        .clip_rounded(6.)
        .scroll_edge_fade(6.)
}
