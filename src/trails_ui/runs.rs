use super::*;
fn filters(s: &State, touch: bool) -> El {
    let t = &s.trails;
    let mut body = col().w_full().gap(5.).px(9.).py(6.);
    let h = if touch { 44. } else { 30. };
    let mut hosts = row().flex_wrap().gap(4.);
    for host in std::iter::once(None).chain(t.feeds.keys().cloned().map(Some)) {
        let title = host
            .as_ref()
            .map(|id| crate::servers::name(s, id).unwrap_or(id))
            .unwrap_or("All hosts");
        hosts = hosts.child(
            chrome_button(&format!("trail-host-{host:?}"), title, t.host == host, {
                let host = host.clone();
                move |s, _| {
                    s.trails.host = host.clone();
                    s.trails.search();
                    s.trails.history.clear();
                    s.trails.load(Location::default());
                }
            })
            .h(h),
        );
    }
    body = body.child(hosts);
    for (kind, items) in [
        (true, ["", "feature", "review", "epic", "script"]),
        (false, ["", "waiting", "active", "complete", "failed"]),
    ] {
        let mut group = row().flex_wrap().gap(4.);
        for item in items {
            let name = match item {
                "" if kind => "All kinds",
                "" => "All states",
                _ => item,
            };
            group = group.child(
                chrome_button(
                    &format!("trail-filter-{kind}-{item}"),
                    name,
                    (if kind { &t.kind } else { &t.state }) == item,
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
        body = body.child(
            form_field(edit)
                .key(format!("trail-{name}"))
                .label(name)
                .placeholder(name, color(theme::MUTED))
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
    let delay = Duration::from_millis(250);
    s.trails.search_at = Some(Instant::now() + delay);
    tx.wake_after(delay);
}
fn tile(s: &State, host: &str, r: &Run) -> El {
    let a = Address {
        host: host.into(),
        id: r.id.clone(),
    };
    let selected = s.trails.location.address.as_ref() == Some(&a);
    let host_name = crate::servers::name(s, host).unwrap_or(host);
    let mut meta = format!("{} · {host_name}", r.kind);
    if r.created > 0 && (r.group() == 1 || r.updated > r.created) {
        let end = if r.group() == 1 {
            crate::ui::unix_time() as i64
        } else {
            r.updated
        };
        if end >= r.created {
            meta.push_str(&format!(" · {}", elapsed(end - r.created)));
        }
    }
    let detail = if r.stage.is_empty() {
        r.state.clone()
    } else {
        format!("{} · {}", r.state, r.stage)
    };
    chrome_button(
        &format!("trail-run-{}", collie::server_id::qualify(host, &r.id)),
        "",
        selected,
        move |s, tx| {
            s.trails.select(a.clone(), false);
            s.trails.pane(Pane::Execution, tx);
        },
    )
    .w_full()
    .h(78.)
    .label(format!("{} {detail} {meta}", r.title))
    .child(
        col()
            .w_full()
            .gap(3.)
            .child(label(meta).truncate())
            .child(heading(&r.title))
            .child(
                label(&detail)
                    .color(color(ink(&r.state)))
                    .truncate()
                    .help_when_truncated(&detail),
            ),
    )
}
pub(super) fn view(s: &State, touch: bool) -> El {
    let t = &s.trails;
    let mut content = scroll("trail-list")
        .on_scroll_offset(t.list.observe())
        .gap(3.)
        .px(6.)
        .py(4.);
    if t.filters {
        content = content.child(filters(s, touch));
    }
    let rows = t.sorted();
    let mut previous = None;
    for (host, r) in &rows {
        let group = r.group();
        if previous != Some(group) {
            let count = rows.iter().filter(|(_, r)| r.group() == group).count();
            content = content.child(bar().key(format!("trail-group-{group}")).child(heading(
                &format!("{}  {count}", ["Needs you", "Running", "Recent"][group]),
            )));
            previous = Some(group);
        }
        content = content.child(tile(s, host, r));
    }
    if let Some(host) = &t.host
        && !t.feeds.contains_key(host)
    {
        content = content.child(error(
            "Selected host unavailable. Choose a connected host in Filters.",
        ));
    } else if rows.is_empty() {
        content = content.child(
            label(if t.feeds.is_empty() {
                "No workflow host connected"
            } else if t.feeds.values().any(|f| f.read.loading()) {
                "Loading runs…"
            } else {
                "No matching runs"
            })
            .wrap(),
        );
    }
    for (host, feed) in &t.feeds {
        if t.host.as_ref().is_some_and(|h| h != host) {
            continue;
        }
        let name = crate::servers::name(s, host).unwrap_or(host);
        if let Some(e) = &feed.read.error {
            content = content.child(error(&format!("{name} · {e}")));
        }
        if !feed.pages.is_empty() || feed.older.is_some() {
            let mut pager = bar().child(label(name).truncate().min_w(0.).grow(1.));
            for (next, title, icon) in [
                (false, "Newer runs", ActionIcon::PreviousPage),
                (true, "Older runs", ActionIcon::NextPage),
            ] {
                if if next {
                    feed.older.is_some()
                } else {
                    !feed.pages.is_empty()
                } {
                    let host = host.clone();
                    pager = pager.child(controls::icon_button(
                        &format!("trail-page-{host}-{next}"),
                        title,
                        icon,
                        touch,
                        move |s, tx| {
                            if let Some(f) = s.trails.feeds.get_mut(&host) {
                                if next {
                                    f.pages.extend(f.older);
                                } else {
                                    f.pages.pop();
                                }
                                f.read = Default::default();
                                tx.scroll_to_instant("trail-list", 0., 0.);
                            }
                        },
                    ));
                }
            }
            content = content.child(pager);
        }
    }
    let host = t
        .host
        .as_deref()
        .or_else(|| t.location.address.as_ref().map(|a| a.host.as_str()))
        .or_else(|| {
            s.hq_worker
                .as_ref()
                .map(|w| w.primary_server())
                .filter(|host| t.feeds.contains_key(*host))
        })
        .or_else(|| t.feeds.keys().next().map(String::as_str))
        .unwrap_or_default()
        .to_owned();
    let filter = t.filters
        || t.host.is_some() && t.feeds.len() > 1
        || !t.kind.is_empty()
        || !t.state.is_empty()
        || !t.repo.text.is_empty()
        || !t.profile.text.is_empty();
    col()
        .key("trail-list-pane")
        .min_h(0.)
        .h_full()
        .child(
            bar()
                .child(heading("Runs").grow(1.))
                .child(controls::icon_button(
                    "trail-refresh",
                    "Refresh runs",
                    ActionIcon::Refresh,
                    touch,
                    |s, _| s.trails.refresh(),
                ))
                .child(
                    primary_button("trail-new", "New trail", move |s, tx| {
                        crate::workflows_ui::create(s, tx, &host)
                    })
                    .h(if touch { 44. } else { 32. }),
                ),
        )
        .child(
            bar()
                .child(
                    form_field(&t.query)
                        .key("trails-query")
                        .label("Search runs")
                        .min_w(0.)
                        .grow(1.)
                        .placeholder("Search runs", color(theme::MUTED))
                        .on_edit(|s: &mut State| &mut s.trails.query)
                        .on_input_change(debounce)
                        .on_submit(|s: &mut State, _| s.trails.search()),
                )
                .child(
                    controls::icon_button(
                        "trail-filters",
                        "Filter runs",
                        ActionIcon::Wrench,
                        touch,
                        |s, _| s.trails.filters = !s.trails.filters,
                    )
                    .fill(color(if filter {
                        theme::SELECTED
                    } else {
                        theme::PANEL
                    })),
                ),
        )
        .child(divider())
        .child(content)
}
