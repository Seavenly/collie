//! Catalog choices stay inline until the labels or number of options need a page.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Field {
    Practice,
    Profile,
    Program,
    InputProgram,
    Definition,
    EditorProfile,
    Route,
    Parent,
    Fallback,
}

impl Field {
    fn id(self) -> &'static str {
        match self {
            Self::Route => "wf-route",
            Self::Parent => "wf-parent",
            Self::Fallback => "wf-alt",
            Self::Practice | Self::Profile | Self::EditorProfile => "flow-profile",
            Self::Program | Self::InputProgram => "flow-program",
            Self::Definition => "wf-definition",
        }
    }

    fn key(self, name: &str) -> String {
        if name.is_empty() {
            match self {
                Self::Parent => "wf-parent-none",
                Self::Definition => "wf-predefined",
                Self::Fallback => "wf-strict",
                _ => "flow-default",
            }
            .into()
        } else {
            format!("{}-{name}", self.id())
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Route => "Preview profile",
            Self::Parent => "Parent profile",
            Self::Fallback => "Quota fallback",
            Self::Practice | Self::Profile | Self::EditorProfile => "Profile",
            Self::Program | Self::InputProgram | Self::Definition => "Program",
        }
    }

    fn selected(self, d: &Dialog) -> &str {
        match self {
            Self::Parent | Self::Fallback => {
                let field = if matches!(self, Self::Parent) {
                    "extends"
                } else {
                    "fallback"
                };
                d.editor
                    .as_ref()
                    .and_then(|e| e.data["profile"][field].as_str())
                    .unwrap_or_default()
            }
            Self::Practice => &d.practice_profile,
            Self::EditorProfile => &d.editor.as_ref().unwrap().profile,
            Self::Route => value(&d.detail["profile"]),
            Self::Profile => &d.profile,
            Self::Program => &d.program,
            Self::Definition => &d.native.program,
            Self::InputProgram => &d.input_program,
        }
    }

    fn select(self, s: &mut State, tx: &mut Tx, value: &str) {
        let d = s.workflows.as_mut().unwrap();
        if d.pending.is_some() {
            return;
        }
        if !matches!(self, Self::Route) {
            d.error = None;
        }
        let dest = match self {
            Self::Parent | Self::Fallback => {
                let field = if matches!(self, Self::Parent) {
                    "extends"
                } else {
                    "fallback"
                };
                if let Some(e) = &mut d.editor {
                    e.data["profile"][field] = if value.is_empty() {
                        V::Null
                    } else {
                        json!(value)
                    };
                }
                return;
            }
            Self::Practice => &mut d.practice_profile,
            Self::EditorProfile => &mut d.editor.as_mut().unwrap().profile,
            Self::Route => return plan::refresh(s, tx, value),
            Self::Profile => &mut d.profile,
            Self::Program => &mut d.program,
            Self::Definition => &mut d.native.program,
            Self::InputProgram => &mut d.input_program,
        };
        value.clone_into(dest);
    }

    fn trigger(self) -> String {
        format!("{}s-open", self.id())
    }

    pub(super) fn control(self, d: &Dialog, h: f32, items: Vec<(&str, &str)>) -> El {
        let disabled = d.pending.is_some() || matches!(self, Self::Route) && !plan::can_refresh(d);
        let selected = self.selected(d);
        let group = format!("{}s", self.id());
        if items.len() <= 5 && items.iter().all(|(_, label)| label.len() <= 14) {
            let mut buttons = controls::segmented_group(self.title()).flex_wrap();
            for (value, label) in items {
                let name = value.to_owned();
                buttons = buttons.child(
                    controls::segment(
                        &group,
                        &self.key(value),
                        label,
                        selected == value,
                        h >= 44.,
                        move |s, tx| self.select(s, tx, &name),
                    )
                    .h(h)
                    .disable_action_if(disabled),
                );
            }
            return buttons;
        }
        let title = items
            .iter()
            .find(|(value, _)| *value == selected)
            .map(|(_, label)| *label)
            .unwrap_or("Choose…");
        let options: Vec<_> = items
            .iter()
            .map(|(value, label)| (value.to_string(), label.to_string()))
            .collect();
        chrome_button(&self.trigger(), "", false, move |s, tx| {
            let d = s.workflows.as_mut().unwrap();
            if d.pending.is_some() {
                return;
            }
            d.picker = Some(Picker {
                field: self,
                options: options.clone(),
                query: TextEdit::new(""),
                active: None,
                viewport: Default::default(),
            });
            tx.scroll_to_instant("flow-scroll", 0., 0.);
            tx.focus_when_shown(
                if tx.by_keys() {
                    "flow-choice-search"
                } else {
                    "flow-close"
                },
                tx.by_keys(),
            );
        })
        .disable_action_if(disabled)
        .label(format!("{}, {title}", self.title()))
        .w_full()
        .h_fit()
        .min_h(h)
        .py(7.)
        .gap(6.)
        .fill(color(theme::FIELD))
        .child(heading(title).wrap_anywhere().grow(1.).min_w(0.))
        .child(label("›"))
    }
}

pub(super) struct Picker {
    field: Field,
    options: Vec<(String, String)>,
    query: TextEdit,
    active: Option<usize>,
    viewport: controls::ListViewport,
}

pub(super) fn dismiss(s: &mut State, tx: &mut Tx) {
    if let Some(p) = s.workflows.as_mut().and_then(|d| d.picker.take()) {
        let key = p.field.trigger();
        tx.focus_when_shown(key.clone(), tx.by_keys());
        tx.scroll_center_unless_visible_in_instant("flow-scroll", key);
    }
}

const INPUT: &str = "flow-choice-search";
const RESULTS: &str = "flow-choice-results";

fn choose(s: &mut State, tx: &mut Tx, index: usize) {
    let d = s.workflows.as_mut().unwrap();
    let Some(picker) = d.picker.as_ref() else {
        return;
    };
    let name = picker.options[index].0.clone();
    let field = picker.field;
    dismiss(s, tx);
    field.select(s, tx, &name);
}

fn navigate(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    use controls::{PickerAction, PickerKey};
    let Some(key) = PickerKey::from_event(event, tx.key_repeat()) else {
        return false;
    };
    let Some(p) = s.workflows.as_mut().and_then(|d| d.picker.as_mut()) else {
        return false;
    };
    let matches = p.matches();
    match p
        .viewport
        .navigate(key, p.active.or(Some(0)), matches.len())
    {
        PickerAction::Move(i) => {
            p.active = Some(i);
            tx.scroll_into_view_in(RESULTS, p.field.key(&p.options[matches[i]].0));
        }
        PickerAction::Activate(i) => choose(s, tx, matches[i]),
        PickerAction::Consumed => {}
    }
    true
}

impl Picker {
    // The options are immutable while open. Only a query edit resets the cursor.
    fn matches(&self) -> Vec<usize> {
        let query = self.query.text.trim().to_ascii_lowercase();
        self.options
            .iter()
            .enumerate()
            .filter_map(|(i, (_, name))| {
                (query.is_empty() || name.to_ascii_lowercase().contains(&query)).then_some(i)
            })
            .collect()
    }

    fn reset(s: &mut State, tx: &mut Tx) {
        if let Some(p) = s.workflows.as_mut().and_then(|d| d.picker.as_mut()) {
            p.viewport.reset_search(&mut p.active, RESULTS, tx);
        }
    }

    pub(super) fn view(&self, d: &Dialog, bounds: [f32; 4], touch: bool) -> El {
        let field = self.field;
        let matches = self.matches();
        let active = self.active.unwrap_or(0);
        let h = controls::target_size(touch, 34.);
        let mut query = text_input(&self.query, font(15., 500.))
            .key(INPUT)
            .role("searchbox")
            .label(format!("Search {}s", field.title().to_ascii_lowercase()))
            .controls(RESULTS)
            .single_line()
            .align_y(rune::Align::Center)
            .grow(1.)
            .min_w(0.)
            .color(color(theme::TEXT))
            .placeholder(field.title(), color(theme::MUTED))
            .on_edit(|s: &mut State| {
                &mut s.workflows.as_mut().unwrap().picker.as_mut().unwrap().query
            })
            .on_input_change(Self::reset)
            .on_input_key(navigate);
        if let Some(&index) = matches.get(active) {
            query = query.active_descendant(field.key(&self.options[index].0));
        }
        let clear = (!self.query.text.is_empty()).then(|| {
            controls::clear_search("flow-choice-clear", INPUT, touch, |s, tx| {
                s.workflows
                    .as_mut()
                    .unwrap()
                    .picker
                    .as_mut()
                    .unwrap()
                    .query
                    .clear();
                Self::reset(s, tx);
            })
        });
        let header = row()
            .w_full()
            .items_center()
            .h(h + 4.)
            .pl(10.)
            .pr(2.)
            .gap(4.)
            .child(controls::search_field(query, clear, h, touch))
            .child(
                controls::close_button("flow-close", touch, dismiss)
                    .label("Close picker")
                    .help("Close picker"),
            );
        let mut choices = col().w_full().padding(4.).gap(2.);
        for (position, index) in matches.iter().copied().enumerate() {
            let (value, title) = &self.options[index];
            let selected = field.selected(d) == value;
            let cursor = position == active;
            choices = choices.child(
                chrome_button(&field.key(value), "", cursor, move |s, tx| {
                    choose(s, tx, index)
                })
                .role("radio")
                .checked(selected)
                .label(title)
                .w_full()
                .h_fit()
                .min_h(h)
                .py(6.)
                .gap(4.)
                .child(
                    text(title)
                        .font(crate::ui::type_scale::result_title())
                        .color(color(theme::TEXT))
                        .wrap_anywhere()
                        .grow(1.)
                        .min_w(0.),
                )
                .child(if selected {
                    controls::action_icon(ActionIcon::Check, color(theme::TEXT))
                } else {
                    rune::el().size(16., 16.)
                }),
            );
        }
        if matches.is_empty() {
            choices = choices.child(label("No matches").role("status").padding(10.));
        }
        let results = self
            .viewport
            .search_results(RESULTS)
            .role("radiogroup")
            .label(field.title())
            .w_full()
            .min_h(0.)
            .max_h(480.)
            .shrink()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(choices);
        crate::ui::picker_overlay("flow-overlay", bounds).child(
            controls::dialog("flow-dialog", field.title(), theme::PANEL)
                .w((bounds[2] - 24.).clamp(0., 540.))
                .shrink()
                .modal_tx(true, dismiss)
                .child(header)
                .child(divider())
                .child(results),
        )
    }
}
