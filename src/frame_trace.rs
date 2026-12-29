//! Opt-in desktop diagnostics. No task identifiers, input or terminal contents.
use super::{State, poll, ui};
use rune::{App, AppSpec, Cx, El, Tx};
use std::cell::Cell;

#[derive(Clone, Copy, Default)]
struct Changes {
    polls: u32,
    changed: u32,
    views: u32,
    focused: Option<bool>,
}

// Both the callbacks and the window run on the event loop thread.
thread_local! {
    static CHANGES: Cell<Changes> = Cell::default();
}

fn traced_poll(state: &mut State, elapsed: f64, tx: &mut Tx) -> bool {
    let changed = poll(state, elapsed, tx);
    let mut counts = CHANGES.get();
    counts.polls += 1;
    counts.changed += u32::from(changed);
    counts.focused = state.window_focused;
    CHANGES.set(counts);
    changed
}

fn traced_view(state: &State, cx: &mut Cx<State>) -> El {
    let mut counts = CHANGES.get();
    counts.views += 1;
    counts.focused = state.window_focused;
    CHANGES.set(counts);
    ui::view(state, cx)
}

pub(super) fn app(mut spec: AppSpec<State>) -> App<State> {
    if std::env::var_os("COLLIE_FRAME_TRACE").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return App::new(spec);
    }
    spec.poll = Some(traced_poll);
    spec.view = traced_view;
    let start = std::time::Instant::now();
    App::new(spec).on_frame_encoded(move |frame| {
        let counts = CHANGES.replace(Changes { focused: CHANGES.get().focused, ..Changes::default() });
        eprintln!(
            "collie-frame ms={} seq={} outcome={:?} skip={:?} focused={:?} polls={} changed={} views={} input={} update_ms={:?} encode_ms={:?} cache={:?}",
            start.elapsed().as_millis(), frame.seq(), frame.outcome(), frame.skipped(),
            counts.focused, counts.polls, counts.changed, counts.views,
            frame.input_to_frame().is_some(), frame.update_ms(), frame.encode_ms(), frame.cache_counts()
        );
    })
}
