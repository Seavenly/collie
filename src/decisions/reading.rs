//! Layout for agent-authored decisions. The original strings remain the source
//! for every draft and reply. Native approval prompts use their own controls.
use super::*;
use collie::server_api::QuestionOption;

fn marker(line: &str) -> Option<(&str, &str)> {
    let (label, rest) = line.split_once(' ')?;
    let number = label
        .strip_prefix('Q')
        .or_else(|| label.strip_suffix('.'))
        .or_else(|| label.strip_suffix(')'))?;
    (!rest.trim().is_empty()
        && !number.is_empty()
        && number.len() <= 3
        && number.bytes().all(|c| c.is_ascii_digit()))
    .then_some((label, rest.trim()))
}

// Older decisions sometimes pack an entire numbered list onto one line.
// Only unfold it when every subsequent clause is explicitly numbered.
fn lines(value: &str) -> Vec<&str> {
    let mut result = Vec::new();
    for line in value.lines().map(str::trim).filter(|v| !v.is_empty()) {
        let (lead, list) = line.split_once(": ").unwrap_or(("", line));
        if list.contains("; ") && list.split("; ").all(|s| marker(s).is_some()) {
            if !lead.is_empty() {
                result.push(&line[..lead.len() + 1]);
            }
            result.extend(list.split("; "));
        } else if line.chars().count() > 160 && marker(line).is_none() && !line.starts_with("- ") {
            let mut start = 0;
            for (at, _) in line.match_indices(". ") {
                if at - start >= 60
                    && line[at + 2..].starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit())
                {
                    result.push(&line[start..=at]);
                    start = at + 2;
                }
            }
            result.push(&line[start..]);
        } else {
            result.push(line);
        }
    }
    result
}

fn prose_text(s: &str) -> El {
    text(s)
        .font(font(14., 400.).lh(19.))
        .color(color(theme::PROSE))
        .wrap_anywhere()
}

fn references(s: &str) -> Option<(&str, &str)> {
    let (title, ids) = s
        .trim_end_matches('.')
        .strip_suffix(')')?
        .rsplit_once(" (")?;
    if ids.is_empty() || title.is_empty() {
        return None;
    }
    ids.split_whitespace()
        .all(|id| {
            id.strip_prefix('#')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        })
        .then_some((title, ids))
}

pub(super) fn prose(value: &str) -> El {
    let mut body = col().w_full().gap(6.);
    for line in lines(value) {
        // Keep each parenthesized group of pull requests with its description.
        if let Some((lead, rest)) = line.split_once(": ")
            && rest.contains("(#")
            && let Some(groups) = rest
                .split(" and ")
                .map(references)
                .collect::<Option<Vec<_>>>()
            && groups.len() > 1
        {
            body = body.child(prose_text(&line[..=lead.len()]));
            for (title, ids) in groups {
                body = body.child(
                    col()
                        .w_full()
                        .pl(14.)
                        .gap(2.)
                        .child(prose_text(title))
                        .child(
                            text(ids)
                                .font(font(12., 450.).mono().lh(17.))
                                .color(color(theme::MUTED))
                                .wrap_anywhere(),
                        ),
                );
            }
            continue;
        }
        let item = marker(line).or_else(|| line.strip_prefix("- ").map(|s| ("•", s)));
        let content = prose_text(item.map_or(line, |(_, s)| s));
        body = body.child(if let Some((label, _)) = item {
            row()
                .w_full()
                .gap(8.)
                .child(
                    text(label)
                        .font(font(12., 550.).mono().lh(19.))
                        .color(color(theme::MUTED))
                        .min_w(24.)
                        .shrink_by(0.),
                )
                .child(content.min_w(0.).grow(1.))
        } else {
            content
        });
    }
    body
}

pub(super) fn recommendation_star() -> El {
    static STAR: rune::Icon = rune::Icon {
        name: "collie-recommended",
        view: 16.,
        body: r#"<path fill="currentColor" stroke="currentColor" stroke-linejoin="round" d="M8 1.5 10 5.7 14.6 6.3 11.25 9.55 12.1 14.1 8 11.9 3.9 14.1 4.75 9.55 1.4 6.3 6 5.7Z"/>"#,
    };
    rune::icon(&STAR, 16.)
        .color(color(theme::WORKING))
        .label("Recommended")
        .help("Recommended")
        .shrink_by(0.)
}

pub(super) fn choice(
    key: &str,
    opt: &QuestionOption,
    d: &Dialog,
    editable: bool,
    small: bool,
) -> El {
    let answer = format!("{} - {}", opt.label, opt.text);
    let selected = editable && d.draft.choice.as_ref() == Some(&answer);
    let mut line = row()
        .w_full()
        .items_center()
        .gap(10.)
        .px(10.)
        .py(if small { 4. } else { 8. })
        .min_h(if small { 34. } else { 42. })
        .radius(6.)
        .fill(color(if selected {
            theme::SELECTED
        } else {
            theme::PANEL
        }));
    if editable {
        let control = key.to_owned();
        let label = if opt.recommended {
            format!("{answer}, recommended")
        } else {
            answer.clone()
        };
        line = crate::ui::motion::press(line)
            .key(key)
            .role("checkbox")
            .checked(selected)
            .label(&label)
            .focusable(true)
            .press_on_return()
            .focus_ring(1., 0., color(theme::LINK))
            .hover(color(if selected {
                theme::SELECTED
            } else {
                theme::BORDER
            }))
            .on_press_tx(move |s: &mut State, tx| {
                crate::journal::pressed(s, &control, tx);
                if let Some(d) = &mut s.decisions {
                    d.toggle(answer.clone());
                }
            });
    }
    let marker = row()
        .center()
        .min_w(26.)
        .min_h(26.)
        .px(6.)
        .radius(5.)
        .shrink_by(0.)
        .fill(color(theme::FIELD))
        .child(
            text(&opt.label)
                .font(font(13., 600.).mono())
                .color(color(if selected { theme::LINK } else { theme::TEXT })),
        );
    line.child(marker)
        .child(
            text(&opt.text)
                .font(font(14., 500.).lh(19.))
                .color(color(theme::TEXT))
                .grow(1.)
                .min_w(0.)
                .wrap_anywhere(),
        )
        .children(selected.then(|| controls::action_icon(controls::ActionIcon::Check, color(theme::LINK))))
        .children(opt.recommended.then(recommendation_star))
}
