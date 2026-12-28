use super::*;
use crate::{
    theme,
    ui::{color, type_scale},
};
use rune::{ScrollSpec, col, row};

fn option_name(name: &str) -> &str {
    let name = name.strip_suffix(" (current)").unwrap_or(name);
    name.strip_suffix(" (default)").unwrap_or(name)
}

fn segment_name(name: &str) -> &str {
    let name = option_name(name);
    if name.starts_with("More reasoning") {
        "More…"
    } else {
        name
    }
}

// Rune's grow() uses a zero flex basis. Reserve the measured label width
// before distributing extra space or wrapping a whole segment.
fn segment_width(name: &str, touch: bool) -> f32 {
    let text = rune::text::measure(segment_name(name), &[], type_scale::control(), None).0;
    (text.ceil() + 14.).max(controls::target_size(touch, 0.))
}

fn heading(label: &str) -> El {
    ui::label(label)
        .font(type_scale::section())
        .color(color(theme::TEXT))
}

fn choose(s: &mut State, tx: &mut Tx, menu: &Menu, index: usize) {
    if !current(s) {
        return;
    }
    if menu.is_model_list() {
        close_dropdown(s, tx);
    }
    if index == menu.selected {
        return;
    }
    let p = &s.chat.as_ref().unwrap().picker;
    if menu.models {
        if p.models.as_ref() == Some(menu) {
            change_model(s, tx, ModelMove::Select(menu.options[index].clone()));
        }
        return;
    }
    if p.waiting.is_some() || screen(s).and_then(|v| v.0).as_ref() != Some(menu) {
        return;
    }
    let key = if index < menu.selected {
        Key::Up
    } else {
        Key::Down
    };
    send_keys(s, tx, key, index.abs_diff(menu.selected));
}

pub(super) fn close_dropdown(s: &mut State, tx: &mut Tx) {
    if let Some(c) = &mut s.chat {
        c.picker.dropdown = false;
        tx.focus_when_shown("model-dropdown", tx.by_keys());
    }
}

fn model_selector(menu: &Menu, touch: bool, pending: bool, open: bool) -> El {
    controls::settings_disclosure(
        "model-dropdown",
        option_name(&menu.options[menu.selected]),
        open,
        controls::target_size(touch, 34.),
        |s, tx| {
            if !picking(s) {
                return;
            }
            let p = &mut s.chat.as_mut().unwrap().picker;
            if p.waiting.is_some() {
                return;
            }
            if let Some(models) = &p.models {
                p.dropdown = true;
                let id = format!("model-option-{}", models.selected);
                tx.focus_when_shown(&id, tx.by_keys());
                tx.scroll_into_view_in("model-menu", id);
            }
        },
    )
    .has_popup(rune::HasPopup::Menu)
    .controls("model-menu")
    .px(10.)
    .fill(color(theme::FIELD))
    .border(1., color(if open { theme::LINK } else { theme::BORDER }))
    .disabled(pending)
}

fn model_dropdown(menu: &Menu, width: f32, touch: bool, pending: bool) -> El {
    let h = controls::target_size(touch, 34.);
    let mut options = ui::dialog_dropdown(
        "model-menu",
        "Model",
        "model-dropdown",
        "model-overlay",
        touch,
    )
    .modal_tx(true, close_dropdown)
    .w(width);
    let page = |id: &str, title: &str, key: Key| {
        ui::chrome_button(id, title, false, move |s, tx| {
            change_model(s, tx, ModelMove::Page(key.clone()))
        })
        .w_full()
        .h(h)
        .disabled(pending)
    };
    if menu.above {
        options = options.child(page("model-prev", "Earlier models", Key::PageUp));
    }
    for (i, value) in menu.options.iter().enumerate() {
        let name = option_name(value);
        let id = format!("model-option-{i}");
        let selected = menu.selected == i;
        let expected = menu.clone();
        let select = move |s: &mut State, tx: &mut Tx| choose(s, tx, &expected, i);
        let item = controls::list_item(row(), selected, theme::FIELD)
            .key(id)
            .role("menuitemradio")
            .focus_selected(selected)
            .label(name)
            .checked(selected)
            .press_on_return()
            .on_press_tx(select)
            .h(h)
            .w_full()
            .min_w(0.)
            .items_center()
            .px(10.)
            .gap(8.)
            .child(
                ui::label(name)
                    .font(type_scale::body())
                    .color(color(theme::TEXT))
                    .grow(1.)
                    .min_w(0.)
                    .truncate()
                    .help_when_truncated(name),
            )
            .children(
                selected.then(|| controls::action_icon(ActionIcon::Check, color(theme::LINK))),
            );
        options = options.child(item.disabled(pending));
    }
    if menu.below {
        options = options.child(page("model-next", "More models", Key::PageDown));
    }
    options
}

fn codex_effort(menu: &Menu, touch: bool, pending: bool) -> El {
    let mut group = controls::segmented_group("Effort").w_full().flex_wrap();
    for (i, value) in menu.options.iter().enumerate() {
        let expected = menu.clone();
        group = group.child(
            controls::segment(
                "model-levels",
                &format!("model-level-{i}"),
                segment_name(value),
                i == menu.selected,
                touch,
                move |s, tx| choose(s, tx, &expected, i),
            )
            .px(6.)
            .min_w(segment_width(value, touch))
            .grow(1.)
            .help(option_name(value))
            .disabled(pending),
        );
    }
    group
}

fn claude_effort(menu: &Menu, level: &str, touch: bool, pending: bool) -> El {
    let Some(selected) = level_index(level) else {
        return ui::label(level);
    };
    let mut group = controls::segmented_group("Effort").w_full().flex_wrap();
    for (i, title) in CLAUDE_LEVELS.iter().enumerate() {
        let expected = menu.clone();
        group = group.child(
            controls::segment(
                "model-levels",
                &format!("model-level-{i}"),
                title,
                i == selected,
                touch,
                move |s, tx| {
                    if selected != i
                        && current(s)
                        && s.chat.as_ref().unwrap().picker.waiting.is_none()
                        && screen(s).and_then(|v| v.0).as_ref() == Some(&expected)
                    {
                        step_effort(s, tx, selected, i);
                    }
                },
            )
            .px(6.)
            .min_w(segment_width(title, touch))
            .grow(1.)
            .disabled(pending),
        );
    }
    group
}

pub(crate) fn dialog(s: &State, bounds @ [_, _, w, h]: [f32; 4], touch: bool) -> Option<El> {
    if !picking(s) {
        return None;
    }
    let c = s.chat.as_ref()?;
    let p = &c.picker;
    let width = (w - 24.).clamp(0., 420.);
    let compact = width < 300. || h < 320.;
    let pad = if compact { 8. } else { 16. };
    let pending = p.waiting.is_some();
    // Hold the previous effort control in place, disabled, while Codex
    // navigates through its model list to load the new levels.
    let menu = p.levels.as_ref().or(p.menu.as_ref());
    let title = "Model and effort";
    let header = controls::dialog_header(title, compact, touch).child(controls::close_button(
        "model-close",
        touch,
        close,
    ));
    let mut body = col()
        .key("model-list")
        .w_full()
        .shrink()
        .min_h(0.)
        .px(pad)
        .pb(12.)
        .gap(10.)
        .scroll(ScrollSpec::default());
    let mut footer = row()
        .w_full()
        .items_center()
        .shrink_by(0.)
        .px(pad)
        .gap(6.)
        .h(controls::action_row_height(touch, 30., compact));
    if let Some(error) = p.error {
        body = body.child(ui::label(error).wrap());
        footer = footer.child(rune::el().grow(1.)).child(
            ui::primary_button("chat-model-terminal", "Show terminal", toggle)
                .h(controls::target_size(touch, 30.)),
        );
    } else if let Some(m) = menu {
        if let Some(models) = p.models.as_ref() {
            body = body
                .child(heading("Model").key("model-label"))
                .child(model_selector(models, touch, pending, p.dropdown));
        }
        if let Some(level) = &m.effort {
            body = body
                .child(heading("Effort").key("effort-label"))
                .child(claude_effort(m, level, touch, pending).key("effort-options"));
            if p.unavailable {
                body = body.child(
                    ui::label(
                        "That level is unavailable. Check the selected effort before applying.",
                    )
                    .wrap(),
                );
            }
        } else if !m.is_model_list() {
            body = body
                .child(heading("Effort").key("effort-label"))
                .child(codex_effort(m, touch, pending).key("effort-options"));
            if m.next() || m.title == "Advanced Reasoning" {
                let (label, key) = if m.next() {
                    ("Show advanced levels", Key::Enter)
                } else {
                    ("Show standard levels", Key::Escape)
                };
                body = body.child(
                    ui::chrome_button("effort-toggle", label, false, move |s, tx| {
                        act(s, tx, key.clone())
                    })
                    .h(controls::target_size(touch, 28.))
                    .disabled(pending),
                );
            }
        } else if m.models {
            body = body.child(ui::label("Loading effort levels…"));
        }
        if m.title == "Advanced Reasoning" || m.effort.as_deref() == Some("Max") {
            body = body.child(ui::label("Uses your limits faster.").wrap());
        }
        footer = footer
            .child(ui::label("This session only").grow(1.).min_w(0.).wrap())
            .child(
                ui::primary_button("model-confirm", "Apply", |s, tx| act(s, tx, Key::Enter))
                    .min_w(76.)
                    .h(controls::target_size(touch, 30.))
                    .disabled(pending || m.next()),
            );
    } else {
        body = body.child(ui::label("Reading model choices…").key("model-loading"));
    }
    let panel = controls::dialog("model-dialog", title, theme::CHROME)
        .modal_tx(true, close)
        .focusable(true)
        .w(width)
        .max_h((h - 24.).max(0.))
        .on_key(|s: &mut State, event, tx| {
            if event.mods != Default::default() {
                return false;
            }
            match event.key {
                Key::Escape if s.chat.as_ref().is_some_and(|c| c.picker.dropdown) => {
                    close_dropdown(s, tx)
                }
                Key::Escape => close(s, tx),
                Key::Up | Key::Down if agent(s).is_some_and(|a| a.provider == Provider::Codex) => {
                    change_model(s, tx, ModelMove::Page(event.key.clone()))
                }
                Key::Left | Key::Right
                    if agent(s).is_some_and(|a| a.provider == Provider::Codex) =>
                {
                    act(
                        s,
                        tx,
                        if event.key == Key::Left {
                            Key::Up
                        } else {
                            Key::Down
                        },
                    )
                }
                Key::Up | Key::Down | Key::Left | Key::Right | Key::Enter => {
                    act(s, tx, event.key.clone())
                }
                _ => return controls::scroll_key("model-list", event, tx),
            }
            true
        })
        .child(header)
        .child(body)
        .children((menu.is_some() || p.error.is_some()).then(|| {
            col()
                .w_full()
                .shrink_by(0.)
                .child(ui::divider())
                .child(footer)
        }))
        .children(
            p.models
                .as_ref()
                .filter(|_| p.dropdown && p.error.is_none())
                .map(|models| model_dropdown(models, (width - pad * 2.).max(0.), touch, pending)),
        );
    Some(ui::form_overlay("model-overlay", bounds).child(panel))
}
