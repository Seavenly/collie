//! Prepare structured choices locally. Only the revision-bound decision editor posts.
use super::*;
use crate::{
    theme,
    ui::{self, chrome_button, color, type_scale},
};
use rune::{El, col, text};

#[derive(Default)]
pub(super) struct Choices {
    question: Option<hq::Question>,
    selected: std::collections::BTreeSet<(usize, usize)>,
}

pub(super) fn view(c: &Chat, q: &hq::Question, h: f32) -> El {
    let d = q.details.as_ref().unwrap();
    let current = c.choices.question.as_ref() == Some(q);
    let mut card = col().w_full().min_w(0.).gap(6.);
    if !ui::question_details::groups_are_body(d, &q.body) {
        card = card.child(ui::label(&q.body).wrap());
    }
    if !d.context.is_empty() {
        card = card.child(ui::label(&d.context).wrap());
    }
    for msg in &q.decision().unwrap().messages {
        card = card.child(ui::label(format!("{} · {}", msg.role, msg.text)).wrap());
    }
    let mut lines = vec![];
    for (i, g) in d.groups.iter().enumerate() {
        if !g.heading.is_empty() {
            card = card.child(
                text(&g.heading)
                    .font(type_scale::section())
                    .color(color(theme::TEXT))
                    .wrap(),
            );
        }
        let mut values = vec![];
        for (j, opt) in g.options.iter().enumerate() {
            let expected = q.clone();
            let checked = current && c.choices.selected.contains(&(i, j));
            let value = if opt.text.is_empty() {
                opt.label.clone()
            } else {
                format!("{} - {}", opt.label, opt.text)
            };
            if checked {
                values.push(value.clone());
            }
            let mut label = opt.label.clone();
            if opt.recommended {
                label.push_str(" · Recommended");
            }
            let mut body = col().grow(1.).min_w(0.).gap(3.).child(
                text(label)
                    .font(type_scale::body())
                    .color(color(if checked { theme::LINK } else { theme::TEXT }))
                    .wrap(),
            );
            if !opt.text.is_empty() {
                body = body.child(ui::label(&opt.text).wrap());
            }
            card = card.child(
                chrome_button(&format!("chat-choice/{i}/{j}"), "", checked, move |s, _| {
                    if blocking(s) != Some(&expected) {
                        return;
                    }
                    let draft = &mut s.chat.as_mut().unwrap().choices;
                    if draft.question.as_ref() != Some(&expected) {
                        *draft = Choices {
                            question: Some(expected.clone()),
                            ..Default::default()
                        };
                    }
                    if !draft.selected.remove(&(i, j)) {
                        draft.selected.insert((i, j));
                    }
                })
                .label(value)
                .focus_selected(checked)
                .w_full()
                .min_w(0.)
                .min_h(h)
                .py(7.)
                .gap(8.)
                .child(
                    rune::el()
                        .size(16., 16.)
                        .radius(4.)
                        .border(1., color(theme::MUTED))
                        .children(checked.then(|| {
                            ui::controls::action_icon(
                                ui::controls::ActionIcon::Check,
                                color(theme::LINK),
                            )
                        })),
                )
                .child(body),
            );
        }
        if !values.is_empty() {
            if d.groups.len() > 1 && !g.heading.is_empty() {
                lines.push(g.heading.clone());
            }
            lines.extend(values);
        }
    }
    if let Some(rec) = &d.recommendation {
        card = card.child(ui::label(rec).wrap());
    }
    let expected = q.clone();
    let value = lines.join("\n");
    card.child(
        ui::primary_button(
            "chat-answer",
            if value.is_empty() {
                "Write an answer"
            } else {
                "Review answer"
            },
            move |s, tx| {
                if blocking(s) != Some(&expected) {
                    return;
                }
                if value.is_empty() {
                    crate::decisions::select(s, tx, &expected.id);
                } else {
                    crate::decisions::prepare_choice(s, tx, &expected, &value);
                }
                if s.decisions.is_some() {
                    s.chat.as_mut().unwrap().choices = Choices::default();
                    index::panel(s, Panel::None, tx);
                    tx.focus_when_shown("decision-field", false);
                }
            },
        )
        .h(h)
        .w_full(),
    )
}
