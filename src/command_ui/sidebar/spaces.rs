//! A space owns a Rex window. The local filter only changes what Command lists.
use super::{Catalog, CommandView, Group, Menu, SPACES, close_menu, pt, touch_target};
use crate::{
    State,
    command_ui::{rename, tabs, task_row},
    theme,
    ui::{
        anchored_menu, chrome_button, color, controls::count_badge, divider, font, label,
        menu_item, with_availability,
    },
};
use collie::{backend::Session, server_id::server_of};
use rune::{Align, El, ScrollSpec, Side, col, el, row, text};

pub(in crate::command_ui) const FILTER: &str = "space-filter";
const ALL: &str = "space-filter-all";
pub(super) const COLORS: [(&str, theme::Role); 4] = [
    ("Blue", theme::HOST_BLUE),
    ("Violet", theme::HOST_VIOLET),
    ("Mint", theme::HOST_MINT),
    ("Peach", theme::HOST_PEACH),
];

impl CommandView {
    pub(in crate::command_ui) fn includes_space(&self, id: &str) -> bool {
        self.space_filter.is_empty() || self.space_filter.contains(id)
    }

    fn toggle_space(&mut self, id: &str) {
        if !self.space_filter.remove(id) {
            self.space_filter.insert(id.to_owned());
        }
    }

    pub(in crate::command_ui) fn default_space(s: &State, id: &str) -> bool {
        let server = server_of(id);
        if let Some(saved) = s.command.navigation().default_spaces.get(server) {
            return saved == id;
        }
        s.snapshot.sessions.iter().find(|space| server_of(&space.session_id) == server)
            .is_some_and(|space| space.session_id == id)
    }

    pub(super) fn set_default_space(s: &mut State, id: String) {
        Self::change_navigation(s, move |prefs| {
            prefs.explicit_defaults.insert(server_of(&id).to_owned());
            prefs.default_spaces.insert(server_of(&id).to_owned(), id.clone());
        });
    }

    pub(crate) fn reconcile_spaces(s: &mut State) {
        // Older profiles saved the first Rex session without distinguishing
        // automatic choices. Adopt the host ID unless explicitly overridden.
        let mut seen = std::collections::HashSet::new();
        let mut defaults = Vec::new();
        let prefs = s.command.navigation();
        for space in s.snapshot.sessions.iter() {
            let id = &space.session_id;
            let server = server_of(id);
            if !seen.insert(server)
                || !(crate::servers::multiple(s) || (s.snapshot.catalog_loaded && s.snapshot.catalog_error.is_none()))
                || !tabs::actions::space_online(s, id)
            {
                continue;
            }
            let exists = |key: &&String| s.snapshot.sessions.iter().any(|item| item.session_id == **key);
            let saved = prefs.default_spaces.get(server).filter(exists);
            if saved.is_some() && prefs.explicit_defaults.contains(server) {
                continue;
            }
            let host = s.attention.default_spaces.iter().find(|key| server_of(key) == server);
            // Rex and attention arrive independently. Wait for the advertised
            // session instead of binding to a different Space during startup.
            if host.is_some() && host.filter(exists).is_none() {
                continue;
            }
            let target = host.or(saved).unwrap_or(id);
            if saved != Some(target) {
                defaults.push(target.clone());
            }
        }
        if !defaults.is_empty() {
            Self::change_navigation(s, move |prefs| {
                for id in &defaults {
                    let server = server_of(id);
                    prefs.explicit_defaults.remove(server);
                    prefs.default_spaces.insert(server.to_owned(), id.clone());
                }
            });
        }
        crate::command_ui::launch::apply_agent_default(s);
        if s.command.space_filter.is_empty() {
            return;
        }
        let missing: Vec<_> = s
            .command
            .space_filter
            .iter()
            .filter(|id| {
                !s.snapshot
                    .sessions
                    .iter()
                    .any(|space| &space.session_id == *id)
                    && tabs::actions::space_online(s, id)
            })
            .cloned()
            .collect();
        for id in missing {
            s.command.space_filter.remove(&id);
        }
    }

    pub(crate) fn resume_space(&self, agent: &str) -> Option<&str> {
        self.navigation().default_spaces.get(server_of(agent)).map(String::as_str)
    }

    pub(crate) fn single_space(&self) -> Option<&str> {
        (self.space_filter.len() == 1).then(|| self.space_filter.iter().next().unwrap().as_str())
    }
}

pub(in crate::command_ui) fn agent_mode(s: &State, catalog: &Catalog<'_>) -> bool {
    s.server_expected()
        || !s.command.space_filter.is_empty()
        || !s.archive.visible.is_empty()
        || catalog.all().any(|tab| tab.group.is_some())
}

pub(super) fn tint(s: &State, space: &Session) -> theme::Role {
    let id = &space.session_id;
    let index = id.bytes().fold(0, u8::wrapping_add) as usize % COLORS.len();
    let name = s.command.preferences.space_colors.get(id);
    COLORS
        .iter()
        .find(|(title, _)| name.is_some_and(|n| n == title))
        .unwrap_or(&COLORS[index])
        .1
}

fn mark(s: &State, space: &Session) -> El {
    el().size(7., 7.)
        .radius(2.)
        .fill(color(tint(s, space)))
        .shrink_by(0.)
}

pub(in crate::command_ui) fn owner_mark(s: &State, tab: &crate::command_ui::Tab<'_>) -> El {
    mark(s, tab.space)
        .key(format!("space-mark/{}", tab.block.block_id))
        .label(tab.space.label.as_str())
        .help(tab.space.label.as_str())
}

pub(in crate::command_ui) fn owner(
    s: &State,
    tab: &crate::command_ui::Tab<'_>,
    sidebar_width: f32,
    touch: bool,
) -> El {
    let target = tab.id();
    let key = format!("task-space/{}", target.block);
    let title = &tab.space.label;
    let width = (sidebar_width * 0.25).min(78.);
    // Reserve useful title space at large zoom while keeping the move button.
    let content = if tab.provider.is_some() && sidebar_width < 210. {
        row().size(16., 16.).center().child(mark(s, tab.space))
    } else {
        let tone = color(tint(s, tab.space));
        let base = color(if tab.is_current(s) { theme::SELECTED } else { theme::PANEL });
        let fill = base.mix(tone, 0.13);
        row()
            .items_center()
            .min_w(0.)
            .max_w(width)
            .px(5.)
            .h(16.)
            .radius(8.)
            .fill(fill)
            .child(
                text(title)
                    .font(font(pt(9.5), 500.))
                    .color(crate::ui::readable_ink(tone, fill, 4.5))
                    .min_w(0.)
                    .truncate(),
            )
    }.key(format!("space-pill/{}", target.block));
    if touch || s.compact_layout || tabs::actions::for_target(s, &target).is_none() {
        return content.max_w(width).label(title).help(title);
    }
    let anchor = key.clone();
    chrome_button(&key, "", false, move |s, tx| {
        tabs::actions::open_for(s, &target, &anchor, tx)
    })
    .max_w(width)
    .min_w(0.)
    .px(0.)
    .h(18.)
    .child(content)
    .label(format!("Move tab from {title}"))
    .help(format!(
        "{title} · Move tab and all its panes to another space"
    ))
}

fn header(s: &State, catalog: &Catalog<'_>, touch: bool, compact: bool) -> El {
    let selected = &s.command.space_filter;
    let mut names = catalog
        .spaces
        .iter()
        .filter(|(space, _)| selected.contains(&space.session_id))
        .map(|(space, _)| space.label.as_str());
    let first = names.next().unwrap_or("Unavailable");
    let title = match selected.len() {
        0 => "All spaces".to_owned(),
        1 => first.to_owned(),
        2 => format!("{first}, {}", names.next().unwrap_or("Unavailable")),
        n => format!("{first} +{}", n - 1),
    };
    let hidden = catalog
        .all()
        .filter(|tab| {
            !s.command.includes_space(&tab.space.session_id)
                && (tab.group == Some(Group::NeedsYou) || tab.questions.oldest.is_some())
        })
        .count();
    let open = s.command.sidebar_menu == Some(Menu::Filter);
    let trigger = chrome_button(FILTER, "", open, |s, tx| {
        s.command.sidebar_menu = Some(Menu::Filter);
        if tx.by_keys() {
            tx.focus_when_shown(ALL, true);
        }
    })
    .expanded(open)
    .label(format!("Filter by space, {title}"))
    .help(&title)
    .grow(1.)
    .min_w(0.)
    .h(touch_target(touch, 28.))
    .px(5.)
    .gap(5.)
    .child(
        text(&title)
            .font(font(pt(12.), 500.))
            .color(color(theme::TEXT))
            .truncate()
            .min_w(0.)
            .grow(1.),
    )
    .child(label("▾"));
    col()
        .key("space-filter-header")
        .w_full()
        .child(
            row()
                .w_full()
                .items_center()
                .px(if compact { 2. } else { 9. })
                .py(crate::ui::controls::BAR_INSET)
                .child(trigger)
                .children((!compact).then(|| super::options_button(s, touch))),
        )
        .children((hidden > 0).then(|| {
            let name = format!("Show all spaces. Agents needing attention elsewhere: {hidden}");
            chrome_button("space-filter-attention", "", false, |s, tx| {
                tx.instant();
                s.command.space_filter.clear();
                tx.focus_when_shown(FILTER, tx.by_keys());
            })
            .w_full()
            .h(touch_target(touch, 26.))
            .gap(5.)
            .label(&name)
            .help(name)
            .child(count_badge("outside-count", hidden))
            .child(
                label(if compact {
                    "Outside"
                } else if hidden == 1 {
                    "Needs you elsewhere"
                } else {
                    "Need you elsewhere"
                })
                .min_w(0.)
                .truncate()
                .color(color(theme::WORKING)),
            )
        }))
}

pub(super) fn picker(s: &State, touch: bool) -> El {
    let catalog = Catalog::new(s);
    let height = touch_target(touch, 30.);
    let all = s.command.space_filter.is_empty();
    let narrow = s.compact_layout && s.command.sidebar_width < 240.;
    let mut list = col().w_full().gap(2.);
    for (space, tabs) in &catalog.spaces {
        let id = &space.session_id;
        let checked = s.command.space_filter.contains(id);
        let count = tabs.iter().filter(|tab| tab.group.is_some()).count();
        let needs = tabs
            .iter()
            .filter(|tab| tab.group == Some(Group::NeedsYou) || tab.questions.oldest.is_some())
            .count();
        let server = crate::servers::multiple(s)
            .then(|| crate::servers::name(s, server_of(id)))
            .flatten();
        let name = task_row::with_server(&space.label, server);
        let default = CommandView::default_space(s, id);
        let suffix = if default { ", default space" } else { "" };
        let title = format!("{name}{suffix}, {count} agents, {needs} need attention");
        let session = id.clone();
        let item = menu_item(&format!("space/{id}"), "", checked, move |s, tx| {
            tx.instant();
            s.command.toggle_space(&session);
        })
        .label(&title)
        .help(&title)
        .checked(checked)
        .h(height)
        .gap(if narrow { 3. } else { 6. })
        .child(label(if checked { "✓" } else { "" }).w(14.))
        .child(mark(s, space))
        .child(
            text(&space.label)
                .font(font(13., 450.))
                .color(color(theme::TEXT))
                .grow(1.)
                .min_w(0.)
                .truncate(),
        )
        .children(default.then(|| text("Default").font(font(10.5, 500.)).color(color(theme::MUTED))))
        .children(server.map(|name| task_row::server_badge(s, name, true)))
        .children((needs > 0).then(|| label("◆").color(color(Group::NeedsYou.tone()))))
        .child(count_badge(format!("space-total/{id}"), count));
        list = list.child(
            row()
                .key(format!("space-choice/{id}"))
                .w_full()
                .items_center()
                .child(super::bind_space(item, s, id).w(0.).min_w(0.).grow(1.))
                .child(super::space_order::more(s, id, height).label(format!("Actions for {name}"))),
        );
    }
    anchored_menu("space-picker", "Filter by space", FILTER)
        .anchored(FILTER, Side::Bottom, Align::Start, 4.)
        .modal_tx(true, close_menu)
        .w(272.)
        .max_w(if s.compact_layout {
            (s.command.sidebar_width - 12.).clamp(140., 272.)
        } else {
            272.
        })
        .max_h((s.command.sidebar_height - height - 20.).clamp(3. * height + 16., 440.))
        .child(
            menu_item(ALL, "", all, |s, tx| {
                tx.instant();
                s.command.space_filter.clear();
                close_menu(s, tx);
            })
            .h(height)
            .checked(all)
            .label("All spaces")
            .gap(6.)
            .child(label(if all { "✓" } else { "" }).w(14.))
            .child(label("All spaces").color(color(theme::TEXT))),
        )
        .child(divider())
        .child(
            list.key("space-filter-list")
                .min_h(0.)
                .shrink()
                .scroll(ScrollSpec::default())
                .scroll_edge_fade(6.),
        )
        .child(divider())
        .child(
            row()
                .w_full()
                .items_center()
                .child(with_availability(
                    chrome_button("space-create", "+ New space…", false, |s, tx| {
                        rename::new_space(s, None, tx)
                    })
                    .h(height),
                    matches!(s.snapshot.connection, collie::worker::Connection::Online(_)),
                ))
                .child(el().grow(1.))
                .child(chrome_button("space-filter-done", "Done", false, close_menu).h(height)),
        )
}

pub(in crate::command_ui) fn layout(
    sidebar: El,
    s: &State,
    catalog: &Catalog<'_>,
    agents: El,
    width: f32,
    touch: bool,
    compact: bool,
) -> El {
    let open = s.command.preferences.terminals_open;
    let mut shells = col().w_full().gap(2.);
    let mut count = 0;
    let layout = task_row::Layout::new(s, catalog, width, touch);
    for (space, tabs) in &catalog.spaces {
        if !tabs::includes_shells(s, &space.session_id) {
            continue;
        }
        for tab in tabs::plain_tabs(s, space, tabs) {
            count += 1;
            if !open {
                continue;
            }
            let card = task_row::view(
                s,
                tab.target,
                None,
                None,
                tab.title,
                false,
                layout,
            )
            .key(format!("block/{}", tab.anchor))
            .pl(5.);
            shells = shells.child(tab.sidebar_actions(card, s, space));
        }
    }
    let h = touch_target(touch, super::HEADER);
    let row_height = touch_target(touch, super::SHELL_ROW);
    let mut terminals = col()
        .key("command-spaces-pane")
        .w_full()
        .min_h(h)
        .shrink()
        .child(
            row()
                .w_full()
                .h(h)
                .px(if compact { 0. } else { 9. })
                .fill(color(theme::CHROME))
                .items_center()
                .child(super::disclosure(
                    s,
                    super::Section::Terminals,
                    count,
                    compact,
                    touch,
                )),
        );
    if open {
        if count == 0 {
            shells = shells.child(label("No terminals").truncate());
        }
        let wanted = count.max(1) as f32 * (row_height + 2.) + 12.;
        let available = (s.command.sidebar_height * 0.32 - h).max(row_height + 6.);
        terminals = terminals.h(h + wanted.min(available)).child(super::scroll(
            SPACES,
            super::window_rows(shells, "command-space-rows", count, row_height),
        ));
    } else {
        terminals = terminals.h(h);
    }
    sidebar
        .child(header(s, catalog, touch, compact))
        .child(agents)
        .children(
            s.command
                .preferences
                .agents_collapsed
                .then(|| el().grow(1.)),
        )
        .child(divider().key("command-agents-divider"))
        .child(terminals)
}
