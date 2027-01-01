//! Layout can be wide and still need touch targets, for example on an unfolded phone.
use rune::{El, Tx};

use super::chrome_button;
use crate::State;

pub(crate) const PROVIDER_ICON_SIZE: f32 = 16.;

// 24-unit paths from Lobe Icons (claude-color.svg and openai.svg).
// https://github.com/lobehub/lobe-icons/tree/master/packages/static-svg/icons
pub(crate) fn provider_icon(provider: collie::server_api::Provider) -> El {
    use crate::{theme, ui::color};
    use collie::server_api::Provider;
    use rune::{Area, FillRule, Path};
    use std::sync::LazyLock;

    // Share only the immutable geometry. Colors follow the current window theme.
    static CLAUDE: LazyLock<Area> = LazyLock::new(|| {
        Area::new(
            &Path::from_svg(include_str!("../../assets/providers/claude.path")),
            FillRule::NonZero,
        )
    });
    static CODEX: LazyLock<Area> = LazyLock::new(|| {
        Area::new(
            &Path::from_svg(include_str!("../../assets/providers/openai.path")),
            FillRule::EvenOdd,
        )
    });
    let (area, ink) = match provider {
        Provider::Claude => (&*CLAUDE, theme::CLAUDE_ICON),
        Provider::Codex => (&*CODEX, theme::CODEX_ICON),
    };
    let logo = rune::Shape::new().view_box(24., 24.).fill_area(area, color(ink));
    rune::canvas(logo)
        .size(PROVIDER_ICON_SIZE, PROVIDER_ICON_SIZE)
        .shrink_by(0.)
        .role("img")
        .label(provider.name())
        .help(provider.name())
}

/// Confirmation belongs to the view that requested the write. Replacing
/// that view or starting a new copy invalidates the previous callback.
#[derive(Default)]
pub(crate) enum CopyState {
    #[default]
    Idle,
    Pending(std::sync::Arc<()>),
    Copied,
    Failed,
}

impl CopyState {
    pub fn write(
        s: &mut State,
        tx: &mut Tx,
        field: fn(&mut State) -> &mut Self,
        text: String,
        success: &'static str,
    ) {
        let ticket = std::sync::Arc::new(());
        *field(s) = Self::Pending(ticket.clone());
        tx.copy_then(text, move |s: &mut State, result, tx| {
            let state = field(s);
            if !matches!(state, Self::Pending(current) if std::sync::Arc::ptr_eq(current, &ticket)) {
                return;
            }
            let message = match result {
                Ok(()) => {
                    *state = Self::Copied;
                    success
                }
                Err(rune::CopyError::Superseded) => {
                    *state = Self::Idle;
                    return;
                }
                Err(_) => {
                    *state = Self::Failed;
                    "Copy failed. Try again."
                }
            };
            tx.announce(message, rune::LiveRegion::Polite);
        });
    }

    pub fn copied(&self) -> bool {
        matches!(self, Self::Copied)
    }

    pub fn failed(&self) -> bool {
        matches!(self, Self::Failed)
    }
}

/// Pair with a status label that gives the same information in text.
pub(crate) fn progress_track(fraction: f32, ink: rune::Color) -> El {
    rune::row()
        .min_w(0.)
        .h(4.)
        .radius(2.)
        .a11y_hidden()
        .fill(super::color(crate::theme::BORDER))
        .child(
            rune::el().w_frac(fraction.clamp(0., 1.))
                .h(4.).radius(2.).fill(ink),
        )
}

pub(crate) fn target_size(touch: bool, desktop: f32) -> f32 {
    if touch { desktop.max(44.0) } else { desktop }
}

/// Decode before collecting picker results so typing never rebuilds the list here.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickerKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Enter,
    RepeatEnter,
}

impl PickerKey {
    pub fn from_event(event: &rune::KeyEvent, repeat: bool) -> Option<Self> {
        if event.mods != Default::default() {
            return None;
        }
        match event.key {
            rune::Key::Up => Some(Self::Up),
            rune::Key::Down => Some(Self::Down),
            rune::Key::PageUp => Some(Self::PageUp),
            rune::Key::PageDown => Some(Self::PageDown),
            rune::Key::Enter if repeat => Some(Self::RepeatEnter),
            rune::Key::Enter => Some(Self::Enter),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PickerAction {
    Move(usize),
    Activate(usize),
    Consumed,
}

/// The scroll viewport can change without rebuilding the search field
/// (keyboard, fold, pane resize). Read it at the time of the key press.
#[derive(Default)]
pub(crate) struct ListViewport(std::rc::Rc<std::cell::Cell<rune::ScrollPos>>);

impl ListViewport {
    pub fn observe(&self) -> impl Fn(rune::ScrollPos) + 'static {
        let position = self.0.clone();
        move |pos| position.set(pos)
    }

    /// Filtering selects a new result. Keeping the old top row anchored
    /// can hide that selection when a one-row match expands to the full list.
    pub fn search_results(&self, key: &'static str) -> El {
        rune::col()
            .key(key)
            .no_scroll_anchor()
            .on_scroll_offset(self.observe())
    }

    pub fn offset(&self) -> f32 {
        self.0.get().offset[1]
    }

    /// A selection can have a pending reveal even before the offset changes.
    /// Avoid repeatedly resetting a stationary list while the user types.
    pub fn reset_search<T>(&self, selection: &mut Option<T>, key: &'static str, tx: &mut Tx) {
        if selection.take().is_some() || self.offset() != 0. {
            tx.scroll_to_y(key, 0.);
        }
    }

    pub fn page(&self, count: usize) -> usize {
        let pos = self.0.get();
        let height = pos.viewport[1];
        let extent = (height + pos.max[1]).max(1.0);
        ((height * count as f32 / extent).floor() as usize).max(1)
    }

    /// Arrow keys cycle, page keys stop at the ends. If the current
    /// identity disappeared, only a movement key can pick another match.
    pub fn navigate(&self, key: PickerKey, current: Option<usize>, count: usize) -> PickerAction {
        use PickerAction::{Activate, Consumed, Move};
        use PickerKey::{Down, Enter, PageDown, PageUp, RepeatEnter, Up};
        if count == 0 {
            return Consumed;
        }
        let current = current.filter(|&i| i < count);
        match key {
            Enter => current.map_or(Consumed, Activate),
            RepeatEnter => Consumed,
            Down => Move(current.map_or(0, |i| (i + 1) % count)),
            Up => Move(current.map_or(count - 1, |i| if i == 0 { count - 1 } else { i - 1 })),
            PageDown => Move(current.map_or(0, |i| i.saturating_add(self.page(count)).min(count - 1))),
            PageUp => Move(current.map_or(count - 1, |i| i.saturating_sub(self.page(count)))),
        }
    }
}

/// A full-width action whose title can wrap beside a trailing control.
pub(crate) fn settings_action(
    key: &str,
    title: &str,
    height: f32,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    chrome_button(key, "", false, action)
        .label(title)
        .w_full()
        .h_fit()
        .min_h(height)
        .justify_start()
        .px(5.)
        .py(4.)
        .gap(4.)
        .child(
            rune::text(title)
                .font(super::type_scale::control())
                .color(super::color(crate::theme::TEXT))
                .grow(1.)
                .min_w(0.)
                .wrap_anywhere(),
        )
}

/// Inline settings sections expose their state independently of the chevron.
pub(crate) fn settings_disclosure(
    key: &str,
    title: &str,
    open: bool,
    height: f32,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let path = if open {
        "M3 6L8 11L13 6"
    } else {
        "M6 3L11 8L6 13"
    };
    settings_action(key, title, height, action)
        .expanded(open)
        .child(
            rune::canvas(rune::Shape::new().stroke_svg(
                path,
                1.5,
                rune::LineCap::Round,
                super::color(crate::theme::MUTED),
            ))
            .size(16., 16.)
            .a11y_hidden(),
        )
}

/// Open a related page within Settings.
pub(crate) fn settings_link(
    key: &str,
    title: &str,
    detail: &str,
    height: f32,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let name = if detail.is_empty() {
        title.into()
    } else {
        format!("{title}, {detail}")
    };
    chrome_button(key, title, false, action)
        .label(name)
        .w_full()
        .h(height)
        .justify_start()
        .gap(6.)
        .px(5.)
        .child(rune::el().grow(1.))
        .children((!detail.is_empty()).then(|| super::label(detail).min_w(0.).truncate()))
        .child(super::label("›"))
}

/// The active pane stays selected as keyboard focus moves between tabs.
/// The count a control carries, such as the items waiting behind a tab or the
/// unread updates behind a button. Every such count uses this one quiet pill,
/// so a number reads as part of its control rather than as more of its label.
/// Counts in section headings stay plain text.
pub(crate) fn count_badge(key: impl Into<String>, count: usize) -> El {
    let (fill, ink) = count_badge_colors(crate::theme::active());
    rune::text(if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    })
    .key(key)
    .font(super::font(10.0, 600.0).mono())
    .color(ink)
    .fill(fill)
    .radius(7.0)
    .px(5.0)
    .py(1.0)
    .min_w(16.0)
    .align(rune::Align::Center)
    .nowrap()
    .a11y_hidden()
}

/// Translucent, so the badge reads the same on the toolbar, a selected tab
/// and a hovered one.
fn count_badge_colors(appearance: crate::theme::Theme) -> (rune::Color, rune::Color) {
    let role = |role: crate::theme::Role| super::color(role.in_theme(appearance));
    (
        role(crate::theme::MUTED).alpha(0.18),
        role(crate::theme::TEXT),
    )
}

fn selection_line(line: El) -> El {
    line.size(16., 3.)
        .radius(1.5)
        .a11y_hidden()
        .fill(super::color(crate::theme::ACCENT))
}

/// Marks the selected tab: a short rounded bar centred under its label, clear
/// of the tab's rounded corners.
pub(crate) fn tab_indicator(key: impl Into<String>, active: bool) -> El {
    selection_line(rune::el().key(key))
        .animated_changes()
        .frame_motion(rune::Anim::INSTANT)
        .opacity(if active { 1.0 } else { 0.0 })
        .opacity_motion(super::motion::indicator(active))
}

pub(crate) fn segmented_group(label: &str) -> El {
    rune::row()
        .items_center()
        .gap(2.)
        .padding(2.)
        .radius(6.)
        .fill(super::color(crate::theme::FIELD))
        .role("radiogroup")
        .label(label)
}

/// Rune matches decorations across the window, so each independent group
/// needs its own stable id, shared by all its choices.
pub(crate) fn segment(
    group: &str,
    key: &str,
    title: &str,
    selected: bool,
    touch: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let select = move |s: &mut State, tx: &mut Tx| {
        if !selected {
            s.interaction_motion_frame = Some(tx.clock());
        }
        action(s, tx);
    };
    // A second tint at the destination flashes off just as the selection starts moving.
    let button = chrome_button(key, title, false, select)
        .hover(rune::Color::TRANSPARENT)
        .press(rune::Color::TRANSPARENT)
        .role("radio")
        .checked(selected)
        .h(target_size(touch, 28.))
        .min_w(target_size(touch, 0.))
        .px(9.)
        .gap(5.);
    if !selected {
        return button;
    }

    // Move the two decorations independently so the underline keeps its
    // width even when the fill stretches across differently sized choices.
    let moving = |part: &str| {
        rune::el()
            .key(format!("{key}/{part}"))
            .a11y_hidden()
            .inert()
            .animated_changes()
            .transition(rune::Transition::none())
            .matched(format!("segment/{group}/{part}"))
            .matched_in_place()
            .matched_motion(super::motion::response())
    };
    // Paint behind the other choices while crossing their labels, and
    // behind this button's own content once the selection lands.
    button
        .paint_order(-1)
        .child(
            moving("selection")
                .paint_order(-1)
                .pin(Some(0.), Some(0.), Some(0.), Some(0.))
                .radius(4.)
                .fill(super::color(crate::theme::SELECTED)),
        )
        .child(
            // Keep the track distinct from unkeyed icons and labels when the selection moves.
            rune::row()
                .key(format!("{key}/underline-track"))
                .pin(Some(0.), None, Some(0.), Some(1.))
                .justify_center()
                .child(selection_line(moving("underline"))),
        )
}

pub(crate) const BAR_INSET: f32 = 4.;

/// A toolbar target can occupy the entire row. Keep all its visible states
/// on a smaller child, leaving the accessible and interactive bounds intact.
pub(super) fn toolbar_surface(
    target: El,
    key: &str,
    surface: El,
    horizontal: f32,
) -> El {
    target
        .fill(rune::Color::TRANSPARENT)
        .hover(rune::Color::TRANSPARENT)
        .press(rune::Color::TRANSPARENT)
        .press_brightness(1.2)
        .hover_group_pointer()
        .child(
            surface
                .key(format!("{key}/surface"))
                .a11y_hidden()
                .paint_order(-1)
                .pin(Some(horizontal), Some(BAR_INSET), Some(horizontal), Some(BAR_INSET))
                .radius(4.)
                .focus_ring(1., -1., super::color(crate::theme::LINK)),
        )
}

pub(crate) fn toolbar_button(
    key: &str,
    title: &str,
    selected: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let fill = super::color(crate::theme::SELECTED);
    toolbar_surface(
        super::button(key, title, action).press_on_return().h(28.).px(8.).radius(4.),
        key,
        rune::el()
            .fill(if selected { fill } else { rune::Color::TRANSPARENT })
            .group_fill(if selected { fill } else { super::color(crate::theme::BORDER) }),
        if title.is_empty() { BAR_INSET } else { 0. },
    )
}

pub(crate) fn pane_tab(
    key: &str,
    title: &str,
    active: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    toolbar_button(key, title, active, action)
        .role("tab")
        .focus_selected(active)
        .h(44.0)
        .min_w(44.0)
        .child(
            rune::row()
                .pin(Some(0.0), None, Some(0.0), Some(BAR_INSET + 1.))
                .justify_center()
                .child(tab_indicator(format!("{key}/underline"), active)),
        )
}

pub(crate) fn clear_search(
    key: &'static str,
    input: &'static str,
    touch: bool,
    reset: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let size = target_size(touch, 28.);
    // A circled x, so it reads apart from the dialog's Close beside it.
    let ink = super::color(crate::theme::MUTED);
    let glyph = rune::Shape::new().stroke_svg(
        "M14 8C14 11.3 11.3 14 8 14C4.7 14 2 11.3 2 8C2 4.7 4.7 2 8 2C11.3 2 14 4.7 14 8Z \
         M6 6L10 10 M10 6L6 10",
        1.25,
        rune::LineCap::Round,
        ink,
    );
    toolbar_button(key, "", false, move |s, tx| {
        reset(s, tx);
        tx.focus(input, tx.by_keys());
    })
    .size(size, size)
    .px(0.)
    .center()
    .child(rune::canvas(glyph).size(16., 16.).a11y_hidden())
    .preserve_focus_on_press(true)
    .label("Clear search")
    .help("Clear search")
    .press_on_return()
}

/// Pin the clear action inside the field so typing the first character
/// cannot resize the field or move its neighbours.
pub(crate) fn search_field(query: El, clear: Option<El>, height: f32, touch: bool) -> El {
    let size = target_size(touch, 28.);
    let Some(button) = clear else {
        return query.h(height);
    };
    rune::row()
        .grow(1.)
        .min_w(0.)
        .h(height)
        .child(query.h(height).pr(size + 2.))
        .child(button.pin(None, Some((height - size) / 2.), Some(0.), None))
}

/// Find in a terminal or a report. Reserve room for two arrows, Done,
/// the counter and the editable portion before fitting a clear button.
pub(crate) const TOUCH_FIND_CLEAR_WIDTH: f32 = 312.;

pub(crate) fn find_field(query: El, clear: Option<El>, touch: bool) -> El {
    use super::{color, font};
    use crate::theme;

    let query = query.align_y(rune::Align::Center).px(7.);
    let query = if touch {
        query
            .font(super::type_scale::body())
            .min_w(44.)
            .radius(5.)
            .fill(color(theme::FIELD))
            .border(1., color(theme::BORDER))
            .focus_ring(1., -1., color(theme::LINK))
    } else {
        query.font(font(12., 500.))
    };
    search_field(query, clear, target_size(touch, 26.), touch)
}

pub(crate) fn find_row(
    query: El,
    counter: El,
    actions: [El; 3],
    height: f32,
    touch: bool,
) -> El {
    use super::{color, font};
    use crate::theme;

    rune::row()
        .w_full()
        .h(height)
        .items_center()
        .gap(if touch { 1. } else { 6. })
        .px(if touch { 4. } else { 8. })
        .fill(color(theme::PANEL))
        .child(query)
        .child(
            counter
                .pl(if touch { 4. } else { 0. })
                .role("status")
                .shrink()
                .min_w(0.)
                .font(font(11., 500.))
                .color(color(theme::MUTED))
                .truncate(),
        )
        .children(actions.map(|action| {
            if touch {
                action.size(44., 44.).px(2.).preserve_focus_on_press(true)
            } else {
                action.h(25.).px(8.)
            }
        }))
}

pub(crate) fn search_width(width: f32) -> f32 {
    (width - if width < 256. { 8. } else { 24. }).clamp(0., 610.)
}

// Reserve space for the task filters, a full result and its footer when
// moving actions below the input. Both modes must make the same decision.
pub(crate) fn search_bar_height(touch: bool, width: f32, height: f32) -> f32 {
    if touch && width < 250. && super::search_height(height) >= 240. {
        94.
    } else {
        50.
    }
}

/// Keep the editable field and dismiss action in place between search modes.
/// `close` is a [`close_button`], an icon target that keeps its own size.
pub(crate) fn search_bar(
    query: El,
    clear: Option<El>,
    switch: El,
    close: El,
    touch: bool,
    width: f32,
    height: f32,
) -> El {
    let compact = width < 360.0;
    let narrow = width < 220.;
    let query = if narrow { query.font(super::type_scale::result_title()) } else { query };
    let action = |control: El| {
        control
            .h(target_size(touch, 28.0))
            .min_w(if touch { 44.0 } else { 0.0 })
            .px(if narrow { 3. } else if compact { 5.0 } else { 8.0 })
            .preserve_focus_on_press(true)
    };
    let field = search_field(
        query.tab_index(1).align_y(rune::Align::Center),
        clear,
        target_size(touch, 22.),
        touch,
    );
    if height > 50. {
        return rune::col()
            .key("stacked-search-bar")
            .w_full()
            .h(height)
            .px(7.)
            .child(rune::row().w_full().h(50.).items_center().child(field))
            .child(rune::row().w_full().gap(4.)
                .child(action(switch).grow(1.))
                .child(close.preserve_focus_on_press(true)));
    }
    rune::row()
        .key("inline-search-bar")
        .w_full()
        .h(50.0)
        .px(if narrow { 3. } else if compact { 6.0 } else { 12.0 })
        .items_center()
        .gap(if narrow { 2. } else if compact { 3.0 } else { 8.0 })
        .children((!compact).then(|| super::search_icon().key("search-bar-icon").a11y_hidden()))
        .child(field)
        .child(action(switch))
        .child(close.preserve_focus_on_press(true))
}

/// The whole label is actionable. Only the thumb moves when a preference changes.
pub(crate) fn setting_switch(
    key: &str,
    title: &str,
    enabled: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    chrome_button(key, title, false, action)
        .role("switch")
        .checked(enabled)
        .gap(8.0)
        .child(switch_track(key, enabled))
}

pub(crate) fn settings_switch_row(
    key: &str,
    title: &str,
    enabled: bool,
    height: f32,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    settings_action(key, title, height, action)
        .role("switch")
        .checked(enabled)
        .gap(8.)
        .child(switch_track(key, enabled).shrink_by(0.))
}

fn switch_track(key: &str, enabled: bool) -> El {
    use super::color;
    use crate::theme;
    use rune::el;

    rune::row()
        .a11y_hidden()
        .size(28.0, 16.0)
        .items_center()
        .px(2.0)
        .radius(8.0)
        .fill(color(if enabled { theme::IRIS } else { theme::BORDER }))
        .child(
            el().key(format!("{key}/thumb"))
                .size(12.0, 12.0)
                .radius(6.0)
                .fill(color(if enabled { theme::PANEL } else { theme::TEXT }))
                .animated_changes()
                .offset(if enabled { 12.0 } else { 0.0 }, 0.0)
                .offset_motion(super::motion::response()),
        )
}

/// Search hosts own their query and navigation. Selection and hover stay independent.
pub(crate) fn search_result(selected: bool, height: f32) -> El {
    use crate::theme;
    list_item(rune::row(), selected, theme::CHROME)
        .role("option")
        .focus_selected(selected)
        .tab_index(if selected { 2 } else { 0 })
        .press_on_return()
        .w_full()
        .min_w(0.0)
        .h(height)
        .px(9.0)
        .gap(10.0)
        .radius(5.0)
        .items_center()
        .children(selected.then(super::selection_edge))
}

pub(crate) fn search_input(
    query: &rune::TextEdit,
    key: &str,
    label: &str,
    results: &str,
    placeholder: &str,
) -> El {
    rune::text_input(query, super::type_scale::search())
        .key(key)
        .role("searchbox")
        .label(label)
        .controls(results)
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(super::color(crate::theme::TEXT))
        .placeholder(placeholder, super::color(crate::theme::MUTED))
}

/// Apply the same selection and hover hierarchy across task lists and search.
/// The host retains its own role, activation, focus and keyboard navigation.
pub(crate) fn list_item(item: El, selected: bool, surface: crate::theme::Role) -> El {
    use crate::theme;
    super::motion::press(item)
        .focusable(true)
        .focus_ring(1.0, 0.0, super::color(theme::LINK))
        .radius(4.0)
        .fill(super::color(if selected {
            theme::SELECTED
        } else {
            surface
        }))
        .hover(super::color(theme::option_hover(selected)))
}

/// Handle plain navigation keys inside a dialog without moving focus off its actions.
pub(crate) fn scroll_key(target: &str, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    match event.key {
        rune::Key::Home => tx.scroll_to_instant(target, 0., 0.),
        rune::Key::End => tx.scroll_to_bottom_instant(target),
        rune::Key::PageUp => tx.scroll_page(target, -1),
        rune::Key::PageDown => tx.scroll_page(target, 1),
        _ => return false,
    }
    true
}

pub(crate) fn dialog(key: &str, title: impl Into<String>, surface: crate::theme::Role) -> El {
    rune::col()
        .key(key)
        .role("dialog")
        .label(title)
        .min_h(0.0)
        .min_w(0.0)
        .radius(8.0)
        .border(1.0, super::color(crate::theme::BORDER))
        .fill(super::color(surface))
}

#[derive(Clone, Copy)]
pub(crate) enum Feedback {
    Loading,
    Empty,
    Warning,
    Error,
    Success,
}

impl Feedback {
    fn tone(self) -> crate::theme::Role {
        use crate::theme;
        match self {
            Self::Loading | Self::Empty => theme::MUTED,
            Self::Warning => theme::WORKING,
            Self::Error => theme::ERROR_TEXT,
            Self::Success => theme::DONE,
        }
    }

    fn role(self) -> &'static str {
        if matches!(self, Self::Error) {
            "alert"
        } else {
            "status"
        }
    }

    pub(crate) fn mark(self) -> El {
        let tone = super::color(self.tone());
        let circle = rune::el().size(14.0, 14.0).radius(7.0).center();
        match self {
            Self::Loading => activity_ring(13.0, tone, None),
            Self::Empty => circle
                .border(1.0, tone)
                .child(rune::el().size(6.0, 1.0).fill(tone)),
            Self::Warning | Self::Error => circle.border(1.0, tone).child(
                rune::text("!")
                    .font(super::type_scale::caption())
                    .color(tone),
            ),
            Self::Success => circle.fill(tone.alpha(0.16)).child(
                rune::text("✓")
                    .font(super::type_scale::caption())
                    .color(tone),
            ),
        }
        .a11y_hidden()
    }

    /// Fixed-height places such as action headers need a label without a leading icon.
    pub(crate) fn text(self, message: &str) -> El {
        super::label(message)
            .role(self.role())
            .color(super::color(self.tone()))
    }

    pub(crate) fn row(self, message: &str) -> El {
        rune::row()
            .role(self.role())
            .label(message)
            .w_full()
            .min_w(0.0)
            .gap(7.0)
            .items_center()
            .child(self.mark())
            .child(
                super::label(message)
                    .a11y_hidden()
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap()
                    .color(super::color(self.tone())),
            )
    }

    pub(crate) fn panel(self, message: &str) -> El {
        rune::col()
            .role(self.role())
            .label(message)
            .grow(1.0)
            .w_full()
            .min_h(0.0)
            .center()
            .padding(18.0)
            .gap(8.0)
            .child(self.mark())
            .child(
                rune::text(message)
                    .a11y_hidden()
                    .font(super::type_scale::body())
                    .color(super::color(self.tone()))
                    .align(rune::Align::Center)
                    .wrap(),
            )
    }
}

/// A quarter arc shared with the agent status mark. Rune holds it still when
/// the user requests reduced motion.
pub(crate) fn activity_ring(diameter: f32, tone: rune::Color, center: Option<El>) -> El {
    const TURN: &[rune::Beat] = &[
        rune::Beat::new(0.0).rotate(0.0),
        rune::Beat::new(1.0)
            .rotate(std::f32::consts::TAU)
            .easing(rune::Easing::LINEAR),
    ];
    let ring = || rune::el().size(diameter, diameter).radius(diameter / 2.0);
    ring().border(2.0, tone.alpha(0.3)).child(
        ring()
            .border_sides([2.0, 0.0, 0.0, 0.0], tone)
            .sequence(rune::Sequence::new(TURN).repeating())
            .center()
            .children(center),
    )
}

/// Keep the visible size and baseline independent of the active font.
pub(crate) fn more_button(
    key: &str,
    selected: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let ink = super::color(crate::theme::MUTED);
    let shape = [1., 6.5, 12.].into_iter().fold(rune::Shape::new(), |shape, x| {
        shape.rounded_rect([x, 6.5, 3., 3.], 1.5, ink)
    });
    toolbar_button(key, "", selected, action)
        .px(4.)
        .child(rune::canvas(shape).size(16., 16.).a11y_hidden())
}

pub(crate) fn action_inset(short: bool) -> f32 {
    if short { 6. } else { 10. }
}

/// Leave space above and below the buttons without reducing their touch targets.
pub(crate) fn action_row_height(touch: bool, desktop: f32, short: bool) -> f32 {
    target_size(touch, desktop) + 2. * action_inset(short)
}

/// Secondary form actions keep a visible boundary beside a filled submit button.
pub(crate) fn secondary_button(
    key: &str,
    title: &str,
    touch: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    chrome_button(key, title, false, action)
        .h(target_size(touch, 30.))
        .radius(5.)
        .border(1., super::color(crate::theme::SUBTLE).alpha(0.55))
}

#[derive(Clone, Copy)]
pub(crate) enum ActionIcon {
    Folder,
    Document,
    Edit,
    Terminal,
    Refresh,
    /// Refresh while its request is in flight.
    Refreshing,
    Stop,
    Quote,
    Copy,
    Search,
    Latest,
    Download,
    Close,
    Back,
    PreviousPage,
    NextPage,
    Bookmark,
    Check,
    Filter,
    Wrench,
    Person,
    ResponseStart,
    Compress,
    Layers,
    List,
}

pub(crate) fn action_icon(icon: ActionIcon, ink: rune::Color) -> El {
    let stroke = |path| {
        rune::canvas(rune::Shape::new().stroke_svg(path, 1.5, rune::LineCap::Round, ink))
            .size(16., 16.)
            .a11y_hidden()
    };
    match icon {
        ActionIcon::Refresh => stroke(
            "M13 6C12.1 3.9 10.2 2.5 8 2.5C5 2.5 2.5 5 2.5 8C2.5 11 5 13.5 8 13.5\
             C10.3 13.5 12.2 12.1 13 10 M13.25 2.5V6.25H9.5",
        ),
        ActionIcon::Refreshing => activity_ring(13., ink, None).a11y_hidden(),
        ActionIcon::Stop => {
            rune::canvas(rune::Shape::new().rounded_rect([2.5, 2.5, 11., 11.], 2., ink))
                .size(16., 16.)
                .a11y_hidden()
        }
        ActionIcon::Folder => stroke(
            "M1.5 4Q1.5 3 2.5 3H6L8 5H13.5Q14.5 5 14.5 6V12Q14.5 13 13.5 13H2.5Q1.5 13 1.5 12Z",
        ),
        ActionIcon::Document => stroke("M3 1.5H9L13 5.5V14.5H3Z M9 1.5V5.5H13 M6 9H10 M6 11.5H9"),
        ActionIcon::Edit => stroke("M2 14L3 10L11.5 1.5L14.5 4.5L6 13Z M9.5 3.5L12.5 6.5"),
        ActionIcon::Quote => rune::canvas(
            rune::Shape::new().fill_svg(
                "M1.5 3H7V8C7 11 5 13 2 13.5V11.5Q5 10.5 5 8.5H1.5Z M9 3H14.5V8C14.5 11 12.5 13 9.5 13.5V11.5Q12.5 10.5 12.5 8.5H9Z",
                ink,
            ),
        ).size(16., 16.).a11y_hidden(),
        ActionIcon::Copy => stroke("M5.5 5.5H14V14H5.5Z M2 10V2H10"),
        ActionIcon::Search => super::search_icon().a11y_hidden(),
        ActionIcon::Download => stroke("M8 2V10 M4.5 6.5L8 10L11.5 6.5 M2 10.5V14H14V10.5"),
        ActionIcon::Latest => stroke("M8 2V11 M3.5 6.5L8 11L12.5 6.5 M3 14H13"),
        ActionIcon::Close => stroke("M4 4L12 12 M12 4L4 12"),
        ActionIcon::Back | ActionIcon::PreviousPage => stroke("M10 3L5 8L10 13"),
        ActionIcon::Terminal => stroke("M1 4L5 8L1 12 M8 12H15"),
        ActionIcon::Check => stroke("M2 8L6 12L14 4"),
        ActionIcon::Bookmark => rune::canvas(
            rune::Shape::new().fill_svg("M3.5 2H12.5V14L8 10.75L3.5 14Z", ink),
        ).size(16., 16.).a11y_hidden(),
        ActionIcon::NextPage => stroke("M6 3L11 8L6 13"),
        ActionIcon::Filter => stroke("M1.5 2.5H14.5L9.5 8.25V12.5L6.5 14V8.25Z"),
        ActionIcon::Wrench => stroke(
            "M11.5 1.6C8.2 .7 5.5 3.5 6.5 6.7L1.9 11.3C.1 13.1 2.9 15.9 4.7 14.1\
             L9.3 9.5C12.5 10.5 15.3 7.8 14.4 4.5L11.8 7.1L9.5 6.5L8.9 4.2Z",
        ),
        ActionIcon::Person => stroke("M5.3 5A2.7 2.7 0 1 0 10.7 5A2.7 2.7 0 1 0 5.3 5 M2.5 14C2.5 8 13.5 8 13.5 14"),
        ActionIcon::ResponseStart => stroke("M3 2H13 M8 14V5 M3.5 9.5L8 5L12.5 9.5"),
        ActionIcon::Compress => stroke("M2 8H14 M8 1V5 M5.5 2.5L8 5L10.5 2.5 M8 15V11 M5.5 13.5L8 11L10.5 13.5"),
        ActionIcon::Layers => stroke(
            "M1.5 5L8 1.8L14.5 5L8 8.2Z M1.5 8L8 11.2L14.5 8 M1.5 11L8 14.2L14.5 11",
        ),
        ActionIcon::List => stroke(
            "M2 3.5H2.5 M5.5 3.5H14 M2 8H2.5 M5.5 8H14 M2 12.5H2.5 M5.5 12.5H14",
        ),
    }
}

/// A common action in a toolbar or dialog header, drawn as a 16-point vector icon in
/// a square target. The accessible name and help carry the words instead.
pub(crate) fn icon_button(
    key: &str,
    name: &str,
    icon: ActionIcon,
    touch: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let glyph = action_icon(icon, super::color(crate::theme::MUTED));
    let size = target_size(touch, 28.);
    toolbar_button(key, "", false, action)
        .size(size, size)
        .px(0.)
        .center()
        .label(name)
        .help(name)
        .child(glyph)
}

pub(crate) fn copy_run_id(key: &str, id: &str, touch: bool) -> El {
    let id = id.to_owned();
    icon_button(key, "Copy run ID", ActionIcon::Copy, touch, move |_, tx| {
        crate::command_ui::navigation::copy_and_announce(tx, id.clone(), "Run ID copied");
    })
}

/// The Close action at the end of a dialog header.
pub(crate) fn close_button(
    key: &str,
    touch: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    icon_button(key, "Close", ActionIcon::Close, touch, action).press_on_return()
}

/// Touch search uses Done to finish editing. Desktop uses the shared Close icon.
pub(crate) fn finish_search(
    key: &str,
    name: &str,
    touch: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let button = if touch {
        toolbar_button(key, "Done", false, action).size(44., 44.).px(0.)
    } else {
        close_button(key, false, action)
    };
    button.label(name).help(name).shortcut_hint("Escape")
}

/// The header row dialogs share: the title, then quiet actions at the end.
/// A roomy header has a 16-point inset on both sides, measured to the icon
/// ink, and a 44-point desktop row. Use the compact one when the dialog is
/// narrow or short, such as above an on-screen keyboard.
pub(crate) fn dialog_header(title: impl Into<String>, compact: bool, touch: bool) -> El {
    header_row(compact, touch, false).child(header_title(title))
}

/// The bare header row, for a header that leads with an icon such as Back.
pub(crate) fn header_row(compact: bool, touch: bool, leading_icon: bool) -> El {
    let target = target_size(touch, 28.);
    let ink = (target - 16.) / 2.;
    let (inset, extra) = if compact {
        (8., 0.)
    } else {
        (16., if touch { 8. } else { 16. })
    };
    // A compact touch target already leaves 14 points around its icon.
    let edge = (inset - ink).max(if compact { 0. } else { 2. });
    rune::row()
        .w_full()
        .shrink_by(0.)
        .items_center()
        .pl(if leading_icon { edge } else { inset })
        .pr(edge)
        .gap(if compact { 2. } else { 4. })
        .h(target + extra)
}

pub(crate) fn header_title(title: impl Into<String>) -> El {
    rune::text(title)
        .font(super::type_scale::heading())
        .color(super::color(crate::theme::TEXT))
        .grow(1.)
        .min_w(0.)
        .truncate()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme;

    #[test]
    fn cyclic_pickers_keep_activation_bound_to_the_current_result() {
        use PickerAction::{Activate, Consumed, Move};
        use PickerKey::{Down, Enter, PageDown, PageUp, RepeatEnter, Up};
        let list = ListViewport::default();
        for key in [Up, Down, PageUp, PageDown, Enter, RepeatEnter] {
            assert_eq!(list.navigate(key, None, 0), Consumed);
        }
        assert_eq!(list.navigate(Enter, None, 4), Consumed);
        assert_eq!(list.navigate(Enter, Some(4), 4), Consumed);
        assert_eq!(list.navigate(Enter, Some(2), 4), Activate(2));
        let enter = rune::KeyEvent::from(rune::Key::Enter);
        let repeated = PickerKey::from_event(&enter, true).unwrap();
        assert_eq!(list.navigate(repeated, Some(2), 4), Consumed);
        for key in [Up, PageUp] {
            assert_eq!(list.navigate(key, None, 4), Move(3));
        }
        for key in [Down, PageDown] {
            assert_eq!(list.navigate(key, None, 4), Move(0));
        }
        assert_eq!(list.navigate(Up, Some(0), 4), Move(3));
        assert_eq!(list.navigate(Down, Some(3), 4), Move(0));
    }

    #[test]
    fn cyclic_picker_pages_follow_the_current_viewport_and_clamp() {
        use PickerAction::Move;
        use PickerKey::{PageDown, PageUp};
        let list = ListViewport::default();
        let resize = list.observe();
        for height in [40., 80.] {
            let mut position = rune::ScrollPos::default();
            position.viewport = [200., height];
            position.max = [0., 200. - height];
            resize(position);
            let page = (height / 20.) as usize;
            assert_eq!(list.navigate(PageDown, Some(2), 10), Move(2 + page));
            assert_eq!(list.navigate(PageUp, Some(6), 10), Move(6 - page));
            assert_eq!(list.navigate(PageDown, Some(8), 10), Move(9));
            assert_eq!(list.navigate(PageUp, Some(1), 10), Move(0));
        }
    }

    #[test]
    fn count_badge_reads_on_every_surface_it_sits_on() {
        let over = |top: rune::Color, under: rune::Color| under.mix(top.alpha(1.0), top.a);
        for appearance in theme::Theme::ALL {
            let (fill, ink) = count_badge_colors(appearance);
            for surface in [theme::CHROME, theme::PANEL, theme::BORDER] {
                let surface = crate::ui::color(surface.in_theme(appearance));
                let fill = over(fill, surface);
                let (a, b) = (over(ink, fill).luminance(), fill.luminance());
                let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(contrast >= 4.5, "{appearance:?}: {contrast}");
            }
        }
    }
}
