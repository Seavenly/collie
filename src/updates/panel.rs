//! Presentation and confirmation of the exact releases selected by discovery.
use super::{Release, Updates, begin, catalog, check, device, eligible, perform, state, target};
use crate::{
    State, servers,
    ui::{chrome_button, color, controls, divider, font, label, primary_button},
    worker::Connection,
};
use rune::{El, col, row};

fn date(at: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp(at as i64)
        .map(|d| format!("{} UTC", d.date()))
        .unwrap_or_else(|_| "Unknown date".into())
}

fn details(
    mut body: El,
    u: &Updates,
    key: String,
    title: &str,
    touch: bool,
    text: impl FnOnce() -> String,
) -> El {
    let open = u.expanded.as_ref() == Some(&key);
    let key_copy = key.clone();
    body = body.child(controls::settings_link(
        &key,
        title,
        if open { "Hide" } else { "" },
        if touch { 44. } else { 30. },
        move |s, _| {
            s.updates.expanded = (!open).then(|| key_copy.clone());
        },
    ));
    if open {
        body = body.child(label(text()).w_full().wrap_anywhere());
    }
    body
}

fn release_notes(body: El, u: &Updates, key: String, r: &Release, touch: bool) -> El {
    if r.notes.is_empty() {
        return body;
    }
    details(body, u, key, "Release notes", touch, || {
        format!("{}\n{}", r.tag, r.notes)
    })
}

fn batch(mut body: El, s: &State, height: f32) -> El {
    let u = &s.updates;
    if u.operation.is_some() {
        return body;
    }
    if !u.review.is_empty() {
        body = body.child(divider()).child(
            label("Collie will restart these servers one at a time and stop if a health check fails. Rex stays open.")
                .w_full()
                .wrap_anywhere(),
        );
        for item in &u.review {
            body = body.child(
                label(format!(
                    "{} · {} → {}",
                    item.name,
                    item.request["current"].as_str().unwrap_or("?"),
                    item.expected.as_deref().unwrap_or("?")
                ))
                .w_full()
                .wrap_anywhere(),
            );
        }
        return body
            .child(
                primary_button("updates-all-confirm", "Confirm server updates", |s, tx| {
                    let plans = std::mem::take(&mut s.updates.review);
                    begin(s, plans, tx);
                })
                .h(height),
            )
            .child(
                chrome_button("updates-all-cancel", "Cancel", false, |s, _| {
                    s.updates.review.clear()
                })
                .h(height),
            );
    }
    let plans = eligible(s);
    if plans.len() >= 2 {
        body = body.child(
            primary_button(
                "updates-all",
                &format!("Update all servers ({})", plans.len()),
                move |s, _| {
                    s.updates.confirm = None;
                    s.updates.review = plans.clone();
                },
            )
            .h(height),
        );
    }
    body
}

pub(crate) fn panel(s: &State, filter: Option<&str>, touch: bool) -> El {
    let u = &s.updates;
    let height = if touch { 44. } else { 32. };
    let mut body = col().w_full().gap(8.);
    let mut buttons = row().w_full().gap(4.);
    for (preview, name) in [(false, "Stable"), (true, "Preview")] {
        let selected = preview == s.command.update_preview();
        let id = filter.map(str::to_owned);
        buttons = buttons.child(
            chrome_button(&format!("updates-{name}"), name, selected, move |s, tx| {
                if state(s).operation.is_none() {
                    crate::command_ui::CommandView::set_update_preview(s, preview);
                    check(s, id.as_deref(), tx)
                }
            })
            .grow(1.)
            .h(height),
        );
    }
    let scope = filter.map(str::to_owned);
    let icon = if u.pending.is_some() {
        controls::ActionIcon::Refreshing
    } else {
        controls::ActionIcon::Refresh
    };
    body = body.child(buttons.items_center().child(controls::icon_button(
        "updates-refresh",
        "Check again",
        icon,
        touch,
        move |s, tx| {
            if state(s).operation.is_none() {
                check(s, scope.as_deref(), tx)
            }
        },
    )));
    let heading = |title: String| {
        rune::text(title)
            .font(font(14., 600.))
            .color(color(crate::theme::TEXT))
            .w_full()
            .wrap_anywhere()
    };
    if !u.note.is_empty() {
        body = body.child(label(&u.note).w_full().wrap_anywhere());
    }
    if !u.result.is_empty() {
        body = body.child(label(&u.result).w_full().wrap_anywhere());
    }
    if filter.is_none() {
        body = batch(body, s, height);
        if !u.review.is_empty() {
            return body;
        }
        body = body
            .child(divider())
            .child(heading("This device".to_owned()))
            .child(label(format!(
                "Collie {}",
                crate::connection_ui::display_version(s)
            )));
        if let Some(r) = u
            .releases
            .iter()
            .find(|r| !r.tag.starts_with("server-") && r.asset(target()).is_some())
        {
            body = release_notes(body, u, "updates-device-notes".into(), r, touch);
            let release = r.clone();
            if r.newer(crate::CLIENT_VERSION) && u.operation.is_none() && !u.desktop_staged {
                body = body
                    .child(label(format!(
                        "{:.1} MB",
                        r.asset(target()).unwrap().bytes as f64 / 1_000_000.
                    )))
                    .child(
                        primary_button(
                            "update-device",
                            &format!("Update to {}", r.version()),
                            move |s, tx| device(s, &release, tx),
                        )
                        .h(height),
                    );
            } else {
                let detail = if r.version() == crate::CLIENT_VERSION {
                    "Up to date".into()
                } else {
                    format!("Channel version · {}", r.version())
                };
                body = body.child(label(detail));
            }
        }
        let versions = s.command.client_versions();
        if !versions.is_empty() {
            body = details(
                body,
                u,
                "updates-device-history".into(),
                "Version history",
                touch,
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
    }
    for host in servers::list(s)
        .into_iter()
        .filter(|h| filter.is_none_or(|id| id == h.id))
    {
        let id = host.id.clone();
        body = body.child(divider()).child(heading(host.name));
        if !host.enabled {
            body = body.child(label("Disconnected"));
            continue;
        }
        let running = s
            .worker
            .as_ref()
            .and_then(|w| w.server_status(&id))
            .and_then(|st| match st.connection {
                Connection::Online(v) => Some(v),
                _ => None,
            });
        let rex = match (running, u.rex.as_deref()) {
            (Some(v), Some(latest))
                if catalog::numeric(&v)
                    .zip(catalog::numeric(latest))
                    .is_some_and(|(a, b)| a < b) =>
            {
                format!("Rex {v} · {latest} available")
            }
            (Some(v), Some(latest)) => format!("Rex {v} · Stable {latest}"),
            (Some(v), None) => format!("Rex {v} · Latest unavailable"),
            _ if s.demo => "Rex 1.0.0 · 1.0.1 available".to_string(),
            _ => "Rex · Offline".to_string(),
        };
        body = body.child(label(rex).w_full().wrap_anywhere());
        if !host.hq {
            body = body.child(label("Terminal only"));
            continue;
        }
        let Some((_, result)) = u
            .hosts
            .get(&id)
            .filter(|(cfg, _)| servers::config(s, &id).as_ref().ok() == Some(cfg))
        else {
            body = body.child(label(if s.demo {
                "Collie Server 0.1.10"
            } else if u.pending.is_some() || u.active.as_ref().is_some_and(|p| p.id == id) {
                "Checking Collie Server…"
            } else {
                "Check again for server status"
            }));
            continue;
        };
        let status = match result {
            Ok(st) => st,
            Err(e) => {
                body = body.child(label(e).w_full().wrap_anywhere());
                continue;
            }
        };
        body = body.child(label(format!(
            "Collie Server · {}",
            status.running.as_deref().unwrap_or("Unavailable")
        )));
        if !status.message.is_empty() {
            body = body.child(label(&status.message).w_full().wrap_anywhere());
        }
        if let Some(r) = u
            .releases
            .iter()
            .find(|r| r.tag.starts_with("server-") && r.asset(&status.target).is_some())
        {
            body = release_notes(body, u, format!("updates-notes/{id}"), r, touch);
        }
        if !status.history.is_empty() {
            body = details(
                body,
                u,
                format!("updates-history/{id}"),
                "Update history",
                touch,
                || {
                    let mut lines = vec![
                        if status.recovery.is_some() {
                            "Rollback available"
                        } else {
                            "No rollback available"
                        }
                        .to_owned(),
                    ];
                    lines.extend(status.history.iter().map(|entry| {
                        format!(
                            "{} · {} → {}{}",
                            date(entry.at),
                            entry.previous.as_deref().unwrap_or("Offline"),
                            entry.version,
                            if entry.rollback { " · Restored" } else { "" }
                        )
                    }));
                    lines.join("\n")
                },
            );
        }
        if u.operation.is_some() || status.busy || !u.review.is_empty() {
            continue;
        }
        if let Some((_, rollback)) = u.confirm.as_ref().filter(|(key, _)| key == &id) {
            let rollback = *rollback;
            let action = if rollback {
                "Restore previous server".to_owned()
            } else {
                let Some(release) = u.server_release(status) else {
                    continue;
                };
                format!("Install {}", release.version())
            };
            body = body
                .child(
                    label("Collie Server will restart. Rex sessions stay open.")
                        .w_full()
                        .wrap_anywhere(),
                )
                .child(
                    primary_button("updates-confirm", &action, move |s, tx| {
                        perform(s, &id, rollback, tx)
                    })
                    .h(height),
                )
                .child(
                    chrome_button("updates-cancel", "Cancel", false, |s, _| {
                        state(s).confirm = None
                    })
                    .h(height),
                );
            continue;
        }
        if let Some(r) = u.server_release(status) {
            let key = id.clone();
            body = body.child(
                primary_button(
                    &format!("updates-install/{id}"),
                    &format!("Update server to {}", r.version()),
                    move |s, _| state(s).confirm = Some((key.clone(), false)),
                )
                .h(height),
            );
        }
        if status.recovery.is_some() {
            body = body.child(
                chrome_button(
                    &format!("updates-rollback/{id}"),
                    "Roll back server",
                    false,
                    move |s, _| state(s).confirm = Some((id.clone(), true)),
                )
                .h(height),
            );
        }
    }
    body
}
