use rune::{El, ScrollSpec, TextEdit, TextStyle, col, el, row};

use super::{color, font};
use crate::{State, theme};

const VIEWPORT: &str = "compact-terminal-input-viewport";
const CARET: &str = "draft-sheet-caret";
const LINE_HEIGHT: f32 = 21.0;
const ACTION_HEIGHT: f32 = 44.0;
pub(super) const COMPACT_HEIGHT: f32 = 74.0;
const HANDLE_HEIGHT: f32 = 22.0;
pub(super) const KEYS_GAP: f32 = 6.0;
const ACTION_GAP: f32 = 2.0;

pub(super) fn draft_font() -> TextStyle {
    font(15.0, 450.0).lh(LINE_HEIGHT)
}

fn footer_clearance(draft: &TextEdit, width: f32, actions_width: f32) -> f32 {
    let available = width - 20.0;
    let beside_actions = available - actions_width - 4.0;
    if beside_actions <= 0.0 {
        return ACTION_HEIGHT;
    }
    let display = draft.is_composing().then(|| draft.display().0);
    let text = display.as_deref().unwrap_or(&draft.text);
    let last_paragraph = text.rsplit('\n').next().unwrap_or_default();
    if last_paragraph.len() > 4096
        || rune::text::Direction::of(last_paragraph).is_some_and(rune::text::Direction::is_rtl)
    {
        return ACTION_HEIGHT;
    }
    let lines = rune::text::measure_lines_with(
        last_paragraph,
        draft_font(),
        Some(available),
        rune::text::RichLayoutOptions::new().wrap_anywhere(),
    );
    let last_range = lines.last().map(|(range, _)| range.clone()).unwrap_or_default();
    if !draft.is_composing() && draft.focus < text.len() - last_paragraph.len() + last_range.start {
        return ACTION_HEIGHT;
    }
    let last_line = &last_paragraph[last_range];
    if rune::text::advance(last_line, draft_font()) <= beside_actions {
        ACTION_HEIGHT - LINE_HEIGHT
    } else {
        ACTION_HEIGHT
    }
}

// A viewport resize does not edit the draft, so Rune's normal edit-time
// reveal does not run. Mark the glyph at an interior caret in the existing
// shaped text, including the cursor inside an unfinished IME composition.
fn caret_glyph(draft: &TextEdit) -> Option<std::ops::Range<usize>> {
    if !draft.focused {
        return None;
    }
    let display;
    let (text, at) = if let Some((preedit, selection)) = draft.preedit() {
        let cursor = selection.map_or(preedit.len(), |(_, end)| end.min(preedit.len()));
        display = draft.display().0;
        (display.as_str(), draft.display_preedit_start() + cursor)
    } else {
        (draft.text.as_str(), draft.focus)
    };
    let glyph = text.get(at..)?.chars().next()?;
    Some(at..at + glyph.len_utf8())
}

pub(super) fn measure_width(s: &mut State, [_, _, width, _]: [f32; 4], tx: &mut rune::Tx) {
    if (s.draft_sheet_width - width).abs() < 0.25 {
        tx.live_only();
    } else {
        s.draft_sheet_width = width;
    }
}

pub(super) fn view(
    s: &State,
    draft: &TextEdit,
    available_height: f32,
    expanded: bool,
    field: El,
    handle: El,
    (actions, actions_width): (El, f32),
    render_keys: impl FnOnce(f32) -> Option<(El, f32)>,
) -> El {
    let header = if crate::chat::visible(s) { 47.0 + 48.0 } else { 47.0 };
    let terminal_height = (available_height - header).max(COMPACT_HEIGHT);
    // Ease from the short-window proportion to the roomy one without
    // jumping a text row when the moving keyboard crosses 460 points.
    let roomy = ((available_height - 360.0) / 200.0).clamp(0.0, 1.0);
    let fraction = 0.93 - 0.08 * roomy;
    let key_bar = render_keys(terminal_height - ACTION_HEIGHT - KEYS_GAP);
    let bar_height = key_bar.as_ref().map_or(0.0, |(_, height)| *height);
    let keys_height = bar_height + if key_bar.is_some() { KEYS_GAP } else { 0.0 };
    let closed = (COMPACT_HEIGHT + keys_height).min(terminal_height);
    let open = (terminal_height * fraction).max(240.0).min(terminal_height).max(closed);
    let rest = if expanded { open } else { closed };
    let height = (rest - s.draft_drag).clamp(closed, open);
    // A tall IME can leave just enough room for the two key-order rows
    // and one editor row. Keep Done and Send reachable. The handle
    // returns when editing finishes or the keyboard retracts.
    let show_handle = height - keys_height >= HANDLE_HEIGHT + ACTION_HEIGHT;
    let handle_height = if show_handle { HANDLE_HEIGHT } else { 0.0 };
    let body_height = (height - handle_height - keys_height - 6.0).max(ACTION_HEIGHT);
    let stacked = expanded && body_height >= 2.0 * ACTION_HEIGHT;
    let clearance = if stacked { footer_clearance(draft, s.draft_sheet_width, actions_width) } else { 0.0 };
    // Reveal full rows as the handle moves. The scroll viewport keeps the
    // caret in view, while the sheet itself can follow the finger continuously.
    let available = (body_height - clearance).max(1.0);
    let viewport_height = if available > ACTION_HEIGHT {
        let complete = ((available - 10.0) / LINE_HEIGHT).floor();
        (complete * LINE_HEIGHT + 10.0).max(ACTION_HEIGHT)
    } else {
        available
    };
    let motion = super::panel_settle();
    let marker = caret_glyph(draft);
    let follow_caret = marker.is_some();
    let field = match marker {
        Some(range) => field.text_highlight(rune::TextHighlight::new(
            range, rune::Color::TRANSPARENT,
        ).key(CARET)),
        None => field,
    };
    // Two complete 21-point lines fit the compact row with one point
    // above and below. Keep the expanded row padding for taller viewports.
    let inset = if viewport_height <= ACTION_HEIGHT { 1.0 } else { 5.0 };
    let viewport = col()
        .key(VIEWPORT)
        .frame_motion(motion)
        .min_w(0.0)
        .h(viewport_height)
        .scroll(ScrollSpec { stick_bottom: true })
        .scroll_margin(inset)
        .scroll_edge_fade(4.0)
        .clip_rounded(10.0)
        .child(field.py(inset).instant_changes());
    let viewport = if follow_caret {
        viewport.on_layout_tx(move |_: &mut State, _, tx| {
            if viewport_height <= ACTION_HEIGHT {
                // Keep the preceding row readable beside the actions.
                tx.scroll_key_to(CARET, inset + LINE_HEIGHT);
            } else {
                tx.scroll_center_unless_visible_in_instant(VIEWPORT, CARET);
            }
            tx.live_only();
        })
    } else { viewport };
    let body = if stacked {
        col().w_full()
            .child(viewport.w_full())
    } else {
        row().w_full().items_center().pr(actions_width)
            .child(viewport.w(0.0).grow(1.0))
    };

    // The dock stays fixed. Give the editor and its actions the same curve
    // as the sheet so their bottom pins stay put throughout the reveal,
    // rather than applying the new Keys height before the sheet has moved.
    let editor_height = height - handle_height - keys_height;
    let editor = col().key("draft-sheet-editor")
        .pin(Some(6.0), None, Some(6.0), Some(0.0))
        .h(editor_height)
        .frame_motion(motion)
        .fill(color(theme::CHROME))
        .clip_rounded(0.0)
        .child(body.key("draft-sheet-body").h(body_height)
            .on_layout_tx(measure_width)
            .frame_motion(motion).radius(11.0).fill(color(theme::FIELD)));
    let actions = actions
        .pin(None, None, Some(if stacked { 8.0 } else { 6.0 }),
            Some((editor_height - ACTION_HEIGHT).clamp(0.0, 7.0)))
        .frame_motion(motion);
    let sheet = col()
        .key("compact-composer")
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .h(height)
        .px(6.0)
        .corners(if expanded { [15.0, 15.0, 0.0, 0.0] } else { [0.0; 4] })
        .fill(color(theme::CHROME))
        .shadow(if expanded { -5.0 } else { 0.0 }, if expanded { 16.0 } else { 0.0 }, color(theme::SCRIM).alpha(0.42))
        .animated_changes()
        .frame_motion(motion)
        // A short keyboard viewport gives the handle's whole row to the key
        // editor. Retiring it with a fade would draw a dash over Reset.
        .children(show_handle.then(|| handle.w_full().h(HANDLE_HEIGHT)
            .instant_changes().transition(rune::Transition::none())))
        // Clip exiting keys as the editor covers their slot. Rune paints
        // departing children last, even above the live text and actions.
        .child(col().key("draft-keys-slot").w_full().h(bar_height)
            .frame_motion(motion).clip_rounded(0.0)
            .children(key_bar.map(|(bar, _)| bar
                .transition(rune::Transition::opacity())
                .transition_motion(rune::Anim::INSTANT, super::motion::response()))))
        .child(editor)
        .child(actions);
    el().key("draft-sheet-dock").w_full().h(COMPACT_HEIGHT).child(sheet)
}

pub(super) fn action_width(count: u8) -> f32 {
    f32::from(count) * (ACTION_HEIGHT + ACTION_GAP) - ACTION_GAP
}

pub(super) fn actions(first: Option<El>, second: Option<El>, send: El) -> (El, f32) {
    let width = action_width(1 + u8::from(first.is_some()) + u8::from(second.is_some()));
    let actions = row().key("compact-composer-actions").h(ACTION_HEIGHT).gap(ACTION_GAP)
        .children(first)
        .children(second)
        .child(send.size(ACTION_HEIGHT, ACTION_HEIGHT).px(0.0));
    (actions, width)
}

// Keep the visual weight smaller than the full 44-point hit target.
pub(super) fn action_tile(primary: bool) -> El {
    let ink = color(theme::LINK);
    let inset = (ACTION_HEIGHT - 34.) / 2.;
    el().size(34., 34.).radius(9.)
        .fill(if primary { ink } else { ink.alpha(0.13) })
        .pin(Some(inset), Some(inset), None, None)
        .a11y_hidden()
}

pub(super) enum ComposerIcon {
    Image,
    Keyboard,
}

pub(super) fn composer_icon(icon: ComposerIcon) -> El {
    let inset = (ACTION_HEIGHT - 20.) / 2.;
    glyph(icon).pin(Some(inset), Some(inset), None, None)
}

pub(super) fn glyph(icon: ComposerIcon) -> El {
    let ink = color(theme::LINK);
    let frame = "M4 2H16Q18 2 18 4V16Q18 18 16 18H4Q2 18 2 16V4Q2 2 4 2Z";
    let shape = rune::Shape::new().stroke_svg(frame, 1.5, rune::LineCap::Round, ink);
    let (key, shape) = match icon {
        ComposerIcon::Image => ("composer-image-icon", shape
            .stroke_svg("M2 15L7 10L10 13L14 9L18 13", 1.5, rune::LineCap::Round, ink)
            .rounded_rect([5., 5., 3., 3.], 1.5, ink)),
        ComposerIcon::Keyboard => {
            let keys = [6., 10.].into_iter().fold(shape, |shape, y| {
                [4.75, 8.25, 11.75, 15.25].into_iter().fold(shape, |shape, x| {
                    shape.rounded_rect([x - 0.85, y - 0.85, 1.7, 1.7], 0.4, ink)
                })
            });
            ("composer-keyboard-icon", keys.stroke_svg("M7 14H13", 1.5, rune::LineCap::Round, ink))
        }
    };
    rune::canvas(shape).key(key)
        .size(20., 20.).a11y_hidden()
}

pub(super) enum SendIcon {
    Stop,
    Enter,
    Send,
    Pending,
    Retry,
}

// Keep a single canvas alive so the outgoing arrow never fades over its replacement.
pub(super) fn send_icon(icon: SendIcon) -> El {
    let ink = color(theme::CANVAS);
    let shape = rune::Shape::new();
    let stroke = rune::LineCap::Round;
    let shape = match icon {
        SendIcon::Stop => shape.rounded_rect([3.5, 3.5, 11., 11.], 2., ink),
        SendIcon::Enter => shape.stroke_svg("M14 4V10H4 M8 6L4 10L8 14", 1.8, stroke, ink),
        SendIcon::Send => shape.stroke_svg("M9 14.5V3.5 M4.5 8L9 3.5L13.5 8", 1.8, stroke, ink),
        SendIcon::Pending => [2., 7.5, 13.].into_iter().fold(shape, |dots, x| {
            dots.rounded_rect([x, 7.5, 3., 3.], 1.5, ink)
        }),
        SendIcon::Retry => shape.stroke_svg(
            "M15 7C14 4 12 3 9 3C1 3 1 15 9 15C12 15 14 13.5 15 11 M15 3V7H11",
            1.8, stroke, ink,
        ),
    };
    let size = 18.0;
    let inset = (ACTION_HEIGHT - size) / 2.0;
    rune::canvas(shape)
        .key("draft-sheet-send-icon")
        .pin(Some(inset), Some(inset), None, None)
        .size(size, size)
        .a11y_hidden()
}
