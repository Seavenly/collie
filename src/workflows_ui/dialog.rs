//! Workflow dialog chrome, content identity and pinned actions.
use super::*;

fn content<'a>(
    s: &State,
    d: &'a Dialog,
    size: f32,
    touch: bool,
    disconnected: bool,
) -> (&'a str, El, Option<catalog::Preview>) {
    let (key, body) = if matches!(d.origin, Origin::PickHost) {
        ("wf-hosts", choose_host(s, size))
    } else if let Some(id) = &d.opening_run {
        let mut body = col().w_full().gap(8.);
        if d.error.is_none() {
            body = body.child(
                label("Loading run actions…")
                    .key("trail-actions-loading")
                    .wrap(),
            );
        } else if !disconnected && s.server_worker.is_some() {
            let host = d.host.clone();
            let id = id.clone();
            body = body.child(
                chrome_button("trail-actions-retry", "Retry", false, move |s, tx| {
                    run_actions(s, tx, &host, &id)
                })
                .h(size),
            );
        }
        ("wf-opening", body)
    } else if d.native.active() {
        (
            d.native.key(),
            col().w_full().child(flock::detail(d, size, touch)),
        )
    } else if d.comparison.is_object() {
        ("wf-comparison", activity::comparison(&d.comparison, size))
    } else if let Some(e) = &d.editor {
        ("wf-edit", editor::view(e, size, d))
    } else if plan::active(d) {
        ("wf-preview", plan::view(d, size))
    } else if d.scheduling {
        (
            "wf-research-schedule",
            research::schedule::confirmation(d, size),
        )
    } else if d.detail.is_object() {
        (
            if busy(&d.detail) {
                "wf-running"
            } else {
                d.detail["id"].as_str().unwrap_or("wf-report")
            },
            detail(d, size, touch),
        )
    } else if d.catalog.is_null() && d.history.is_null() {
        let body = if d.error.is_none() {
            col().child(label("Connecting to Collie Server…").wrap())
        } else if !disconnected && s.server_worker.is_some() {
            col().child(chrome_button("flow-retry", "Retry", false, list).h(size))
        } else {
            col()
        };
        ("wf-connecting", body)
    } else {
        let (body, action) = catalog::view(d, size, touch);
        let key = match d.page {
            Page::Run => "wf-home",
            Page::Library => "wf-catalog",
            Page::History => "wf-results",
        };
        return (key, body, action);
    };
    (key, body, None)
}

pub(crate) fn view(s: &State, bounds @ [_, _, w, h]: [f32; 4], touch: bool) -> Option<El> {
    let d = s.workflows.as_ref()?;
    let size = if touch { 44. } else { 32. };
    let disconnected = d.connection_changed(
        s.snapshot.connection_epoch,
        s.server_worker.as_ref(),
        &s.trails,
    );
    if !disconnected && let Some(picker) = &d.picker {
        return Some(picker.view(d, bounds, touch));
    }
    if d.editor.as_ref().is_some_and(editor::Editor::confirming) {
        return Some(editor::confirmation(s, d, bounds, size, disconnected));
    }
    let title = if let Some(editor) = &d.editor {
        editor.title(w < 340.)
    } else if d.native.editing_finding() {
        "Edit finding"
    } else if d.native.previewing_review() {
        "Review preview"
    } else if d.scheduling {
        "Repeat research"
    } else if let Some(title) = d.preview_title() {
        if w < 246. { "Preview" } else { title }
    } else if let Some(title) = d.native.completion_title() {
        title
    } else if let Some(title) = flock::decision_title(&d.native, w < 340.) {
        title
    } else if d.native.data["flock"] == "review" {
        if d.native.data["state"] == "pending" {
            "Pending review"
        } else {
            "Review findings"
        }
    } else if matches!(d.origin, Origin::RunActions) {
        "Run actions"
    } else if d.draft_library() {
        "Library"
    } else if matches!(d.origin, Origin::PickHost) || d.creating_trail() {
        "New trail"
    } else if d.native.enabled {
        "Trails"
    } else {
        "Workflows"
    };
    let mut header = controls::dialog_header(title, h < 480. || w < 340., touch);
    if !disconnected
        && (d.draft_library()
            || d.native.active()
            || d.detail.is_object()
            || d.editor.is_some()
            || d.comparison.is_object())
    {
        header = header.child(controls::icon_button(
            "flow-back",
            "Back",
            ActionIcon::Back,
            touch,
            back,
        ))
    } else if !disconnected && d.opening_run.is_none() && !matches!(d.origin, Origin::PickHost) {
        header = header.child(
            controls::icon_button(
                "flow-reload",
                "Refresh workflows",
                ActionIcon::Refresh,
                touch,
                catalog::refresh,
            )
            .disable_action_if(d.pending.is_some()),
        )
    }

    let data = if d.native.active() {
        &d.native.data
    } else {
        &d.detail
    };
    if !disconnected
        && !d.editing()
        && !d.native.approval()
        && !plan::active(d)
        && data["state"].is_string()
        && data["dryRun"] != true
        && data["dry_run"] != true
        && data["state"] != "dry-run"
        && let Some(id) = data["id"].as_str()
        && !s.trails.showing(&d.host, id)
    {
        let host = d.host.clone();
        let id = id.to_owned();
        header = header.child(controls::icon_button(
            "flow-trail",
            "Open execution in Trails",
            ActionIcon::Layers,
            touch,
            move |s, tx| {
                close(s, tx);
                crate::trails_ui::open(s, tx, &host, Some(&id));
            },
        ));
    }
    if !disconnected
        && !d.editing()
        && let Some(owner) = d.detail["owner"].as_str()
    {
        let id = collie::server_id::qualify(&d.host, owner);
        if s.attention
            .agents
            .iter()
            .any(|a| a.id == id && a.archived_at.is_none())
        {
            header = header.child(controls::icon_button(
                "wf-origin",
                "Open originating task",
                ActionIcon::Terminal,
                touch,
                move |s, tx| {
                    if let Some(target) = s
                        .attention
                        .agents
                        .iter()
                        .find(|a| a.id == id && a.archived_at.is_none())
                        .map(|a| a.target.clone())
                    {
                        close(s, tx);
                        s.reveal_terminal(&target, tx);
                    }
                },
            ));
        }
    }
    header = header.child(controls::close_button("flow-close", touch, |s, tx| {
        if s.workflows.as_ref().is_some_and(|d| d.editing()) {
            back(s, tx);
        } else {
            close(s, tx);
        }
    }));
    let (key, mut content, preview) = content(s, d, size, touch, disconnected);
    // A tall keyboard can leave just 144 logical points at 125% scale.
    // Let the heading scroll with the form before squeezing the active field.
    let short = touch && h < 220.;
    if short
        && d.editor
            .as_ref()
            .is_some_and(|e| e.data["action"] == "save")
    {
        content = content.child(editor::discard_button(d, size));
    }
    if matches!(d.origin, Origin::NewTrail | Origin::RunActions)
        || d.native.active()
        || d.detail.is_object()
    {
        let mut host = row()
            .w_full()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(6.)
            .child(device(s, &d.host));
        if d.catalog.is_object() && d.creating_trail() {
            host = host.child(
                controls::secondary_button("wf-library", "Library", touch, |s, tx| {
                    let d = s.workflows.as_mut().unwrap();
                    d.page = Page::Library;
                    d.error = None;
                    tx.scroll_to_instant("flow-scroll", 0., 0.);
                    tx.focus_when_shown("flow-back", tx.by_keys());
                })
                .h(size)
                .disable_action_if(d.pending.is_some()),
            );
        }
        content = col()
            .w_full()
            .gap(10.)
            .child(host.key("trail-destination"))
            .child(content);
    }
    if disconnected {
        content = col()
            .w_full()
            .gap(8.)
            .child(heading("Task host changed"))
            .child(label("Close and reopen this dialog to use the current connection.").wrap())
            .child(content.inert().opacity(0.65));
    } else if d.pending.is_some() && (d.editor.is_some() || d.creating_trail() && preview.is_some())
    {
        content = content.inert();
    } else if d.native.active() && d.pending.is_some() && !d.reading {
        content = content.inert();
        header = header.child(controls::activity_ring(14., color(theme::ACCENT), None));
    }
    if let Some(e) = &d.error
        && !disconnected
        && !plan::active(d)
    {
        let error = label(e)
            .role("alert")
            .color(color(theme::ERROR_TEXT))
            .w_full()
            .wrap_anywhere();
        let error = if d.creating_trail() || d.editor.is_some() {
            let key = if d.editor.is_some() {
                "wf-editor-error"
            } else {
                "trail-preview-error"
            };
            col()
                .key(key)
                .w_full()
                .gap(6.)
                .focusable(true)
                .child(error)
                .children(
                    d.creating_trail()
                        .then(|| flock::recovery(d, e, touch))
                        .flatten(),
                )
                .on_mount(move |_: &mut State, tx| {
                    tx.focus(key, tx.by_keys());
                    // Reveal the start of the alert past the scrolling header.
                    tx.scroll_to_instant("flow-scroll", 0., if short { size } else { 0. });
                })
        } else {
            error.key("flow-error")
        };
        content = col().w_full().gap(8.).child(error).child(content)
    }
    let margin = if short { 0. } else { 24. };
    let mut heading = Some(
        col()
            .key("flow-heading")
            .w_full()
            .child(header)
            .child(divider()),
    );
    let pinned = if short { None } else { heading.take() };
    Some(
        form_overlay("flow-overlay", bounds).child(
            controls::dialog("flow-dialog", title, theme::PANEL)
                .modal_tx(d.approval_ready_at.is_none(), escape)
                .w((w - margin).clamp(0., 650.))
                .max_h((h - margin).clamp(0., 740.))
                .children(pinned)
                .child(
                    col()
                        .key("flow-scroll")
                        .scroll_edge_fade(if d.preview_title().is_some() { 10. } else { 0. })
                        .w_full()
                        .min_h(0.)
                        .shrink()
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .on_layout_tx(move |_: &mut State, _, tx| {
                            if touch {
                                let field = match tx.focused() {
                                    Some("flock-field-finding") => {
                                        Some("flock-field-finding-container".to_owned())
                                    }
                                    Some("flock-field-answer") => {
                                        Some("flock-field-answer-container".to_owned())
                                    }
                                    Some(
                                        key @ ("flow-target" | "flow-focus" | "wf-project"
                                        | "wf-name" | "wf-input" | "wf-batch"
                                        | "wf-override-model"),
                                    ) => Some(key.to_owned()),
                                    Some(key)
                                        if key.starts_with("flock-field-")
                                            || key.starts_with("wf-model-") =>
                                    {
                                        Some(key.to_owned())
                                    }
                                    Some(key) => key
                                        .strip_prefix("flock-goal-")
                                        .map(|id| format!("flock-edit-{id}")),
                                    None => None,
                                };
                                if let Some(field) = field {
                                    tx.scroll_center_unless_visible_in_instant(
                                        "flow-scroll",
                                        field,
                                    );
                                }
                            }
                            tx.live_only();
                        })
                        .children(heading)
                        .child(content.key(key).padding(if short { 8. } else { 16. })),
                )
                .children(
                    (!disconnected && (plan::active(d) || d.editor.is_some()))
                        .then(|| divider().key("wf-footer-rule")),
                )
                .children(
                    preview
                        .filter(|_| !disconnected)
                        .map(|action| action.footer(d, size, short)),
                )
                .children(
                    (!disconnected)
                        .then(|| flock::footer(d, size, w < 360., h < 480.))
                        .flatten(),
                )
                .children(
                    (!disconnected && plan::active(d))
                        .then(|| plan::footer(d, size, w < 360.).key("wf-approval")),
                )
                .children(
                    (!disconnected && d.editor.is_some())
                        .then(|| editor::footer(d, size, short).key("wf-save-footer")),
                ),
        ),
    )
}
