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

fn line(text: impl Into<String>) -> El {
    label(text).w_full().wrap_anywhere()
}

fn heading(title: impl Into<String>) -> El {
    line(title).font(font(14., 600.)).color(color(theme::TEXT))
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
        if let Some(key) = s.updates.expanded.take() {
            tx.focus_when_shown(&key, tx.by_keys());
            return true;
        }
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
            } else if !host.workspace_enabled {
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

enum Mark {
    Current,
    Pending,
    Failed(&'static str),
    None,
}

fn version_row(name: &str, value: &str, quiet: bool, mark: Mark, h: f32) -> El {
    let ink = color(if quiet { theme::MUTED } else { theme::TEXT });
    let r = row()
        .w_full()
        .min_h(16.)
        .items_center()
        .gap(6.)
        .child(label(name).color(ink).w(84.))
        .child(
            label(value)
                .color(ink)
                .min_w(0.)
                .grow(1.)
                .shrink()
                .wrap_anywhere(),
        );
    let (icon, tint, help) = match mark {
        Mark::Current => (controls::ActionIcon::Check, theme::DONE, "Up to date"),
        Mark::Pending => (controls::ActionIcon::Refreshing, theme::MUTED, "Checking"),
        Mark::Failed(message) => (controls::ActionIcon::Close, theme::ERROR_TEXT, message),
        Mark::None => return r,
    };
    r.child(
        row()
            .w(h)
            .justify_center()
            .child(controls::action_icon(icon, color(tint))),
    )
    .help(help)
    .role("status")
    .label(format!("{name} {value}, {help}"))
}

/// Name a build that is not the published release of its version, such as one
/// from a development checkout. Builds that predate revisions return None.
fn local_build(build: &str, version: &str, release: Option<&Release>) -> Option<String> {
    let build = build.trim();
    let commit = if let Some(revision) = build.strip_prefix("release ") {
        // Release packaging of another commit, for example a prebuilt server.
        release
            .filter(|r| r.version() == version && r.commit != revision)
            .map(|_| revision)?
    } else if build == "local" {
        ""
    } else {
        build.strip_prefix("local ")?
    };
    let short = commit.get(..7).unwrap_or(commit);
    Some(if short.is_empty() {
        "Local build".into()
    } else {
        format!("Local build {short}")
    })
}

fn component(
    title: &str,
    v: &str,
    build: Option<&str>,
    release: Option<&Release>,
    u: &Updates,
    h: f32,
) -> El {
    // A local build never shows the published release's checkmark.
    if let Some(local) = build.and_then(|b| local_build(b, v, release))
        && !release.is_some_and(|r| r.newer(v))
    {
        return version_row(title, &format!("{v} · {local}"), false, Mark::None, h);
    }
    let mark = match release {
        Some(r) if r.version() == v => Mark::Current,
        Some(r) if r.newer(v) => {
            return version_row(
                title,
                &format!("{v} → {}", r.version()),
                false,
                Mark::None,
                h,
            );
        }
        Some(r) => {
            return version_row(
                title,
                &format!("{v} · Channel {}", r.version()),
                false,
                Mark::None,
                h,
            );
        }
        None if u.checked.is_some() => Mark::Failed("No compatible release"),
        None if u.pending.is_some() && u.catalog_error.is_none() => Mark::Pending,
        None => Mark::Failed("Release check failed"),
    };
    version_row(title, v, false, mark, h)
}

fn section_title(name: &str, h: f32) -> El {
    row()
        .w_full()
        .min_h(h)
        .items_center()
        .gap(4.)
        .child(heading(name).min_w(0.).shrink().grow(1.))
}

fn device_section(body: El, s: &State, h: f32, width: f32) -> El {
    let u = &s.updates;
    let release = u
        .releases
        .iter()
        .find(|r| !r.tag.starts_with("server-") && r.asset(target()).is_some());
    let mut title = section_title("This device", h);
    #[cfg(target_os = "macos")]
    if super::restart_ready(s) {
        title = title.child(
            primary_button("update-restart", "Restart", |s, tx| super::restart(s, tx))
                .h(h)
                .disable_action_if(u.operation.is_some()),
        );
    }
    if let Some(r) = release.filter(|r| r.newer(crate::CLIENT_VERSION) && !u.desktop_staged) {
        let asset = r
            .compressed_apk()
            .unwrap_or_else(|| r.asset(target()).unwrap());
        let size = asset.bytes as f64 / 1_000_000.;
        let action = if width < 275. {
            "Download"
        } else if r.tag.starts_with("android-") {
            "Download APK"
        } else {
            "Update Collie"
        };
        let release = r.clone();
        title = title.child(
            primary_button(
                "update-device",
                &format!("{action} · {size:.1} MB"),
                move |s, tx| device(s, &release, tx),
            )
            .h(h)
            .disable_action_if(u.operation.is_some()),
        );
    }
    body.child(divider())
        .child(col().w_full().gap(3.).child(title).child(component(
            "Collie",
            crate::connection_ui::display_version(s),
            (!s.demo).then_some(crate::CLIENT_BUILD),
            release,
            u,
            h,
        )))
}

fn rex(s: &State, id: &str, h: f32) -> El {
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
        return version_row("Rex", "Offline", true, Mark::Failed("Rex offline"), h);
    };
    let mark = match s.updates.rex.as_deref() {
        Some(latest) if latest == v => Mark::Current,
        Some(latest)
            if catalog::numeric(&v)
                .zip(catalog::numeric(latest))
                .is_some_and(|(a, b)| a < b) =>
        {
            return version_row(
                "Rex",
                &format!("{v} → {latest} · Manual"),
                true,
                Mark::None,
                h,
            )
            .help("Update Rex manually");
        }
        Some(latest) => {
            return version_row(
                "Rex",
                &format!("{v} · Stable {latest}"),
                true,
                Mark::None,
                h,
            );
        }
        None if s.updates.pending.is_some() => Mark::Pending,
        None => Mark::Failed("Latest Rex version unavailable"),
    };
    version_row("Rex", &v, true, mark, h)
}

fn needs_attention(st: &host::Status) -> bool {
    // Older helpers can report a successful check without the verified flag.
    !st.verified
        && !st.message.is_empty()
        && !st
            .running
            .as_ref()
            .is_some_and(|v| st.message == format!("Verified Collie Server {v}"))
}

fn server_section(s: &State, host: servers::Server, h: f32, touch: bool) -> El {
    let u = &s.updates;
    let id = &host.id;
    let locked = u.operation.is_some();
    let mut title = section_title(&host.name, h);
    let body = col().key(format!("updates-host/{id}")).w_full().gap(3.);
    if !host.enabled {
        return body.child(heading(&host.name)).child(line("Disconnected"));
    }
    let rex = rex(s, id, h).key(format!("updates-rex/{id}"));
    if !host.workspace_enabled {
        return body
            .child(heading(&host.name))
            .child(line("Terminal only"))
            .child(rex);
    }
    let rows = |title: El, summary: El| {
        body.child(title)
            .child(summary.key(format!("updates-versions/{id}")))
            .child(rex)
    };
    let server = |value: &str, mark| version_row("Collie Server", value, false, mark, h);
    if u.active.as_ref().is_some_and(|p| p.id == *id) {
        return rows(title, server("In progress", Mark::Pending));
    }
    let status = u
        .hosts
        .get(id)
        .filter(|(cfg, _)| servers::config(s, id).as_ref().ok() == Some(cfg))
        .map(|(_, r)| r);
    let st = match status {
        Some(Ok(st)) => st,
        None if u.pending.is_some() || u.retries.contains_key(id) => {
            return rows(title, server("Checking…", Mark::Pending));
        }
        failed => {
            let key = id.clone();
            let details = format!("updates-error/{id}");
            let open = u.expanded.as_ref() == Some(&details);
            let toggle = details.clone();
            let name = format!("Check failure details for {}", host.name);
            title = title
                .child(
                    controls::icon_button(
                        &format!("updates-retry/{id}"),
                        &format!("Retry Collie Server check on {}", host.name),
                        controls::ActionIcon::Refresh,
                        touch,
                        move |s, tx| retry(s, &key, tx),
                    )
                    .size(h, h)
                    .disable_action_if(locked),
                )
                .child(
                    controls::more_button(&details, open, move |s, _| {
                        s.updates.expanded = (!open).then(|| toggle.clone());
                    })
                    .size(h, h)
                    .expanded(open)
                    .help(&name)
                    .label(name),
                );
            let mut body = rows(
                title,
                server("Failed", Mark::Failed("Collie Server check failed")),
            );
            if open {
                let error = failed
                    .and_then(|r| r.as_ref().err())
                    .map(String::as_str)
                    .unwrap_or("Check this server’s connection settings.");
                body = body.child(line(error).key(format!("{details}/content")));
            }
            return body;
        }
    };
    let failed = needs_attention(st);
    let restore = plan(s, id, true);
    let show_recovery = restore.is_some() && (st.running.is_none() || failed);
    let menu = format!("updates-more/{id}");
    let open = u.expanded.as_ref() == Some(&menu);
    if let Some(item) = plan(s, id, false) {
        title = title.child(
            primary_button(&format!("updates-install/{id}"), "Update", move |s, tx| {
                review(s, vec![item.clone()], tx)
            })
            .label(format!("Update Collie Server on {}", host.name))
            .h(h)
            .disable_action_if(locked),
        );
    }
    if restore.is_some() && !show_recovery {
        let name = format!("Recovery options for {}", host.name);
        let toggle = menu.clone();
        title = title.child(
            controls::more_button(&menu, open, move |s, _| {
                s.updates.expanded = (!open).then(|| toggle.clone());
            })
            .size(h, h)
            .expanded(open)
            .help(&name)
            .label(name)
            .disable_action_if(locked),
        );
    }
    let release = u
        .releases
        .iter()
        .find(|r| r.tag.starts_with("server-") && r.asset(&st.target).is_some());
    let summary = if let Some(v) = &st.running {
        component("Collie Server", v, st.build.as_deref(), release, u, h)
    } else {
        server("Unavailable", Mark::Failed("Collie Server unavailable"))
    };
    let mut body = rows(title, summary);
    if st.busy || failed {
        body = body.child(line(if st.message.is_empty() {
            "Update in progress"
        } else {
            &st.message
        }));
    }
    if (open || show_recovery)
        && let Some(item) = restore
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
    let mut buttons = controls::segmented_group("Release channel")
        .grow(1.)
        .min_w(0.);
    for (preview, name) in [(false, "Stable"), (true, "Preview")] {
        let selected = preview == s.command.update_preview();
        let id = filter.map(str::to_owned);
        buttons = buttons.child(
            controls::segment(
                "release-channel",
                &format!("updates-{name}"),
                name,
                selected,
                touch,
                move |s, tx| {
                    if selected {
                        return;
                    }
                    crate::command_ui::CommandView::set_update_preview(s, preview);
                    check(s, id.as_deref(), tx)
                },
            )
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
        row()
            .w_full()
            .items_center()
            .gap(6.)
            .child(buttons.key("updates-channel"))
            .child(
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
    let hosts: Vec<_> = servers::list(s)
        .into_iter()
        .filter(|host| filter.is_none_or(|id| id == host.id))
        .collect();
    let batch =
        filter.is_none() && hosts.iter().filter(|host| host.enabled && host.workspace_enabled).count() >= 2;
    let note = match u.checked {
        Some(t) if u.note.is_empty() => format!("Checked · {:02}:{:02} UTC", t.hour(), t.minute()),
        _ => u.note.clone(),
    };
    let error_key = "updates-catalog-error";
    let show_error = u.expanded.as_deref() == Some(error_key);
    let mut status = if u.catalog_error.is_some() {
        controls::settings_disclosure(error_key, &note, show_error, h, move |s, _| {
            s.updates.expanded = (!show_error).then(|| error_key.into());
        })
    } else {
        row()
            .w_full()
            .min_h(h)
            .items_center()
            .gap(4.)
            .child(line(note).font(font(12., 400.)).min_w(0.).grow(1.).shrink())
    };
    if batch && !locked {
        let plans = eligible(s);
        if plans.len() >= 2 {
            status = status.child(
                primary_button(
                    "updates-all",
                    &format!("Update all ({})", plans.len()),
                    move |s, tx| review(s, plans.clone(), tx),
                )
                .h(h)
                .label("Update all servers"),
            );
        }
    }
    body = body.child(status);
    if show_error && let Some(error) = &u.catalog_error {
        body = body.child(line(error).key("updates-catalog-error/content"));
    }
    body = progress(body, u);
    if filter.is_none() {
        body = device_section(body, s, h, width);
    }
    for host in hosts {
        body = body
            .child(divider())
            .child(server_section(s, host, h, touch));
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

    #[test]
    fn only_the_published_commit_counts_as_the_release() {
        let commit = "c".repeat(40);
        let release: Release = serde_json::from_value(serde_json::json!({
            "schema": 1, "tag": "server-v0.1.22", "commit": commit, "assets": []
        }))
        .unwrap();
        let r = Some(&release);
        assert_eq!(local_build(&format!("release {commit}"), "0.1.22", r), None);
        // The same version packaged from another commit is not the release.
        let other = format!("release {}", "d".repeat(40));
        assert_eq!(
            local_build(&other, "0.1.22", r).as_deref(),
            Some("Local build ddddddd")
        );
        assert_eq!(local_build(&other, "0.1.23", r), None);
        assert_eq!(
            local_build("local 0123456789ab", "0.1.22", r).as_deref(),
            Some("Local build 0123456")
        );
        assert_eq!(local_build("local", "0.1.22", None).as_deref(), Some("Local build"));
        // Unknown text from a newer build is not labelled.
        assert_eq!(local_build("nightly", "0.1.22", r), None);
        assert!(crate::CLIENT_BUILD.starts_with("release ") || crate::CLIENT_BUILD.starts_with("local"));
    }
}
