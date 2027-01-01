use super::*;
use crate::ui::ActionAvailability;
fn show_scope(t: &Trails) -> bool {
    t.feeds.len() > 1 || t.scope == Scope::All
}

fn filters(s: &State, touch: bool) -> El {
    let t = &s.trails;
    let mut body = col().w_full().gap(5.).px(9.).py(6.);
    let h = if touch { 44. } else { 30. };
    let mut hosts = controls::segmented_group("Search host")
        .flex_wrap()
        .w_full();
    for host in std::iter::once(None).chain(t.feeds.keys().cloned().map(Some)) {
        let scope = host.clone().map(Scope::Host).unwrap_or(Scope::All);
        let choice = controls::segment(
            "trail-search-hosts",
            &format!("trail-host-{host:?}"),
            if host.is_none() { "All hosts" } else { "" },
            t.scope == scope,
            touch,
            move |s, _| {
                if s.trails.scope == scope {
                    return;
                }
                s.hide_report();
                s.trails.scope = scope.clone();
                s.trails.search();
                s.trails.history.clear();
                s.trails.load(Location::default());
            },
        )
        .h_fit()
        .min_h(h)
        .py(6.)
        .shrink();
        hosts =
            hosts.child(if let Some(id) = host {
                let name = crate::servers::name(s, &id).unwrap_or(&id);
                choice.label(format!("Search host {name}")).child(
                    crate::connection_ui::device_name(name, crate::servers::style(s, Some(&id))),
                )
            } else {
                choice.label("Search across all hosts")
            });
    }
    if show_scope(t) || !t.scope.host().is_some_and(|id| t.feeds.contains_key(id)) {
        body = body.child(hosts).child(divider());
    }
    for (kind, items) in [
        (
            true,
            &["", "feature", "review", "epic", "research", "script"][..],
        ),
        (false, &["", "waiting", "active", "complete", "failed"][..]),
    ] {
        let group_id = if kind { "trail-kinds" } else { "trail-states" };
        let mut group = controls::segmented_group(if kind { "Run kind" } else { "Run state" })
            .flex_wrap()
            .w_full();
        for &item in items {
            let name = match item {
                "" if kind => "All kinds",
                "" => "All states",
                _ => labels::name(item),
            };
            let selected = (if kind { &t.kind } else { &t.state }) == item;
            group = group.child(
                controls::segment(
                    group_id,
                    &format!("trail-filter-{kind}-{item}"),
                    name,
                    selected,
                    touch,
                    move |s, _| {
                        let t = &mut s.trails;
                        if kind {
                            t.kind = item.into();
                        } else {
                            t.state = item.into();
                        }
                        t.search();
                    },
                )
                .h(h),
            );
        }
        body = body.child(group);
    }
    for (name, edit) in [("Repository", &t.repo), ("Profile", &t.profile)] {
        body = body
            .child(label(format!("{name} · exact match")).wrap())
            .child(
                form_field(edit)
                    .key(format!("trail-{name}"))
                    .label(name)
                    .h(if touch { 44. } else { 34. })
                    .placeholder(
                        if name == "Repository" {
                            "owner/repo"
                        } else {
                            "Profile name"
                        },
                        color(theme::MUTED),
                    )
                    .w_full()
                    .on_edit(move |s: &mut State| {
                        if name == "Repository" {
                            &mut s.trails.repo
                        } else {
                            &mut s.trails.profile
                        }
                    })
                    .on_input_change(debounce)
                    .on_submit(|s: &mut State, _| s.trails.search()),
            );
    }
    body
}
fn debounce(s: &mut State, tx: &mut Tx) {
    // Retire the old cursor and pending reply immediately. Only the next
    // host request waits for typing to settle.
    s.trails.search();
    let delay = Duration::from_millis(250);
    s.trails.search_at = Some(Instant::now() + delay);
    tx.wake_after(delay);
}
pub(super) fn run_key(host: &str, id: &str) -> String {
    format!("trail-run-{}", collie::server_id::qualify(host, id))
}

fn run_reference(host: &str, run: &Run) -> String {
    // Keep the JSON a single shell argument even if the ID contains an apostrophe.
    let request = json!({"id": run.id}).to_string().replace('\'', "'\\''");
    format!(
        "Collie trail {} on {}\ncollie workflow trails_inspect '{request}'",
        json!(run.title),
        json!(host),
    )
}

fn clear_query(s: &mut State, tx: &mut Tx) {
    s.trails.query = Default::default();
    s.trails.search();
    tx.scroll_to_instant("trail-list", 0., 0.);
}

fn navigate(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    use rune::Key;
    if event.mods != Default::default() {
        return false;
    }
    let Some(current) = tx.focused() else {
        return false;
    };
    let query = current == "trails-query";
    if query && event.key == Key::Escape && !s.trails.query.text.is_empty() {
        clear_query(s, tx);
        tx.focus_when_shown("trails-query", true);
        return true;
    }
    let copy = matches!(&event.key, Key::Text(key) if key == "y");
    if query && event.key != Key::Down
        || !(copy || matches!(event.key, Key::Up | Key::Down | Key::Home | Key::End))
    {
        return false;
    }
    let rows = s.trails.sorted();
    if rows.is_empty() {
        return false;
    }
    let next = if query {
        0
    } else {
        let Some(i) = rows
            .iter()
            .position(|(host, r)| run_key(host, &r.id) == current)
        else {
            return false;
        };
        if copy {
            let (host, run) = rows[i];
            let reference = crate::command_ui::references::url(
                s,
                host,
                collie_protocol::reference::Entity::Trail(&run.id, None),
            )
            .unwrap_or_else(|| run_reference(crate::servers::name(s, host).unwrap_or(host), run));
            crate::command_ui::navigation::copy_with_feedback(
                s,
                reference,
                "Copied trail",
                "Trail reference copied",
                tx,
            );
            return true;
        }
        match event.key {
            Key::Home => 0,
            Key::End => rows.len() - 1,
            Key::Down => (i + 1).min(rows.len() - 1),
            Key::Up if i == 0 => {
                tx.focus("trails-query", true);
                return true;
            }
            _ => i - 1,
        }
    };
    let (host, run) = rows[next];
    let key = run_key(host, &run.id);
    tx.focus_when_shown(&key, true);
    tx.scroll_into_view_in("trail-list", key);
    true
}

const LIST_INSET: f32 = 6.;
const TILE_INSET: f32 = 8.;

fn tile(s: &State, host: &str, r: &Run, compact: bool, fits: &mut impl FnMut(&str) -> bool) -> El {
    let a = Address {
        host: host.into(),
        id: r.id.clone(),
    };
    let selected = s.trails.location.address.as_ref() == Some(&a);
    let host_name = crate::servers::name(s, host).unwrap_or(host);
    let meta = labels::pair(labels::name(&r.kind), host_name);
    let now = crate::ui::unix_time();
    let time = if r.group() == 1 {
        (r.created > 0 && r.created <= now as i64).then(|| elapsed(now as i64 - r.created))
    } else {
        crate::ui::relative_age(r.updated.max(0) as u64, now)
    }
    .unwrap_or_default();
    let detail = status(
        &r.state,
        if let Some(outcome) = r.outcomes.first() {
            outcome
        } else if r.stage == r.title {
            ""
        } else {
            &r.stage
        },
    );
    let button = chrome_button(&run_key(host, &r.id), "", selected, move |s, tx| {
        s.hide_report();
        if s.trails.location.address.as_ref() != Some(&a) {
            s.trails.select(a.clone(), false);
        }
        s.trails.pane(Pane::Execution, tx);
    })
    .w_full()
    .px(TILE_INSET)
    .on_key(navigate)
    .hover(color(theme::option_hover(selected)))
    .label(format!("{} {detail} {meta} {time}", r.title))
    .children(selected.then(crate::ui::selection_edge));
    let button = if selected {
        button.current(rune::Current::True)
    } else {
        button
    };
    let emphasis = if selected {
        labels::Emphasis::Selected
    } else {
        labels::Emphasis::Normal
    };
    if compact {
        return button.h(44.).child(
            col()
                .w_full()
                .child(heading(&run_name(r)).font(font(14., 600.)))
                .child(
                    labels::status_label(
                        &r.state,
                        &labels::pair(labels::name(&r.state), host_name),
                        emphasis,
                    )
                    .truncate(),
                ),
        );
    }
    let secondary = color(theme::secondary_text(selected));
    let top = row()
        .w_full()
        .items_start()
        .gap(6.)
        .child(
            text(run_name(r))
                .font(font(14., 600.))
                .color(color(theme::TEXT))
                .grow(1.)
                .min_w(0.)
                .wrap_anywhere()
                .max_lines(2)
                .help_when_truncated(&r.title),
        )
        .children((!time.is_empty()).then(|| label(time).color(secondary).pt(1.)));
    // Break at a semantic boundary before wrapping the host itself.
    let line = labels::pair(&detail, &meta);
    let together = fits(&line);
    let details = labels::status_label(
        &r.state,
        if together { &line } else { &detail },
        if selected {
            labels::Emphasis::Selected
        } else {
            labels::Emphasis::Routine
        },
    )
    .wrap_anywhere();
    let lines = col()
        .w_full()
        .gap(3.)
        .child(top)
        .child(details)
        .children((!together).then(|| label(meta).color(secondary).wrap_anywhere()));
    button.h_fit().min_h(54.).py(7.).child(lines)
}

fn toggle_filters(s: &mut State, tx: &mut Tx) {
    s.trails.filters = !s.trails.filters;
    tx.scroll_to_instant("trail-list", 0., 0.);
}

fn clear_filters(s: &mut State, tx: &mut Tx) {
    let t = &mut s.trails;
    t.clear_filters();
    tx.scroll_to_instant("trail-list", 0., 0.);
}

pub(super) fn view(s: &State, touch: bool, editing: bool, width: f32) -> El {
    let t = &s.trails;
    let pane_height = t.runs_height;
    let compact = pane_height > 0. && pane_height < if editing { 230. } else { 288. };
    let done = editing && pane_height < 144.;
    let dense = compact && !editing;
    // Reserve a complete 44pt row below the controls even at phone zoom.
    let pin = !editing && pane_height >= 186.;
    let toolbar = || if dense { bar().py(1.) } else { bar() };
    let aligned = t.layout.get() != Layout::Single && !compact;
    let search = if aligned {
        bar().h(secondary_height(touch)).py(4.)
    } else {
        bar().py(if dense {
            1.
        } else if compact {
            4.
        } else {
            6.
        })
    };
    let saved = t.list.offset();
    let mut content = scroll("trail-list")
        .on_mount(move |_: &mut State, tx| {
            if saved > 0. {
                tx.scroll_to_instant("trail-list", 0., saved);
            }
        })
        .focusable(true)
        .label("Runs")
        .scroll_anchor()
        .on_scroll_offset(t.list.observe())
        .gap(3.)
        .px(LIST_INSET)
        .py(if compact { 1. } else { 4. })
        .on_layout_tx(|_: &mut State, _, tx| {
            if let Some(field @ ("trail-Repository" | "trail-Profile")) = tx.focused() {
                tx.scroll_into_view_in("trail-list", field.to_owned());
            } else {
                tx.live_only();
            }
        });
    let height = if touch { 44. } else { 32. };
    let rows = t.sorted();
    let mut applied = Vec::new();
    for value in [&t.kind, &t.state] {
        if !value.is_empty() {
            applied.push(labels::name(value).to_string());
        }
    }
    for (key, value) in [("Repository", &t.repo.text), ("Profile", &t.profile.text)] {
        if !value.trim().is_empty() {
            applied.push(format!("{key} · {}", value.trim()));
        }
    }
    let has_filters = !applied.is_empty();
    let filtered = has_filters || !t.query.text.trim().is_empty();
    if t.filters {
        content = content.child(filters(s, touch).key("trail-filter-panel"));
    }
    let included = || {
        t.feeds
            .iter()
            .filter(|(host, _)| t.scope.includes(host))
            .map(|(_, f)| f)
    };
    for (host, feed) in &t.feeds {
        if !feed.changed || !t.scope.includes(host) {
            continue;
        }
        let name = crate::servers::name(s, host).unwrap_or(host);
        let stream = feed.stream.clone();
        let id = host.clone();
        content = content.child(
            col()
                .key(format!("trail-changed-{host}"))
                .w_full()
                .padding(8.)
                .gap(8.)
                .child(controls::Feedback::Warning.row(&format!("History changed on {name}.")))
                .children(filtered.then(|| label("Your search is paused for this host.").wrap()))
                .child(row().child(controls::secondary_button(
                    &format!("trail-resume-search-{host}"),
                    if filtered {
                        "Search this history"
                    } else {
                        "Show runs"
                    },
                    touch,
                    move |s, tx| {
                        if let Some(worker) = &s.server_worker {
                            s.trails.resume_search(worker, &id, stream.as_deref());
                            tx.focus("trail-list", tx.by_keys());
                            tx.scroll_to_instant("trail-list", 0., 0.);
                        }
                    },
                ))),
        );
    }
    if let Some(host) = t.scope.host()
        && !t.feeds.contains_key(host)
    {
        content = content.child(
            feedback::unavailable(s, host, "runs", touch)
                .key("trail-offline")
                .padding(8.),
        );
    } else if rows.is_empty() && !included().any(|f| f.changed || f.read.error.is_some()) {
        let loading = t.search_at.is_some() || included().any(|f| f.read.initial_load());
        let message = if t.feeds.is_empty() {
            "No workflow host connected"
        } else if loading && filtered {
            "Searching…"
        } else if loading {
            "Loading runs…"
        } else if included().any(|f| f.older.is_some() || !f.pages.is_empty()) {
            "No matching runs on this page"
        } else if filtered {
            "No matching runs"
        } else {
            "No runs yet. Choose New trail to start a workflow."
        };
        let tone = if loading {
            controls::Feedback::Loading
        } else {
            controls::Feedback::Empty
        };
        content = content.child(
            tone.row(message)
                .key(if loading {
                    "trail-searching"
                } else {
                    "trail-empty"
                })
                .px(8.)
                .py(6.),
        );
    }
    if !t.filters && (!compact || rows.is_empty()) && (show_scope(t) || has_filters) {
        let host = t
            .scope
            .host()
            .map(|id| crate::servers::name(s, id).unwrap_or(id))
            .unwrap_or("All hosts");
        applied.push(host.to_owned());
        let summary = applied.join(" · ");
        content = content.child(
            row()
                .key("trail-scope-row")
                .items_center()
                .w_full()
                .gap(4.)
                .child(
                    chrome_button("trail-scope", "", false, toggle_filters)
                        .h(height)
                        .min_w(0.)
                        .grow(1.)
                        .justify_start()
                        .gap(5.)
                        .children(t.scope.host().map(|id| {
                            crate::connection_ui::device_icon(crate::servers::style(s, Some(id)))
                        }))
                        .label(format!("Filter runs · {summary}"))
                        .help(&summary)
                        .child(label(&summary).min_w(0.).truncate()),
                )
                .children(has_filters.then(|| {
                    controls::icon_button(
                        "trail-clear-filters",
                        "Clear filters",
                        ActionIcon::Close,
                        touch,
                        clear_filters,
                    )
                })),
        );
    } else if t.filters && has_filters {
        content = content.child(
            chrome_button("trail-clear-filters", "Clear filters", false, clear_filters).h(height),
        );
    }
    for (host, feed) in &t.feeds {
        if t.scope.includes(host)
            && let Some(e) = &feed.read.error
        {
            let name = crate::servers::name(s, host).unwrap_or(host);
            content =
                content.child(error(&format!("{name} · {e}")).key(format!("trail-error-{host}")));
        }
    }
    // Most runs on a page share a handful of status, kind and host labels.
    // Scope measurements to this render so zoom and resizing need no invalidation.
    let mut widths = std::collections::BTreeMap::new();
    let available = width - 2. * (LIST_INSET + TILE_INSET);
    let mut fits = |line: &str| {
        if let Some(&fits) = widths.get(line) {
            return fits;
        }
        let fits =
            rune::text::measure(line, &[], crate::ui::type_scale::control(), None).0 <= available;
        widths.insert(line.to_owned(), fits);
        fits
    };
    let mut previous = None;
    for (host, r) in &rows {
        let chain = t.ancestors(host, r);
        let group = chain.last().unwrap().group();
        if !compact && previous != Some(group) {
            let count = rows
                .iter()
                .filter(|(h, r)| {
                    r.group() == group && t.ancestors(h, r).last().unwrap().group() == group
                })
                .count();
            content = content.child(
                bar()
                    .key(format!("trail-group-{group}"))
                    .child(heading(["Needs you", "Running", "Recent"][group]).grow(1.))
                    .child(label(count.to_string())),
            );
            previous = Some(group);
        }
        let siblings = &t.feeds[*host].runs;
        let mut item = row()
            .key(format!("trail-entry-{}", run_key(host, &r.id)))
            .w_full()
            .items_center();
        for _ in 1..chain.len().min(4) {
            item = item.child(el().w(2.).h(42.).mx(7.).fill(color(theme::BORDER)));
        }
        item = item.child(tile(s, host, r, compact, &mut fits).w(0.).grow(1.));
        if !r.outcomes.is_empty() {
            let address = Address {
                host: host.to_string(),
                id: r.id.clone(),
            };
            item = item.child(controls::icon_button(
                &format!("trail-outcome-{host}-{}", r.id),
                &format!("Inspect outcome · {}", r.outcomes.join(" · ")),
                ActionIcon::Document,
                touch,
                move |s, tx| {
                    s.hide_report();
                    if s.trails.location.address.as_ref() != Some(&address) {
                        s.trails.select(address.clone(), false);
                    }
                    graph::now::open_step(&mut s.trails, "report", tx);
                },
            ));
        }
        if let Some(first) = r.waiting_children.first() {
            let target = Address {
                host: host.to_string(),
                id: first.clone(),
            };
            item = item.child(controls::icon_button(
                &format!("trail-waiting-{host}-{}", r.id),
                "Open a child Trail awaiting a decision",
                ActionIcon::Person,
                touch,
                move |s, tx| {
                    s.trails.select(target.clone(), true);
                    s.trails.pane(Pane::Execution, tx);
                },
            ));
        }
        let completed = siblings
            .iter()
            .filter(|child| {
                child.parent == r.id && child.state == "complete" && !child.needs_review
            })
            .count();
        if completed > 0 && !t.flat() {
            let key = (host.to_string(), r.id.clone());
            let open = t.expanded_runs.contains(&key);
            item = item.child(
                controls::icon_button(
                    &format!("trail-children-{host}-{}", r.id),
                    &format!(
                        "{} {completed} completed children",
                        if open { "Hide" } else { "Show" }
                    ),
                    if open {
                        ActionIcon::Compress
                    } else {
                        ActionIcon::NextPage
                    },
                    touch,
                    move |s, _| {
                        if !s.trails.expanded_runs.remove(&key) {
                            s.trails.expanded_runs.insert(key.clone());
                        }
                    },
                )
                .expanded(open),
            );
        }
        content = content.child(item);
    }
    let mut pinned = None;
    for (host, feed) in &t.feeds {
        if !t.scope.includes(host) || feed.pages.is_empty() && feed.older.is_none() {
            continue;
        }
        let name = crate::servers::name(s, host).unwrap_or(host);
        let page = format!("Page {}", feed.pages.len() + 1);
        let mut pager = toolbar().key(format!("trail-pager-{host}")).child(
            label(if show_scope(t) {
                format!("{name} · {page}")
            } else {
                page
            })
            .truncate()
            .min_w(0.)
            .grow(1.),
        );
        for (next, title, icon, available) in [
            (
                false,
                "Newer runs",
                ActionIcon::PreviousPage,
                !feed.pages.is_empty(),
            ),
            (
                true,
                "Older runs",
                ActionIcon::NextPage,
                feed.older.is_some(),
            ),
        ] {
            let host = host.clone();
            pager = pager.child(
                controls::icon_button(
                    &format!("trail-page-{host}-{next}"),
                    title,
                    icon,
                    touch,
                    move |s, tx| {
                        if let Some(f) = s.trails.feeds.get_mut(&host)
                            && f.page(next, tx.by_keys())
                        {
                            tx.focus("trail-list", tx.by_keys());
                            tx.scroll_to_instant("trail-list", 0., 0.);
                        }
                    },
                )
                .disable_action_if(!available),
            );
        }
        if pin && t.scope != Scope::All {
            pinned = Some(pager);
        } else {
            content = content.child(pager);
        }
    }
    let available = super::launch_hosts(s).next().is_some();
    let filter = t.filters || t.scope == Scope::All || has_filters;
    let clear = (!t.query.text.is_empty())
        .then(|| controls::clear_search("trails-clear", "trails-query", touch, clear_query));
    col()
        .key("trail-list-pane")
        .on_focus_within_change(track_focus(Pane::Runs))
        .on_layout_tx(|s: &mut State, rect, tx| {
            let height = rect[3].floor();
            if height == s.trails.runs_height {
                tx.live_only();
            } else {
                s.trails.runs_height = height;
            }
        })
        .min_h(0.)
        .h_full()
        .children((!editing).then(|| {
            (if aligned {
                pane_header(touch)
            } else {
                toolbar()
            })
            .child(heading("Runs").grow(1.))
            .child(controls::icon_button(
                "trail-refresh",
                "Refresh runs",
                ActionIcon::Refresh,
                touch,
                |s, _| s.trails.refresh(),
            ))
            .child(
                primary_button("trail-new", "New trail", crate::workflows_ui::create)
                    .h(height)
                    .disable_action_if(!available),
            )
        }))
        .children(aligned.then(|| divider().key("trail-runs-rule")))
        .child(
            search
                .px(if done { 4. } else { 10. })
                .children(done.then(|| {
                    controls::icon_button(
                        "trail-end-search",
                        "Done editing",
                        ActionIcon::Back,
                        touch,
                        |_, tx| tx.blur(),
                    )
                }))
                .child(controls::search_field(
                    form_field(&t.query)
                        .key("trails-query")
                        .role("searchbox")
                        .controls("trail-list")
                        .on_input_key(navigate)
                        .label("Search runs")
                        .min_w(0.)
                        .grow(1.)
                        .placeholder("Search runs", color(theme::MUTED))
                        .on_edit(|s: &mut State| &mut s.trails.query)
                        .on_input_change(|s, tx| {
                            tx.scroll_to_instant("trail-list", 0., 0.);
                            debounce(s, tx);
                        })
                        .on_submit(|s: &mut State, _| s.trails.search()),
                    clear,
                    height,
                    touch,
                ))
                .child(
                    controls::icon_button(
                        "trail-filters",
                        "Filter runs",
                        ActionIcon::Filter,
                        touch,
                        toggle_filters,
                    )
                    .expanded(t.filters)
                    .fill(color(if filter {
                        theme::SELECTED
                    } else {
                        theme::PANEL
                    })),
                ),
        )
        .child(divider().key("trail-search-rule"))
        .child(content)
        .children(pinned.map(|pager| {
            col()
                .key("trail-page-footer")
                .w_full()
                .child(divider())
                .child(pager)
        }))
}

#[cfg(feature = "desktop")]
pub(crate) fn verify_history_anchor(rt: &mut rune::Runtime<State>) -> anyhow::Result<()> {
    use crate::proof::{step, visible_controls};
    let anchor = "trail-run-history-119";
    rt.update(|_, tx| tx.scroll_center_in_instant("trail-list", anchor));
    for _ in 0..16 {
        step(rt);
    }
    visible_controls(rt, &[anchor])?;
    let before = rt.presented(anchor).unwrap().0[1];
    // Simulate a new waiting run on the same page, including its group heading.
    rt.update(|s, _| {
        s.trails.feeds.get_mut("").unwrap().runs.push(Run {
            id: "arrival".into(),
            state: "waiting".into(),
            title: "New run".into(),
            ..Default::default()
        })
    });
    for _ in 0..12 {
        step(rt);
    }
    let after = rt.presented(anchor).unwrap().0[1];
    anyhow::ensure!(
        (before - after).abs() < 1.,
        "Incoming run moved the reader from {before} to {after}"
    );
    rt.update(|_, tx| tx.scroll_to_instant("trail-list", 0., 0.));
    step(rt);
    visible_controls(rt, &["trail-run-arrival"])?;
    rt.update(|s, _| {
        s.trails
            .feeds
            .get_mut("")
            .unwrap()
            .runs
            .retain(|r| r.id != "arrival")
    });
    step(rt);
    Ok(())
}
