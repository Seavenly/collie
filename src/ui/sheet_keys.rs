//! Terminal shortcuts shared by the grouped key panel and reorderable draft sheet.
use crate::ui::ActionAvailability;
use rune::{Color, El, Key, KeyEvent, Mods, Tx, col, row};

use super::{TerminalKeys, button, color, controls};
use crate::{State, command_ui::CommandView, theme};

const ROW_HEIGHT: f32 = 44.0;
const EDIT_HEIGHT: f32 = ROW_HEIGHT;
const SCROLL: &str = "compact-keys-scroll";

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Editing {
    Off,
    Active {
        selected: Option<&'static str>,
        before_reset: Option<Vec<String>>,
    },
}

struct TerminalKey {
    id: &'static str,
    label: &'static str,
    key: Key,
    shift: bool,
    ctrl: bool,
}

const fn key(id: &'static str, label: &'static str, key: Key) -> TerminalKey {
    TerminalKey { id, label, key, shift: false, ctrl: false }
}

const fn shifted(id: &'static str, label: &'static str, event: Key) -> TerminalKey {
    TerminalKey { id, label, key: event, shift: true, ctrl: false }
}

const fn control(id: &'static str, label: &'static str, letter: char) -> TerminalKey {
    TerminalKey { id, label, key: Key::Command(letter), shift: false, ctrl: true }
}

static KEYS: [TerminalKey; 22] = [
    key("escape", "Esc", Key::Escape),
    key("tab", "Tab", Key::Tab),
    key("left", "←", Key::Left),
    key("up", "↑", Key::Up),
    key("down", "↓", Key::Down),
    key("right", "→", Key::Right),
    control("c", "Ctrl+C", 'c'),
    shifted("shift-tab", "⇧ Tab", Key::Tab),
    shifted("shift-enter", "⇧ ↵", Key::Enter),
    key("enter", "Enter", Key::Enter),
    key("home", "Home", Key::Home),
    key("end", "End", Key::End),
    key("page-up", "PgUp", Key::PageUp),
    key("page-down", "PgDn", Key::PageDown),
    control("a", "Ctrl+A", 'a'),
    control("d", "Ctrl+D", 'd'),
    control("e", "Ctrl+E", 'e'),
    control("l", "Ctrl+L", 'l'),
    control("r", "Ctrl+R", 'r'),
    control("u", "Ctrl+U", 'u'),
    control("w", "Ctrl+W", 'w'),
    control("z", "Ctrl+Z", 'z'),
];

fn order(saved: &[String]) -> Vec<&'static str> {
    // Ignore keys from newer clients and add any defaults missing from saved preferences.
    let mut order = Vec::with_capacity(KEYS.len());
    for id in saved.iter().map(String::as_str).chain(KEYS.iter().map(|key| key.id)) {
        if let Some(key) = KEYS.iter().find(|key| key.id == id)
            && !order.contains(&key.id)
        {
            order.push(key.id);
        }
    }
    order
}

fn spoken_name(key: &TerminalKey) -> &'static str {
    match key.id {
        "escape" => "Escape",
        "left" => "Left arrow",
        "up" => "Up arrow",
        "down" => "Down arrow",
        "right" => "Right arrow",
        "shift-tab" => "Shift+Tab",
        "shift-enter" => "Shift+Enter",
        "page-up" => "Page up",
        "page-down" => "Page down",
        _ => key.label,
    }
}

fn key_name(id: &str) -> String {
    format!("compact-special-key/{id}")
}

fn move_key(s: &mut State, id: &'static str, position: usize, tx: &mut Tx) {
    let mut keys = order(s.command.sheet_key_order());
    if let Some(index) = keys.iter().position(|key| *key == id) {
        keys.remove(index);
        keys.insert(position.min(keys.len()), id);
        s.sheet_key_edit = Editing::Active { selected: Some(id), before_reset: None };
        let new_position = position.min(keys.len() - 1) + 1;
        tx.announce(format!("Moved to position {new_position} of {}", keys.len()), rune::LiveRegion::Polite);
        CommandView::save_sheet_key_order(s, keys.into_iter().map(str::to_owned).collect());
        tx.scroll_into_view_in(SCROLL, key_name(id));
    }
}

fn action(key: &str, label: &str, perform: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    keycap(key, label, false, perform)
}

pub(super) fn keycap(
    key: &str,
    label: &str,
    selected: bool,
    perform: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let surface = rune::el()
        .fill(color(if selected { theme::SELECTED } else { theme::BORDER }))
        .group_fill(color(theme::SELECTED));
    let surface = if selected { surface.border(1., color(theme::LINK)) } else { surface };
    controls::toolbar_surface(button(key, label, perform), key, surface, 0.)
        .preserve_focus_on_press(true)
        .press_on_return()
        .h(44.0)
        .min_w(44.0)
        .px(8.0)
}

fn finish(s: &mut State, tx: &mut Tx) {
    s.sheet_key_edit = Editing::Off;
    tx.scroll_to_x(SCROLL, 0.0);
    if tx.focused() != Some("compact-terminal-input") {
        tx.focus_when_shown("compact-terminal-keys", tx.focus_visible());
    }
}

pub(crate) fn back(s: &mut State, tx: &mut Tx) -> bool {
    if s.sheet_key_edit != Editing::Off {
        finish(s, tx);
        return true;
    }
    if s.compact_terminal_keys != TerminalKeys::Closed {
        s.compact_terminal_keys = TerminalKeys::Closed;
        return true;
    }
    false
}

fn shortcut(key: &'static TerminalKey, review: bool, editing: bool, picked: bool) -> El {
    let id = key.id;
    keycap(&key_name(id), key.label, picked, move |s, tx| {
        if editing {
            if let Editing::Active { selected, .. } = &mut s.sheet_key_edit {
                *selected = Some(id);
                tx.scroll_into_view_in(SCROLL, key_name(id));
            }
        } else if s.sheet_key_edit == Editing::Off {
            let mut event = KeyEvent::from(key.key.clone());
            event.mods = Mods { shift: key.shift, ctrl: key.ctrl, ..Mods::default() };
            crate::terminal::compact_key(s, review, event, tx);
        }
    }).label(spoken_name(key))
}

pub(super) fn grouped(review: bool, inline: bool, id: &str) -> El {
    let key = KEYS.iter().find(|key| key.id == id).expect("known terminal shortcut");
    let button = shortcut(key, review, false, false);
    if inline { button.px(6.) } else { button.px(1.).grow(1.) }
}

pub(super) fn bar(s: &State, review: bool, space: f32) -> (El, f32) {
    let editing = s.sheet_key_edit != Editing::Off;
    // With a tall keyboard the usual two rows would cover the draft.
    // Share a row until there is room for both, keeping Done within reach.
    let packed = editing && space < ROW_HEIGHT + EDIT_HEIGHT;
    let height = space.min(ROW_HEIGHT);
    let order = order(s.command.sheet_key_order());
    let selected = match s.sheet_key_edit {
        Editing::Active { selected: Some(id), .. } => order.iter().position(|key| *key == id).map(|index| (id, index)),
        _ => None,
    };
    let buttons = order.iter().filter_map(|id| KEYS.iter().find(|key| key.id == *id)).map(|key| {
        let id = key.id;
        let picked = selected.is_some_and(|(selected, _)| selected == id);
        let button = shortcut(key, review, editing, picked).h(height);
        if editing {
            button.focus_selected(picked).description("Select this key to move")
        } else {
            button
        }
    });
    let strip = row()
        .key(SCROLL)
        .role("group")
        .label(if editing { "Choose a key to reorder" } else { "Terminal shortcuts" })
        .scroll_x()
        .scroll_edge_fade(7.0)
        .h(height)
        .gap(4.0)
        .items_center()
        .children(buttons)
        .children((!editing).then(|| action("reorder-sheet-keys", "Reorder keys", |s, tx| {
            s.sheet_key_edit = Editing::Active { selected: None, before_reset: None };
            if tx.focused() != Some("compact-terminal-input") {
                tx.focus_when_shown(key_name("escape"), tx.focus_visible());
            }
        }).h(height)));
    let bar = if packed { row() } else { col() }
        .key("sheet-terminal-keys").w_full().fill(Color::TRANSPARENT);
    if !editing {
        return (bar.h(height).child(strip.w_full()), height);
    }
    // Resizing can move the same controls between one and two rows.
    // Retire the old arrangement immediately so it cannot cover the new one.
    let bar = bar.instant_changes();
    let move_button = |key, caption, title, change: fn(usize) -> usize, enabled: bool| {
        action(key, caption, move |s, tx| {
            if let Some((id, index)) = selected {
                move_key(s, id, change(index), tx);
            }
        }).label(title).disable_action_if(!enabled).h(height)
    };
    let mut tools = row().key("sheet-key-order-tools").h(height).gap(4.0).scroll_x();
    if selected.is_some() {
        tools = tools
            .child(move_button("sheet-key-first", if packed { "First" } else { "Move first" },
                "Move selected key first", |_| 0, selected.is_some_and(|(_, index)| index > 0)))
            .child(move_button("sheet-key-earlier", "←", "Move selected key earlier",
                |i| i.saturating_sub(1), selected.is_some_and(|(_, index)| index > 0)).w(44.0))
            .child(move_button("sheet-key-later", "→", "Move selected key later",
                |i| i + 1, selected.is_some_and(|(_, index)| index + 1 < order.len())).w(44.0));
    }
    let undo = matches!(s.sheet_key_edit, Editing::Active { before_reset: Some(_), .. });
    let (caption, hint) = if undo {
        ("Undo", "Undo terminal key reset")
    } else {
        ("Reset", "Reset terminal key order")
    };
    // Keep keyboard focus and the tap target stable as Reset becomes Undo.
    let reset = action("sheet-key-reset", caption, |s, tx| {
        let Editing::Active { selected, before_reset } = &mut s.sheet_key_edit else {
            return;
        };
        *selected = None;
        let (keys, message) = if let Some(previous) = before_reset.take() {
            (previous, "Custom key order restored")
        } else {
            *before_reset = Some(s.command.sheet_key_order().to_vec());
            (Vec::new(), "Key order reset. Undo is available.")
        };
        CommandView::save_sheet_key_order(s, keys);
        tx.announce(message, rune::LiveRegion::Polite);
        tx.scroll_to_x(SCROLL, 0.0);
    }).label(hint).w(52.).h(height).disable_action_if(!undo && s.command.sheet_key_order().is_empty());
    let done = controls::toolbar_button("sheet-key-done", "Done", false, finish)
        .label("Finish reordering terminal keys")
        .preserve_focus_on_press(true).press_on_return().h(height).min_w(44.0);
    if packed {
        let tools = if selected.is_some() {
            tools.child(reset).w(142.).min_w(0.).shrink().scroll_edge_fade(5.)
        } else {
            reset
        };
        let strip = strip.w(0.0).min_w(48.0).grow(1.0);
        (bar.h(height).gap(4.0).child(tools).child(strip).child(done), height)
    } else {
        let movement = if selected.is_some() {
            tools.scroll_edge_fade(5.)
        } else {
            super::label("Select a key to move")
                .key("sheet-key-hint")
                .role("status")
                .wrap()
        };
        // The hint and arrows occupy the same space. An exiting row
        // would paint over the incoming text while the sheet slides.
        let tools = row().w_full().h(height).gap(4.0).items_center()
            .instant_changes()
            .transition(rune::Transition::none())
            .child(movement.w(0.).min_w(0.).grow(1.))
            .child(reset)
            .child(done);
        (bar.h(height * 2.0).child(tools).child(strip.w_full()), height * 2.0)
    }
}
