use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, text, text_input};

use super::{Filter, options::Item};
use crate::{
    State,
    command_ui::match_words,
    theme,
    ui::{color, controls::{self, toolbar_button}, font, label, search_icon},
};

const INPUT: &str = "patch-options-query";
const RESULTS: &str = "patch-options-matches";

pub(super) fn trigger(row_height: f32) -> El {
    toolbar_button("patch-options-filter", "", false, open)
        .label("Filter patch actions")
        .shortcut_hint("/")
        .press_on_return()
        .h(row_height)
        .px(5.0)
        .gap(4.0)
        .child(search_icon())
        .child(label("Search").color(color(theme::TEXT)))
        .child(
            text("/")
                .font(font(10.5, 550.0).mono())
                .color(color(theme::PROSE))
                .a11y_hidden(),
        )
}

fn open(s: &mut State, tx: &mut Tx) {
    let origin = tx.focused().unwrap_or("diff-file-picker").to_owned();
    s.review.patch_options_filter = Some(Filter {
        query: TextEdit::new(""),
        selected: None,
        origin,
    });
    tx.focus_when_shown(INPUT, tx.by_keys());
}

fn back(s: &mut State, tx: &mut Tx) {
    if let Some(filter) = s.review.patch_options_filter.take() {
        tx.focus_when_shown(&filter.origin, tx.by_keys());
    }
}

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods != Default::default() {
        return false;
    }
    if s.review.patch_options_filter.is_none()
        && matches!(&event.key, Key::Text(text) if text == "/")
    {
        if !tx.key_repeat() {
            open(s, tx);
        }
        return true;
    }
    if s.review.patch_options_filter.is_some() && event.key == Key::Escape {
        if !tx.key_repeat() {
            back(s, tx);
        }
        return true;
    }
    false
}

struct Candidate<'a> {
    item: &'a Item,
    title: String,
}

fn matches<'a>(menu: &'a super::Menu, query: &str) -> Vec<Candidate<'a>> {
    let query = query.to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    let mut matched: Vec<_> = menu
        .actions()
        .flat_map(super::options::Control::candidates)
        .filter(|(item, _)| !item.disabled)
        .filter_map(|(item, group)| {
            let title = group.map_or_else(
                || item.title.clone(),
                |group| format!("{group} · {}", item.title),
            );
            let name = title.to_lowercase();
            let detail = item.help.unwrap_or_default().to_lowercase();
            let shortcut = item.shortcut.as_deref().unwrap_or_default().to_lowercase();
            let score = match_words(
                &words,
                &[
                    (&name, 0, true),
                    (&detail, 35, false),
                    (&shortcut, 10, false),
                ],
            )?;
            Some((score, Candidate { item, title }))
        })
        .collect();
    matched.sort_by_key(|(score, _)| *score);
    matched.into_iter().map(|(_, result)| result).collect()
}

fn result_key(item: &Item) -> String {
    format!("patch-options-result/{}", item.key)
}

// Refreshes can hide unavailable actions while the menu is open.
// A missing selection must not transfer Enter to its former neighbour.
fn selected_index(filter: &Filter, results: &[Candidate<'_>]) -> Option<usize> {
    match filter.selected {
        Some(key) => results
            .iter()
            .position(|candidate| candidate.item.key == key),
        None => (!results.is_empty()).then_some(0),
    }
}

fn input_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if key(s, event, tx) {
        return true;
    }
    if event.mods != Default::default() || !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
        return false;
    }
    let Some(filter) = &s.review.patch_options_filter else {
        return false;
    };
    let menu = super::menu(s);
    let results = matches(&menu, &filter.query.text);
    if results.is_empty() {
        return true;
    }
    let index = selected_index(filter, &results);
    if event.key == Key::Enter {
        if !tx.key_repeat()
            && let Some(index) = index
        {
            results[index].item.run(s, tx);
        }
    } else {
        let last = results.len() - 1;
        let next = if event.key == Key::Up {
            index.map_or(last, |i| i.saturating_sub(1))
        } else {
            index.map_or(0, |i| (i + 1).min(last))
        };
        if let Some(filter) = &mut s.review.patch_options_filter {
            filter.selected = Some(results[next].item.key);
        }
        tx.scroll_into_view_in(RESULTS, result_key(results[next].item));
    }
    true
}

fn query_changed(s: &mut State, tx: &mut Tx) {
    if let Some(filter) = &mut s.review.patch_options_filter {
        filter.selected = None;
    }
    tx.scroll_to_instant(RESULTS, 0.0, 0.0);
}

pub(super) fn view(filter: &Filter, menu: &super::Menu, height: f32, row_height: f32) -> El {
    let matches = matches(menu, &filter.query.text);
    let active = selected_index(filter, &matches).map(|index| &matches[index]);
    let input_height = row_height.max(32.0);
    let mut input = text_input(&filter.query, font(13.0, 500.0))
        .key(INPUT)
        .label("Filter patch actions")
        .role("searchbox")
        .controls(RESULTS)
        .single_line()
        .placeholder("Filter patch actions…", color(theme::MUTED))
        .color(color(theme::TEXT))
        .fill(color(theme::FIELD))
        .radius(4.0)
        .grow(1.)
        .min_w(0.)
        .align_y(rune::Align::Center)
        .h(input_height)
        .px(7.0)
        .on_edit(|s: &mut State| {
            &mut s
                .review
                .patch_options_filter
                .as_mut()
                .expect("Patch filter is open")
                .query
        })
        .on_input_change(query_changed)
        .on_input_key(input_key);
    if let Some(active) = active {
        input = input.active_descendant(result_key(active.item));
    }
    let touch = row_height >= super::TOUCH_ROW_HEIGHT;
    let clear = (!filter.query.text.is_empty()).then(|| {
        controls::clear_search("patch-options-clear", INPUT, touch, |s, tx| {
            if let Some(filter) = &mut s.review.patch_options_filter {
                filter.query.clear();
                query_changed(s, tx);
            }
        })
    });
    let search = rune::row()
        .w_full()
        .gap(4.)
        .h(input_height)
        .child(
            toolbar_button("patch-options-search-back", "‹", false, back)
                .label("Back to patch options")
                .help("Back to patch options")
                .shortcut_hint("Escape")
                .press_on_return()
                .size(input_height, input_height),
        )
        .child(controls::search_field(input, clear, input_height, touch));
    let mut results = col()
        .key(RESULTS)
        .role("listbox")
        .label("Matching patch actions")
        .w_full()
        .max_h((height - input_height - 18.0).max(0.0))
        .min_h(0.0)
        .shrink()
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if matches.is_empty() {
        results = results.child(label("No matching patch actions").padding(7.0));
    } else {
        results = results.children(matches.iter().map(|candidate| {
            let selected = active.is_some_and(|active| candidate.item.key == active.item.key);
            candidate
                .item
                .row(&result_key(candidate.item), &candidate.title, row_height)
                .role("option")
                .focusable(false)
                .preserve_focus_on_press(true)
                .focus_selected(selected)
                .fill(if selected {
                    color(theme::SELECTED)
                } else {
                    rune::Color::TRANSPARENT
                })
                .hover(color(theme::option_hover(selected)))
        }));
    }
    col()
        .w_full()
        .min_h(0.0)
        .shrink()
        .gap(6.0)
        .child(search)
        .child(results)
}
