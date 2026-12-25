use std::time::Instant;

use collie::{
    terminal_screen::{SelectionEvent, SelectionPointer, WheelBehavior},
    worker::{ClipboardText, ReservedCommand, SelectionAction, TerminalInput},
};
use rune::{Drag, El, Key, KeyEvent, Phase, Tx, row};
use serde_json::json;
use tokio::sync::oneshot::{self, error::TryRecvError};

use super::{
    CellSize, ReviewTerminal, Surface, TerminalVisit, input_target,
    routes::{ReviewVisit, RoutedTerminal, visible_target},
};
use crate::{State, command_ui::{leader, navigation, terminal_tools}};

pub(crate) struct CopyRequest {
    visit: RoutedTerminal,
    reply: oneshot::Receiver<ClipboardText>,
    touch: bool,
}

pub(crate) struct TouchSelection {
    visit: RoutedTerminal,
    grid: rune::Live<[f32; 4]>,
    drag: Option<TouchDrag>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TouchDrag {
    Grid,
    Actions,
}

impl TouchSelection {
    fn current(&self, s: &State) -> bool {
        Self::visible(&self.visit, s)
    }

    fn visible(terminal: &RoutedTerminal, s: &State) -> bool {
        let surface = terminal.preview().map_or(Surface::Command, Surface::Review);
        (s.compact_layout || cfg!(target_os = "android"))
            && visible_target(s, surface) == Some(terminal.target())
            && terminal.current(s)
    }
}

// Keep both touch actions scoped to the terminal that opened the menu.
// Screen copy is a drag-free alternative, including for screen readers.
pub(crate) fn touch_actions(s: &State) -> Option<[El; 2]> {
    if crate::chat::visible(s) || (!s.compact_layout && !cfg!(target_os = "android")) {
        return None;
    }
    let visit = RoutedTerminal::Main(TerminalVisit::capture(s, input_target(s)?));
    let screen = visit.clone();
    Some([
        crate::ui::menu_item("terminal-select-text", "Select text", false, move |s, tx| {
            terminal_tools::reset(s);
            begin_touch(s, visit.clone(), tx);
        }).h(44.0),
        crate::ui::menu_item("terminal-copy-screen", "Copy terminal screen", false, move |s, tx| {
            terminal_tools::reset(s);
            copy_screen(s, &screen, tx);
        }).h(44.0).help("Copy the current terminal grid without scrollback"),
    ])
}

// Confirmation badges can shorten to “Copied”. Keep errors explicit.
fn copy_problem(s: &mut State, message: &str, tx: &mut Tx) {
    tx.announce(message, rune::LiveRegion::Polite);
    navigation::set_feedback(s, message.to_owned(), tx);
}

pub(super) fn copy_screen(s: &mut State, screen: &RoutedTerminal, tx: &mut Tx) {
    let Some(frame) = screen.frame(s) else { return };
    let text = frame.logical_contents();
    let text = text.trim_end_matches('\n');
    if text.is_empty() {
        copy_problem(s, "The terminal screen is empty", tx);
    } else {
        navigation::copy_with_feedback(s, text.to_owned(), "Copied", "Terminal screen copied", tx);
    }
    tx.focus_when_shown(screen.focus(), tx.by_keys());
}

pub(super) fn begin_touch(s: &mut State, terminal: RoutedTerminal, tx: &mut Tx) {
    let touch = TouchSelection {
        visit: terminal,
        grid: rune::Live::new([0.; 4]),
        drag: None,
    };
    if !touch.current(s) || touch.visit.frame(s).is_none() {
        return;
    }
    cancel_touch(s, tx, false);
    leader::cancel(s);
    s.terminal_font_pinch = None;
    s.touch_scroll.reset();
    tx.announce("Drag to select terminal text", rune::LiveRegion::Polite);
    s.send(
        touch
            .visit
            .selection(SelectionAction::Pointer(SelectionEvent::Cancel)),
    );
    tx.blur();
    s.terminal_touch_selection = Some(touch);
}

pub(super) fn touch_active(s: &State, terminal: &RoutedTerminal) -> bool {
    s.terminal_touch_selection
        .as_ref()
        .is_some_and(|touch| &touch.visit == terminal && touch.current(s))
}

pub(super) fn touch_drag(
    s: &mut State,
    terminal: &RoutedTerminal,
    event: &Drag,
    tx: &mut Tx,
    cells: CellSize,
    first_row: usize,
) -> bool {
    if !touch_active(s, terminal) {
        return false;
    }
    // Hide the actions from the start of a new drag until release, even if
    // the worker has not yet replaced the previous selection in its frame.
    if let Some(touch) = &mut s.terminal_touch_selection {
        touch.drag = (event.phase != Phase::Up).then_some(TouchDrag::Grid);
    }
    let repaint = event.phase != Phase::Move || !s.notice.is_empty();
    if s.send(terminal.selection(SelectionAction::Pointer(pointer(
        event, tx, cells, first_row,
    )))) && !repaint
    {
        tx.live_only();
    }
    true
}

fn cancel_touch(s: &mut State, tx: &mut Tx, clear_focus: bool) -> bool {
    let Some(TouchSelection {
        visit: terminal, ..
    }) = s.terminal_touch_selection.take()
    else {
        return false;
    };
    if terminal.current(s) {
        s.send(terminal.selection(SelectionAction::Pointer(SelectionEvent::Cancel)));
        if clear_focus {
            tx.blur();
        }
    }
    true
}

pub(crate) fn cancel_hidden_touch(s: &mut State, tx: &mut Tx) -> bool {
    s.terminal_touch_selection
        .as_ref()
        .is_some_and(|touch| !touch.current(s))
        && cancel_touch(s, tx, false)
}

pub(crate) fn touch_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !s
        .terminal_touch_selection
        .as_ref()
        .is_some_and(|touch| touch.current(s))
    {
        return false;
    }
    if event.key == Key::Escape {
        return cancel_touch(s, tx, true);
    }
    if super::clipboard_command(event, 'c') {
        copy_touch(s, tx);
        return true;
    }
    false
}

fn copy_touch(s: &mut State, tx: &mut Tx) {
    let Some(touch) = s
        .terminal_touch_selection
        .as_ref()
        .filter(|touch| touch.current(s))
    else {
        return;
    };
    let terminal = touch.visit.clone();
    if copy(s, terminal) {
        cancel_touch(s, tx, true);
    }
}

// Keep an anchor in place of the composer without reserving an input row.
pub(crate) fn selection_anchor(s: &State, preview: Option<ReviewTerminal>) -> Option<El> {
    let touch = s.terminal_touch_selection.as_ref()?;
    (touch.visit.preview() == preview && touch.current(s))
        .then(|| rune::el().key("terminal-touch-selection").w_full().h(1.0))
}

const RANGE: &str = "terminal-touch-range";

// Mount the anchor inside the scrolling grid so it follows panning and zoom.
pub(super) fn grid_anchors(
    s: &State,
    frame: &super::TerminalFrame,
    cells: CellSize,
    window: std::ops::Range<usize>,
) -> Option<El> {
    let touch = s.terminal_touch_selection.as_ref()?;
    let mut rows = frame
        .rows
        .get(window.clone())?
        .iter()
        .enumerate()
        .filter_map(|(index, row)| Some((index, row.selected.as_ref()?)));
    let range = rows.next().map(|(first, span)| {
        let last = rows.next_back().map_or(first, |(index, _)| index);
        rune::el()
            .key(RANGE)
            .absolute(
                f32::from(*span.start()) * cells.width,
                first as f32 * cells.height,
            )
            .size(
                span.len() as f32 * cells.width,
                (last - first + 1) as f32 * cells.height,
            )
    });
    Some(
        rune::el()
            .absolute(0., 0.)
            .size(
                f32::from(frame.columns) * cells.width,
                window.len() as f32 * cells.height,
            )
            .children(range)
            .child(
                rune::el()
                    .absolute(0., -(window.start as f32) * cells.height)
                    .size(cells.width, cells.height)
                    .drawn_rect_into(&touch.grid),
            ),
    )
}

// A deliberate tap activates the button. A swipe starting on it instead
// selects from the cell underneath, using the grid's drawn origin and zoom.
fn drag_through(s: &mut State, event: &mut Drag, tx: &mut Tx) {
    let Some(touch) = s
        .terminal_touch_selection
        .as_ref()
        .filter(|touch| event.touch() && touch.current(s))
    else {
        return;
    };
    if event.phase == Phase::Down {
        event.set_data_rect(touch.grid.get());
        return;
    }
    let [left, top, width, height] = event.data_rect();
    if width <= 0. || height <= 0. {
        return;
    }
    let visit = touch.visit.clone();
    let cells = CellSize { width, height };
    let [x, y] = event.window_point();
    let mut drag = *event;
    drag.x = x - left;
    drag.y = y - top;
    if touch.drag != Some(TouchDrag::Actions) {
        if event.phase != Phase::Move || event.dx.hypot(event.dy) < 8. {
            return;
        }
        let mut press = drag;
        press.phase = Phase::Down;
        press.x -= event.dx;
        press.y -= event.dy;
        touch_drag(s, &visit, &press, tx, cells, 0);
    }
    touch_drag(s, &visit, &drag, tx, cells, 0);
    if event.phase == Phase::Move
        && let Some(touch) = &mut s.terminal_touch_selection
    {
        touch.drag = Some(TouchDrag::Actions);
    }
}

pub(crate) fn touch_actions_overlay(s: &State) -> Option<El> {
    use crate::{theme, ui};
    let touch = s.terminal_touch_selection.as_ref()?;
    if touch.drag == Some(TouchDrag::Grid) || !touch.current(s) || s.compact_drawer.is_some() {
        return None;
    }
    // Keep the pressed control mounted until Up so Rune retains its pointer.
    let forwarding = touch.drag == Some(TouchDrag::Actions);
    let selected = touch
        .visit
        .frame(s)?
        .rows
        .iter()
        .any(|row| row.selected.is_some());
    let (anchor, action) = if selected {
        (
            RANGE,
            ui::primary_button("terminal-touch-copy", "Copy", copy_touch)
                .label("Copy terminal selection")
                .h(44.0)
                .w(76.0),
        )
    } else {
        (
            "terminal-touch-selection",
            ui::label("Drag to select text")
                .key("terminal-selection-status")
                .role("status")
                .px(8.0),
        )
    };
    Some(
        row()
            .key("terminal-selection-actions")
            .items_center()
            .padding(3.0)
            .gap(4.0)
            .radius(8.0)
            .fill(ui::color(theme::CHROME))
            .border(1., ui::color(theme::BORDER))
            .opacity(if forwarding { 0.0 } else { 1.0 })
            .child(action.on_drag(drag_through))
            .child(
                ui::controls::close_button("terminal-touch-cancel", true, |s, tx| {
                    cancel_touch(s, tx, true);
                })
                .label("Cancel text selection")
                .help("Cancel text selection")
                .on_drag(drag_through),
            )
            .anchored(anchor, rune::Side::Top, rune::Align::Center, 12.0)
            .anchored_in("workspace-inset"),
    )
}

pub(crate) struct DragVisit {
    terminal: RoutedTerminal,
    mouse: Option<MouseDrag>,
    #[cfg(target_os = "macos")]
    link: Option<collie::terminal_screen::WebLink>,
}

impl DragVisit {
    pub(crate) fn in_review(&self) -> bool {
        self.terminal.preview().is_some()
    }
}

struct MouseDrag {
    cell: (u16, u16),
    ctrl: bool,
    release: ReservedCommand,
}

impl Drop for DragVisit {
    fn drop(&mut self) {
        if let Some(mouse) = self.mouse.take() {
            mouse.release.send(
                self.terminal
                    .input_command(mouse_input("release", mouse.cell, mouse.ctrl)),
            );
        }
    }
}

pub(super) fn review_drag(
    s: &mut State,
    visit: &ReviewVisit,
    event: &Drag,
    tx: &mut Tx,
    cells: CellSize,
) {
    if !visit.current(s) {
        return;
    }
    drag(s, RoutedTerminal::Review(visit.clone()), event, tx, cells);
    if event.phase == Phase::Up
        && !event.cancelled()
        && event.dx.abs() < 4.0
        && event.dy.abs() < 4.0
        && visit.kind() == ReviewTerminal::Tuicr
    {
        s.focus_tuicr(tx);
    }
}

pub(super) fn command_drag(s: &mut State, event: &Drag, tx: &mut Tx, cells: CellSize) {
    let Some(target) = input_target(s) else {
        if event.phase == Phase::Up {
            s.terminal_drag = None;
        }
        return;
    };
    drag(
        s,
        RoutedTerminal::Main(TerminalVisit::capture(s, target)),
        event,
        tx,
        cells,
    );
}

fn drag(s: &mut State, terminal: RoutedTerminal, event: &Drag, tx: &mut Tx, cells: CellSize) {
    let frame = terminal.frame(s);
    let mods = tx.mods();
    let cell = frame.map(|frame| {
        let x = (event.x / cells.width).floor().max(0.0) as u16;
        let y = (event.y / cells.height).floor().max(0.0) as u16;
        (
            x.min(frame.columns.saturating_sub(1)),
            y.min(frame.height().saturating_sub(1)),
        )
    });
    if event.phase == Phase::Down {
        let (Some(frame), Some(cell)) = (frame, cell) else {
            return;
        };
        let local_mouse_modifier =
            mods.shift || mods.alt || mods.logo || (cfg!(target_os = "macos") && mods.cmd);
        let report_mouse =
            frame.wheel == WheelBehavior::Mouse && !frame.reading_history && !local_mouse_modifier;
        #[cfg(target_os = "macos")]
        let link = if !report_mouse
            && event.clicks == 1
            && super::context_menu::can_preview(s, &terminal)
            && super::link_hover::permits_preview(mods)
        {
            link_at(frame, event, cells)
                .filter(|link| link.opens_on_click() || mods.cmd || mods.logo)
                .map(std::borrow::Cow::into_owned)
        } else {
            None
        };
        leader::cancel(s);
        tx.focus(terminal.focus(), false);
        s.terminal_drag = None;
        let mouse = if report_mouse {
            // A burst of motion may fill the queue. Hold one slot for the matching release.
            let Some(release) = s
                .worker
                .as_ref()
                .and_then(|worker| worker.reserve_for(terminal.epoch()))
            else {
                return;
            };
            if !terminal.input(s, mouse_input("press", cell, mods.ctrl)) {
                return;
            }
            Some(MouseDrag {
                cell,
                ctrl: mods.ctrl,
                release,
            })
        } else {
            s.send(terminal.selection(SelectionAction::Pointer(pointer(event, tx, cells, 0))));
            None
        };
        s.terminal_drag = Some(DragVisit {
            terminal,
            mouse,
            #[cfg(target_os = "macos")]
            link,
        });
        return;
    }
    let Some(mut visit) = s
        .terminal_drag
        .take()
        .filter(|visit| visit.terminal == terminal)
    else {
        return;
    };
    #[cfg(target_os = "macos")]
    let open = if event.dx.abs() >= 4.0 || event.dy.abs() >= 4.0 {
        visit.link = None;
        false
    } else {
        event.phase == Phase::Up
            && !event.cancelled()
            && visit.link.as_ref().is_some_and(|link| {
                terminal
                    .frame(s)
                    .and_then(|frame| link_at(frame, event, cells))
                    .as_deref()
                    == Some(link)
            })
    };
    if let Some(mouse) = &mut visit.mouse {
        if event.phase == Phase::Up {
            if !event.cancelled()
                && let Some(cell) = cell
            {
                mouse.cell = cell;
                mouse.ctrl = mods.ctrl;
            }
        } else if let Some(cell) = cell
            && cell != mouse.cell
            && s.worker.as_ref().is_some_and(|worker| {
                worker
                    .send_for(
                        terminal.epoch(),
                        terminal.input_command(mouse_input("motion", cell, mods.ctrl)),
                    )
                    .is_ok()
            })
        {
            mouse.cell = cell;
            mouse.ctrl = mods.ctrl;
        }
    } else {
        s.send(terminal.selection(SelectionAction::Pointer(pointer(event, tx, cells, 0))));
    }
    // Local pages, such as a review's report, open inside Collie; any other link goes to
    // the browser. The context menu still offers Open in Collie for those.
    #[cfg(target_os = "macos")]
    if open && let Some(link) = visit.link.as_ref() {
        let local = link.is_local();
        crate::journal::pressed(
            s,
            if local {
                "terminal-link-inside"
            } else {
                "terminal-link-browser"
            },
            tx,
        );
        if local {
            super::context_menu::open_in_collie(s, &terminal, link, tx);
        } else if let Err(error) = tx.open_url(&link.url) {
            crate::command_ui::navigation::set_feedback(s, error.to_string(), tx);
        }
    }
    if event.phase != Phase::Up {
        s.terminal_drag = Some(visit);
    }
}

#[cfg(target_os = "macos")]
fn link_at<'a>(
    frame: &'a collie::terminal_screen::TerminalFrame,
    event: &Drag,
    cells: CellSize,
) -> Option<std::borrow::Cow<'a, collie::terminal_screen::WebLink>> {
    if event.x < 0.0 || event.y < 0.0 {
        return None;
    }
    frame.web_link_at(
        (event.x / cells.width) as u16,
        (event.y / cells.height) as usize,
    )
}

fn mouse_input(action: &str, (x, y): (u16, u16), ctrl: bool) -> TerminalInput {
    json!({"type": "mouse", "payload": {
        "action": action, "button": "left", "x": x, "y": y, "mods": if ctrl { "ctrl" } else { "" }
    }})
    .into()
}

fn pointer(event: &Drag, tx: &Tx, cells: CellSize, first_row: usize) -> SelectionEvent {
    let pointer = || SelectionPointer {
        // The first cell sits against Android's back-gesture edge. Let a
        // finger start slightly inside the next cell and still catch column
        // one. Preserve precise adjustments, mouse and rectangular drags.
        x: if event.touch() && event.phase == Phase::Down && event.x < 1.5 * cells.width {
            0.0
        } else {
            event.x
        },
        y: event.y + first_row as f32 * cells.height,
        cell_width: cells.width,
        cell_height: cells.height,
        at: Instant::now(),
        rectangle: !event.touch() && tx.mods().alt,
        clicks: if event.touch() { 1 } else { event.clicks },
    };
    match event.phase {
        Phase::Down => SelectionEvent::Press(pointer()),
        Phase::Move => SelectionEvent::Drag(pointer()),
        Phase::Up if event.cancelled() => SelectionEvent::Cancel,
        Phase::Up => SelectionEvent::Release,
    }
}

fn copy(s: &mut State, visit: RoutedTerminal) -> bool {
    let (reply, response) = oneshot::channel();
    if s.send(visit.selection(SelectionAction::Copy(reply))) {
        s.terminal_copy = Some(CopyRequest {
            touch: touch_active(s, &visit),
            visit,
            reply: response,
        });
        return true;
    }
    false
}

pub(super) fn copy_command(s: &mut State, visit: TerminalVisit) {
    copy(s, RoutedTerminal::Main(visit));
}

pub(super) fn copy_review(s: &mut State, kind: ReviewTerminal) {
    if let Some(visit) = ReviewVisit::capture(s, kind) {
        copy(s, RoutedTerminal::Review(visit));
    }
}

pub(crate) fn poll_copy(s: &mut State, tx: &mut Tx) -> bool {
    let Some(mut copy) = s.terminal_copy.take() else {
        return false;
    };
    if !copy.visit.current(s)
        || (copy.touch && !TouchSelection::visible(&copy.visit, s))
        || (!copy.touch && copy.visit.preview().is_some() && tx.focused() != Some(copy.visit.focus()))
    {
        return false;
    }
    match copy.reply.try_recv() {
        Ok(Ok(Some(text))) => {
            if copy.touch {
                navigation::copy_with_feedback(s, text, "Copied", "Terminal selection copied", tx);
            } else {
                navigation::copy_and_announce(tx, text, "Terminal selection copied");
            }
        }
        Ok(Ok(None)) | Err(TryRecvError::Closed) => {
            if !copy.touch {
                return false;
            }
            copy_problem(s, "Could not copy the terminal selection", tx);
        }
        Ok(Err(error)) => s.notice = format!("Couldn't copy terminal selection: {error}"),
        Err(TryRecvError::Empty) => {
            s.terminal_copy = Some(copy);
            return false;
        }
    }
    true
}
