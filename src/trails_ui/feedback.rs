//! Recovery controls belong to the unavailable pane. Keep temporary messages
//! out of the saved step and evidence scroll positions.
use super::*;
use controls::Feedback;

pub(super) fn missing_host(t: &Trails) -> Option<&str> {
    let host = t.location.address.as_ref()?.host.as_str();
    (!t.feeds.contains_key(host)).then_some(host)
}

fn name<'a>(s: &'a State, host: &'a str) -> &'a str {
    crate::servers::name(s, host).unwrap_or(if host.is_empty() { "Local" } else { host })
}

pub(super) fn device(s: &State, host: &str) -> El {
    crate::connection_ui::device_label(name(s, host), crate::servers::style(s, Some(host)))
}

pub(super) fn unavailable(s: &State, host: &str, pane: &str, touch: bool) -> El {
    let title = name(s, host);
    let probe = s.trails.suspended.get(host).map(|saved| &saved.probe);
    let mut body = col().w_full().gap(10.);
    if let Some(reason) = probe.and_then(|p| p.error.as_ref()) {
        let id = host.to_owned();
        body = body
            .child(Feedback::Error.row(&format!("Cannot reconnect to {title}")))
            .child(label(reason).wrap_anywhere())
            .child(controls::secondary_button(
                &format!("trail-reconnect-{pane}"),
                "Retry",
                touch,
                move |s, _| {
                    if let Some(saved) = s.trails.suspended.get_mut(&id) {
                        saved.probe = Default::default();
                    }
                },
            ));
    } else if probe.is_some_and(feed::Read::loading) {
        return body.child(Feedback::Loading.row(&format!("Checking {title}…")));
    } else {
        body = body.child(Feedback::Empty.row(&format!("Waiting for {title} to reconnect.")));
        if probe.is_some() && pane != "runs" {
            body = body
                .child(label("This step will reopen when the same history is available.").wrap());
        }
    }
    body.child(
        row().child(
            crate::connection_ui::manage_servers_button(&format!("trail-servers-{pane}"))
                .label("Open Servers to check connections"),
        ),
    )
}

pub(super) fn missing_trace(s: &State, touch: bool, details: bool) -> El {
    let t = &s.trails;
    let pane = if details { "details" } else { "execution" };
    let mut body = scroll(&format!("trail-status-{pane}"))
        .focusable(true)
        .label(if details { "Step details" } else { "Execution" })
        .padding(14.)
        .gap(10.);
    if details && t.layout.get() != Layout::Single {
        return body.child(Feedback::Empty.row("Step details appear here."));
    }
    if let Some(host) = missing_host(t) {
        return body.child(unavailable(s, host, pane, touch));
    }
    if let Some(message) = &t.detail.error {
        body = body
            .child(Feedback::Error.row("Cannot load execution"))
            .child(label(message).wrap_anywhere());
        return body.child(row().child(controls::secondary_button(
            &format!("trail-retry-{pane}"),
            "Retry",
            touch,
            |s, _| s.trails.detail = Default::default(),
        )));
    }
    if t.location.address.is_some() {
        return body.child(Feedback::Loading.row(if t.location.pages.is_empty() {
            "Loading execution…"
        } else {
            "Loading earlier steps…"
        }));
    }
    body.child(Feedback::Empty.row(if details {
        "Choose a run to see its details."
    } else {
        "Choose a run to see its steps."
    }))
}
