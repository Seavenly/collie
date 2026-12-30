use super::*;
use crate::{
    theme,
    ui::{color, type_scale},
};
use collie_protocol::chat::effort_label;
use rune::{ScrollSpec, col, row};

// Rune's grow() uses a zero flex basis. Reserve the measured label width
// before distributing extra space or wrapping a whole segment.
fn segment_width(name: &str, touch: bool) -> f32 {
    let text = rune::text::measure(name, &[], type_scale::control(), None).0;
    (text.ceil() + 14.).max(controls::target_size(touch, 0.))
}

fn heading(label: &str) -> El {
    ui::label(label)
        .font(type_scale::section())
        .color(color(theme::TEXT))
}

fn note(text: &str) -> El {
    ui::label(text)
        .font(type_scale::caption())
        .color(color(theme::MUTED))
        .wrap()
}

pub(super) fn close_dropdown(s: &mut State, tx: &mut Tx) {
    if let Some(c) = &mut s.chat {
        c.picker.dropdown = false;
        tx.focus_when_shown("model-dropdown", tx.by_keys());
    }
}

fn model_selector(name: &str, touch: bool, pending: bool, open: bool) -> El {
    controls::settings_disclosure(
        "model-dropdown",
        name,
        open,
        controls::target_size(touch, 34.),
        |s, tx| {
            if !picking(s) {
                return;
            }
            let p = &mut s.chat.as_mut().unwrap().picker;
            if p.busy() || p.catalog.is_none() {
                return;
            }
            p.dropdown = true;
            let id = format!("model-option-{}", p.model);
            tx.focus_when_shown(&id, tx.by_keys());
            tx.scroll_into_view_in("model-menu", id);
        },
    )
    .has_popup(rune::HasPopup::Menu)
    .controls("model-menu")
    .px(10.)
    .fill(color(theme::FIELD))
    .border(1., color(if open { theme::LINK } else { theme::BORDER }))
    .disabled(pending)
}

fn model_dropdown(models: &[ModelOption], chosen: usize, width: f32, touch: bool) -> El {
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
    for (i, model) in models.iter().enumerate() {
        let selected = chosen == i;
        let item = controls::list_item(row(), selected, theme::FIELD)
            .key(format!("model-option-{i}"))
            .role("menuitemradio")
            .focus_selected(selected)
            .label(&model.name)
            .checked(selected)
            .press_on_return()
            .on_press_tx(move |s, tx| choose_model(s, tx, i))
            .h(h)
            .w_full()
            .min_w(0.)
            .items_center()
            .px(10.)
            .gap(8.)
            .child(
                ui::label(&model.name)
                    .font(type_scale::body())
                    .color(color(theme::TEXT))
                    .grow(1.)
                    .min_w(0.)
                    .truncate()
                    .help(if model.description.is_empty() {
                        &model.name
                    } else {
                        &model.description
                    }),
            )
            .children(
                selected.then(|| controls::action_icon(ActionIcon::Check, color(theme::LINK))),
            );
        options = options.child(item);
    }
    options
}

// "Default" leaves the provider's configured level in place.
fn effort(model: &ModelOption, chosen: Option<&str>, touch: bool, pending: bool) -> El {
    let mut group = controls::segmented_group("Effort").w_full().flex_wrap();
    let levels = std::iter::once((None, "Default".to_owned(), String::new())).chain(
        model.efforts.iter().map(|e| {
            (
                Some(e.id.clone()),
                effort_label(&e.id),
                e.description.clone(),
            )
        }),
    );
    for (i, (id, title, description)) in levels.enumerate() {
        let selected = id.as_deref() == chosen;
        let segment = controls::segment(
            "model-levels",
            &format!("model-level-{i}"),
            &title,
            selected,
            touch,
            move |s, _| choose_effort(s, id.clone()),
        )
        .px(6.)
        .min_w(segment_width(&title, touch))
        .grow(1.)
        .disabled(pending);
        group = group.child(if description.is_empty() {
            segment
        } else {
            segment.help(&description)
        });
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
    let pending = p.busy();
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
    if let (Some(catalog), Some(model)) = (p.catalog.as_ref(), p.option()) {
        if let Some(running) = &c.usage.model {
            body = body.child(note(&format!("Running {running}")).key("model-running"));
        }
        body = body
            .child(heading("Model").key("model-label"))
            .child(model_selector(&model.name, touch, pending, p.dropdown));
        if !model.description.is_empty() {
            body = body.child(note(&model.description).key("model-description"));
        }
        if model.efforts.is_empty() {
            if model.id.is_none() && catalog.models.len() > 1 {
                body = body.child(note("Choose a model to set its effort."));
            }
        } else {
            body = body
                .child(heading("Effort").key("effort-label"))
                .child(effort(model, p.effort.as_deref(), touch, pending).key("effort-options"));
            let chosen = model
                .efforts
                .iter()
                .find(|e| Some(&e.id) == p.effort.as_ref());
            if let Some(level) = chosen.filter(|l| !l.description.is_empty()) {
                body = body.child(note(&level.description));
            } else if matches!(p.effort.as_deref(), Some("max" | "ultra")) {
                body = body.child(note("Uses your limits faster."));
            }
        }
        if let Some(error) = &p.error {
            body = body.child(ui::label(error).key("model-error").wrap());
        }
        let status = if p.restarting() {
            "Restarting the conversation…"
        } else {
            "Applies by restarting this conversation"
        };
        footer = footer
            .child(ui::label(status).grow(1.).min_w(0.).wrap())
            .child(
                ui::primary_button("model-confirm", "Apply", apply)
                    .min_w(76.)
                    .h(controls::target_size(touch, 30.))
                    .disabled(pending || !p.changed()),
            );
    } else if let Some(error) = &p.error {
        body = body.child(ui::label(error).key("model-error").wrap());
    } else {
        body = body.child(ui::label("Reading model choices…").key("model-loading"));
    }
    let ready = p.catalog.is_some();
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
                _ => return controls::scroll_key("model-list", event, tx),
            }
            true
        })
        .child(header)
        .child(body)
        .children(ready.then(|| {
            col()
                .w_full()
                .shrink_by(0.)
                .child(ui::divider())
                .child(footer)
        }))
        .children(
            p.catalog
                .as_ref()
                .filter(|_| p.dropdown)
                .map(|c| model_dropdown(&c.models, p.model, (width - pad * 2.).max(0.), touch)),
        );
    Some(ui::form_overlay("model-overlay", bounds).child(panel))
}
