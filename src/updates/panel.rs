//! Presentation and confirmation of the exact releases selected by discovery.
use super::{
    Plan, Release, Updates, begin, catalog, check, device, eligible, host, plan, retry, target,
};
use crate::{
    State, servers, theme,
    ui::{
        ActionAvailability, chrome_button, color, controls, divider, font, label, primary_button,
    },
    worker::Connection,
};
use rune::{El, Tx, col, row};

fn date(at: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp(at as i64)
        .map(|d| format!("{} UTC", d.date()))
        .unwrap_or_else(|_| "Unknown date".into())
}

fn line(text: impl Into<String>) -> El {
    label(text).w_full().wrap_anywhere()
}

fn heading(title: impl Into<String>) -> El {
    line(title).font(font(14., 600.)).color(color(theme::TEXT))
}

fn details(
    mut body: El,
    u: &Updates,
    key: String,
    title: &str,
    height: f32,
    text: impl FnOnce() -> String,
) -> El {
    let open = u.expanded.as_ref() == Some(&key);
    let toggle = key.clone();
    body = body.child(controls::settings_disclosure(
        &key,
        title,
        open,
        height,
        move |s, _| {
            s.updates.expanded = (!open).then(|| toggle.clone());
        },
    ));
    if open {
        body = body.child(
            col()
                .key(format!("{key}/content"))
                .w_full()
                .px(5.)
                .child(line(text())),
        );
    }
    body
}

fn notes(body: El, u: &Updates, key: String, r: &Release, h: f32) -> El {
    if r.notes.is_empty() {
        return body;
    }
    details(body, u, key, "Release notes", h, || {
        format!("{}\n{}", r.tag, r.notes)
    })
}

fn review(s: &mut State, plans: Vec<Plan>, tx: &mut Tx) {
    let cancel = if plans.len() > 1 {
        "updates-all-cancel"
    } else {
        "updates-cancel"
    };
    s.updates.review = plans;
    tx.scroll_to_instant("updates-scroll", 0., 0.);
    tx.focus_when_shown(cancel, tx.by_keys());
}

pub(crate) fn cancel_review(s: &mut State, tx: &mut Tx) -> bool {
    let Some(first) = s.updates.review.first() else {
        return false;
    };
    let key = if s.updates.review.len() > 1 {
        "updates-all".into()
    } else if first.expected.is_none() {
        format!("updates-rollback/{}", first.id)
    } else {
        format!("updates-install/{}", first.id)
    };
    s.updates.review.clear();
    tx.focus_when_shown(&key, tx.by_keys());
    tx.scroll_into_view_in("updates-scroll", &key);
    true
}

fn rollback_version(st: &host::Status) -> Option<&str> {
    // History is only a hint. Never infer a destination from an interrupted
    // install or a restore. The host still validates the exact journal token.
    let last = st.history.first()?;
    (st.verified && !last.rollback && st.running.as_ref() == Some(&last.version))
        .then_some(last.previous.as_deref())
        .flatten()
}

fn confirmation(s: &State, h: f32) -> El {
    let u = &s.updates;
    let many = u.review.len() > 1;
    let restore = u.review[0].expected.is_none();
    let mut body = col().w_full().gap(10.).child(heading(if restore {
        "Restore Collie Server?"
    } else if many {
        "Update Collie servers?"
    } else {
        "Update Collie Server?"
    }));
    for p in &u.review {
        let from = p.request["current"].as_str().unwrap_or("Offline");
        let to = p
            .expected
            .as_deref()
            .or_else(|| {
                u.hosts
                    .get(&p.id)?
                    .1
                    .as_ref()
                    .ok()
                    .and_then(rollback_version)
            })
            .unwrap_or("Previous version");
        body = body.child(line(format!("{} · {from} → {to}", p.name)).color(color(theme::TEXT)));
    }
    if many {
        for host in servers::list(s)
            .into_iter()
            .filter(|h| !u.review.iter().any(|p| p.id == h.id))
        {
            let reason = if !host.enabled {
                "Disconnected"
            } else if !host.hq {
                "Terminal only"
            } else {
                match u.hosts.get(&host.id).map(|(_, r)| r) {
                    Some(Err(_)) => "Check failed",
                    None => "Not checked",
                    Some(Ok(st)) if st.busy => "Busy",
                    Some(Ok(st)) if st.running.is_none() => "Unavailable",
                    Some(Ok(st)) if u.server_release(st).is_some() => "Not in selection",
                    _ => "No eligible update",
                }
            };
            body = body.child(line(format!("Excluded · {} · {reason}", host.name)));
        }
    }
    let (confirm, cancel) = if many {
        ("updates-all-confirm", "updates-all-cancel")
    } else {
        ("updates-confirm", "updates-cancel")
    };
    let title = if many {
        format!("Update {} servers", u.review.len())
    } else if restore {
        "Restore server".into()
    } else {
        "Update server".into()
    };
    let impact = if many {
        "Collie restarts one server at a time and stops if a health check fails. Rex sessions stay open."
    } else {
        "Collie Server will restart. Rex sessions stay open."
    };
    body.child(divider())
        .child(line(impact))
        .child(
            primary_button(confirm, &title, |s, tx| {
                let plans = std::mem::take(&mut s.updates.review);
                begin(s, plans, tx)
            })
            .h(h),
        )
        .child(
            chrome_button(cancel, "Cancel", false, |s, tx| {
                cancel_review(s, tx);
            })
            .h(h),
        )
}

fn progress(mut body: El, u: &Updates) -> El {
    if !u.result.is_empty() {
        body = body.child(line(&u.result));
    }
    if !u.outcomes.is_empty() || u.active.is_some() {
        let done = u.outcomes.len();
        let total = done + u.queue.len() + usize::from(u.active.is_some());
        body = body.child(heading(if u.active.is_some() {
            format!("Server {} of {total}", done + 1)
        } else {
            "Last server operation".into()
        }));
        for (name, result) in &u.outcomes {
            body = body.child(line(format!("{name} · {result}")));
        }
        if let Some(p) = &u.active {
            let stage = u
                .hosts
                .get(&p.id)
                .and_then(|(_, r)| r.as_ref().ok())
                .map(|st| st.message.as_str())
                .filter(|m| !m.is_empty() && *m != "Starting update")
                .unwrap_or(if p.expected.is_none() {
                    "Restoring previous version…"
                } else {
                    "Starting update…"
                });
            body = body.child(controls::Feedback::Loading.row(&format!("{} · {stage}", p.name)));
            for next in &u.queue {
                body = body.child(line(format!("{} · Waiting", next.name)));
            }
        }
    }
    body
}

fn component(title: &str, version: &str, release: Option<&Release>, checked: bool) -> El {
    let newer = release.filter(|r| r.newer(version));
    let versions = newer.map_or_else(
        || version.to_owned(),
        |r| format!("{version} → {}", r.version()),
    );
    let mut group = col().min_w(0.).w_full().gap(4.);
    let current = release.is_some_and(|r| r.version() == version);
    group = group.child(version_row(title, &versions, false, false));
    if current {
        group = group.child(
            row()
                .items_center()
                .gap(5.)
                .child(controls::action_icon(
                    controls::ActionIcon::Check,
                    color(theme::DONE),
                ))
                .child(label("Up to date")),
        );
    } else if newer.is_none() {
        if let Some(r) = release {
            group = group.child(line(format!("Channel version · {}", r.version())));
        } else if checked {
            group = group.child(line("No compatible release"));
        }
    }
    group
}

fn device_section(mut body: El, s: &State, h: f32) -> El {
    let u = &s.updates;
    let release = u
        .releases
        .iter()
        .find(|r| !r.tag.starts_with("server-") && r.asset(target()).is_some());
    body = body
        .child(divider())
        .child(heading("This device"))
        .child(component(
            "Collie",
            crate::connection_ui::display_version(s),
            release,
            u.checked.is_some(),
        ));
    if let Some(r) = release {
        if r.newer(crate::CLIENT_VERSION) && !u.desktop_staged {
            let size = r.asset(target()).unwrap().bytes as f64 / 1_000_000.;
            let title = if r.tag.starts_with("android-") {
                format!("Download APK · {size:.1} MB")
            } else {
                format!("Update Collie · {size:.1} MB")
            };
            let release = r.clone();
            body = body.child(
                primary_button("update-device", &title, move |s, tx| {
                    device(s, &release, tx)
                })
                .h(h)
                .disable_action_if(u.operation.is_some()),
            );
        }
        body = notes(body, u, "updates-device-notes".into(), r, h);
    }
    let versions = s.command.client_versions();
    if !versions.is_empty() {
        body = details(
            body,
            u,
            "updates-device-history".into(),
            "Version history",
            h,
            || {
                let mut lines = vec!["First run of each version on this profile".to_string()];
                lines.extend(
                    versions
                        .iter()
                        .map(|(at, v)| format!("{} · {v}", date(*at))),
                );
                lines.join("\n")
            },
        );
    }
    body
}

fn version_row(name: &str, value: &str, quiet: bool, current: bool) -> El {
    let ink = color(if quiet { theme::MUTED } else { theme::TEXT });
    let mut r = row()
        .w_full()
        .items_center()
        .gap(6.)
        .child(label(name).color(ink).w(84.))
        .child(label(value).color(ink).min_w(0.).shrink().wrap_anywhere());
    if current {
        r = r
            .child(controls::action_icon(
                controls::ActionIcon::Check,
                color(theme::DONE),
            ))
            .role("status")
            .label(format!("{name} {value}, up to date"));
    }
    r
}

fn rex(s: &State, id: &str) -> El {
    let running = s
        .worker
        .as_ref()
        .and_then(|w| w.server_status(id))
        .and_then(|st| match st.connection {
            Connection::Online(v) => Some(v),
            _ => None,
        })
        .or_else(|| s.demo.then(|| "1.0.0".into()));
    let Some(v) = running else {
        return version_row("Rex", "Offline", true, false);
    };
    let value = match s.updates.rex.as_deref() {
        Some(latest) if latest == v => return version_row("Rex", &v, true, true),
        Some(latest)
            if catalog::numeric(&v)
                .zip(catalog::numeric(latest))
                .is_some_and(|(a, b)| a < b) =>
        {
            format!("{v} → {latest} · Manual\u{a0}update")
        }
        Some(latest) => format!("{v} · Stable {latest}"),
        None if s.updates.pending.is_some() => format!("{v} · Checking…"),
        None => format!("{v} · Latest unavailable"),
    };
    version_row("Rex", &value, true, false)
}

fn with_action(body: El, info: El, button: El, wide: bool) -> El {
    if wide {
        body.child(
            row()
                .key("updates-inline-action")
                .w_full()
                .min_h(40.)
                .items_center()
                .gap(10.)
                .child(info)
                .child(button.w(90.)),
        )
    } else {
        body.child(info).child(button)
    }
}

fn server_section(s: &State, host: servers::Server, h: f32, wide: bool) -> El {
    let u = &s.updates;
    let id = &host.id;
    let locked = u.operation.is_some();
    let mut body = col()
        .key(format!("updates-host/{id}"))
        .w_full()
        .gap(6.)
        .child(heading(&host.name));
    if !host.enabled {
        return body.child(line("Disconnected"));
    }
    let rex = rex(s, id).key(format!("updates-rex/{id}"));
    if !host.hq {
        return body.child(line("Terminal only")).child(rex);
    }
    if u.active.as_ref().is_some_and(|p| p.id == *id) {
        return body
            .child(line("Collie Server · In progress").key(format!("updates-active/{id}")))
            .child(rex);
    }
    let status = u
        .hosts
        .get(id)
        .filter(|(cfg, _)| servers::config(s, id).as_ref().ok() == Some(cfg))
        .map(|(_, r)| r);
    let st = match status {
        Some(Ok(st)) => st,
        None if u.pending.is_some() || u.retries.contains_key(id) => {
            return body.child(line("Checking Collie Server…")).child(rex);
        }
        failed => {
            let error = failed
                .and_then(|r| r.as_ref().err())
                .map(String::as_str)
                .unwrap_or("Check this server’s connection settings.");
            let key = id.clone();
            let info = col()
                .key(format!("updates-failure/{id}"))
                .min_w(0.)
                .grow(1.)
                .gap(5.)
                .child(controls::Feedback::Error.row("Couldn’t check Collie Server"))
                .child(rex);
            let button = chrome_button(
                &format!("updates-retry/{id}"),
                "Retry",
                false,
                move |s, tx| retry(s, &key, tx),
            )
            .label(format!("Retry Collie Server check on {}", host.name))
            .h(h)
            .disable_action_if(locked);
            body = with_action(body, info, button, wide);
            return details(body, u, format!("updates-error/{id}"), "Details", h, || {
                error.into()
            });
        }
    };
    let release = u
        .releases
        .iter()
        .find(|r| r.tag.starts_with("server-") && r.asset(&st.target).is_some());
    let summary = if let Some(v) = &st.running {
        component("Collie Server", v, release, u.checked.is_some())
    } else {
        line("Collie Server · Unavailable")
    };
    let info = col()
        .key(format!("updates-versions/{id}"))
        .grow(1.)
        .min_w(0.)
        .gap(5.)
        .child(summary)
        .child(rex);
    if let Some(item) = plan(s, id, false) {
        let button = primary_button(
            &format!("updates-install/{id}"),
            if wide { "Update" } else { "Update server" },
            move |s, tx| review(s, vec![item.clone()], tx),
        )
        .label(format!("Update Collie Server on {}", host.name))
        .h(h)
        .disable_action_if(locked);
        body = with_action(body, info, button, wide);
    } else {
        body = body.child(info)
    }
    if st.busy || (!st.verified && !st.message.is_empty()) {
        body = body.child(line(if st.message.is_empty() {
            "Update in progress"
        } else {
            &st.message
        }));
    }
    if let Some(r) = release {
        body = notes(body, u, format!("updates-notes/{id}"), r, h)
    }
    let history = format!("updates-history/{id}");
    if !st.history.is_empty() || st.recovery.is_some() {
        body = details(body, u, history.clone(), "Update history", h, || {
            let mut entries = st
                .history
                .iter()
                .map(|e| {
                    format!(
                        "{} · {} → {}{}",
                        date(e.at),
                        e.previous.as_deref().unwrap_or("Offline"),
                        e.version,
                        if e.rollback { " · Restored" } else { "" }
                    )
                })
                .collect::<Vec<_>>();
            if st.recovery.is_none() {
                entries.push("No rollback available".into());
            }
            if entries.is_empty() {
                entries.push("No recorded updates".into());
            }
            entries.join("\n")
        });
    }
    if (u.expanded.as_ref() == Some(&history)
        || st.running.is_none()
        || (!st.verified && !st.message.is_empty()))
        && let Some(item) = plan(s, id, true)
    {
        let title = rollback_version(st).map_or_else(
            || "Roll back server".into(),
            |v| format!("Roll back to {v}"),
        );
        body = body.child(
            chrome_button(
                &format!("updates-rollback/{id}"),
                &title,
                false,
                move |s, tx| review(s, vec![item.clone()], tx),
            )
            .h(h)
            .disable_action_if(locked),
        );
    }
    body
}

pub(crate) fn panel(s: &State, filter: Option<&str>, touch: bool, width: f32) -> El {
    let u = &s.updates;
    let h = if touch { 44. } else { 32. };
    if u.reviewing() {
        return confirmation(s, h).key("updates-review");
    }
    let locked = u.operation.is_some();
    let mut buttons = row().w_full().gap(4.).items_center();
    for (preview, name) in [(false, "Stable"), (true, "Preview")] {
        let selected = preview == s.command.update_preview();
        let id = filter.map(str::to_owned);
        buttons = buttons.child(
            chrome_button(&format!("updates-{name}"), name, selected, move |s, tx| {
                crate::command_ui::CommandView::set_update_preview(s, preview);
                check(s, id.as_deref(), tx)
            })
            .grow(1.)
            .h(h)
            .disable_action_if(locked),
        );
    }
    let scope = filter.map(str::to_owned);
    let icon = if u.pending.is_some() || !u.retries.is_empty() {
        controls::ActionIcon::Refreshing
    } else {
        controls::ActionIcon::Refresh
    };
    let mut body = col().key("updates-list").w_full().gap(10.).child(
        buttons.key("updates-channel").child(
            controls::icon_button(
                "updates-refresh",
                "Check again",
                icon,
                touch,
                move |s, tx| check(s, scope.as_deref(), tx),
            )
            .disable_action_if(locked),
        ),
    );
    if !u.note.is_empty() {
        body = body.child(line(&u.note));
    }
    if let Some(t) = u.checked {
        body = body.child(
            line(format!(
                "Releases checked · {:02}:{:02} UTC",
                t.hour(),
                t.minute()
            ))
            .font(font(12., 400.)),
        );
    }
    body = progress(body, u);
    if filter.is_none() {
        let plans = eligible(s);
        if plans.len() >= 2 && !locked {
            body = body.child(
                primary_button(
                    "updates-all",
                    &format!("Update all servers ({})", plans.len()),
                    move |s, tx| review(s, plans.clone(), tx),
                )
                .h(h),
            );
        }
        body = device_section(body, s, h);
    }
    for host in servers::list(s)
        .into_iter()
        .filter(|host| filter.is_none_or(|id| id == host.id))
    {
        body = body
            .child(divider())
            .child(server_section(s, host, h, width >= 375.));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_label_requires_matching_verified_install_history() {
        let mut status = host::Status {
            running: Some("1.2.3".into()),
            verified: true,
            history: vec![host::Entry {
                previous: Some("1.2.2".into()),
                version: "1.2.3".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(rollback_version(&status), Some("1.2.2"));
        status.verified = false;
        assert_eq!(rollback_version(&status), None);
        status.verified = true;
        status.running = Some("1.2.4".into());
        assert_eq!(rollback_version(&status), None);
        status.running = Some("1.2.3".into());
        status.history[0].rollback = true;
        assert_eq!(rollback_version(&status), None);
    }
}
