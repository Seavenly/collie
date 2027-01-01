//! Repeat consent applies to this finished web run only. The host checks the
//! original routes and limits again before scheduling and at each launch.
use super::*;

const COUNT: u64 = 7;
const INTERVAL: u64 = 24;

fn active(v: &V) -> bool {
    matches!(value(&v["schedule"]["status"]), "active" | "paused")
}

pub(super) fn status(body: El, d: &Dialog, h: f32) -> El {
    let v = &d.detail;
    let schedule = &v["schedule"];
    let Some(status) = schedule["status"].as_str() else {
        return body;
    };
    let mut panel = col()
        .key("research-schedule-status")
        .w_full()
        .gap(4.)
        .child(heading(format!("Daily research · {status}")).wrap());
    if active(v) {
        if let Some(remaining) = schedule["remaining"].as_u64() {
            panel = panel.child(label(format!("{remaining} runs remaining")).wrap());
        }
        if status == "active" && schedule["remaining"] != 0 && schedule["next"].is_number() {
            panel =
                panel.child(label(format!("Next run · {}", timestamp(&schedule["next"]))).wrap());
        }
        if let Some(source) = schedule["source"]
            .as_str()
            .filter(|s| *s != value(&v["id"]))
        {
            panel = panel.child(
                label(format!("Scheduled from run · {source}"))
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
        if let Some(latest) = schedule["latest"]
            .as_str()
            .filter(|s| *s != value(&v["id"]) && *s != value(&schedule["source"]))
        {
            panel = panel.child(
                label(format!("Latest scheduled run · {latest}"))
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
        if let Some(reason) = schedule["reason"].as_str() {
            panel = panel.child(label(reason).wrap_anywhere());
        }
        panel = panel
            .child(label("Stopping prevents future starts. Work in progress continues.").wrap())
            .child(
                buttons().child(
                    chrome_button("research-unschedule", "Stop schedule", false, |s, tx| {
                        let d = s.workflows.as_ref().unwrap();
                        if d.pending.is_none() && active(&d.detail) {
                            let id = d.detail["id"].clone();
                            send(s, tx, json!({"action":"research_unschedule","id":id}));
                        }
                    })
                    .h(h)
                    .disable_action_if(d.pending.is_some()),
                ),
            );
    }
    body.child(panel)
}

pub(super) fn offer(body: El, d: &Dialog, h: f32) -> El {
    if active(&d.detail) {
        return body;
    }
    if d.detail["schedule"]["consumed"] == true {
        return body.child(
            label("Choose a new completed run to schedule this research again.")
                .key("research-grant-used")
                .wrap(),
        );
    }
    body.child(
        buttons().key("research-repeat").child(
            chrome_button("research-schedule", "Repeat daily…", false, |s, tx| {
                let d = s.workflows.as_mut().unwrap();
                d.scheduling = true;
                d.error = None;
                d.guard_approval(tx);
                tx.scroll_to_instant("flow-scroll", 0., 0.);
                tx.focus_when_shown("research-schedule-cancel", tx.by_keys());
            })
            .h(h)
            .disable_action_if(d.pending.is_some()),
        ),
    )
}

fn can_schedule(d: &Dialog) -> bool {
    let v = &d.detail;
    d.scheduling
        && d.pending.is_none()
        && d.approval_ready_at.is_none()
        && v["id"].is_string()
        && v["state"] == "complete"
        && v["research"]["web"] == true
        && v["schedule"]["consumed"] != true
        && !active(v)
}

pub(in crate::workflows_ui) fn confirmation(d: &Dialog, h: f32) -> El {
    let v = &d.detail;
    let spec = &v["research"];
    let calls = v["calls"].as_u64().unwrap_or_default();
    let consent = format!(
        "Authorize up to {COUNT} additional runs, one every {INTERVAL} hours. Each starts automatically with a fresh lead and uses earlier notes to guide new research."
    );
    let limits = format!(
        "Up to {} and {calls} calls per run · {} calls total. Provider charges may apply.",
        duration(&spec["seconds"]),
        calls.saturating_mul(COUNT)
    );
    let mut body = col()
        .w_full()
        .gap(8.)
        .child(heading(value(&spec["objective"])).wrap_anywhere())
        .child(label(consent).wrap())
        .child(heading(format!("Profile · {}", value(&v["profile"]))).wrap_anywhere())
        .child(label(limits).wrap());
    body = definitions::preview(body, d, v, h);
    for (role, route) in v["routes"].as_object().into_iter().flatten() {
        body = body.child(
            label(format!(
                "{role} · {} / {} / {}",
                provider_name(value(&route["provider"])),
                model_label(route, &v["models"], &V::Null),
                value(&route["effort"])
            ))
            .wrap_anywhere(),
        );
    }
    body = body
        .child(label("Approval expires after eight days. Changes to the program or routes pause the schedule. Stop future runs from this report.").wrap())
        .child(disclosure(Scope::Web, false, false));
    for (key, title) in [
        ("follow_up", "Follow-up"),
        ("context", "Context shared with workers"),
    ] {
        if let Some(text) = spec[key].as_str() {
            body = body
                .child(heading(title))
                .child(label(text).wrap_anywhere());
        }
    }
    let confirm = primary_button(
        "research-schedule-confirm",
        &format!("Schedule {COUNT} runs"),
        authorize,
    );
    body.child(
        buttons()
            .child(
                chrome_button("research-schedule-cancel", "Cancel", false, back)
                    .h(h)
                    .disable_action_if(d.pending.is_some()),
            )
            .child(confirm.h(h).disable_action_if(!can_schedule(d))),
    )
}

fn authorize(s: &mut State, tx: &mut Tx) {
    let d = s.workflows.as_ref().unwrap();
    if can_schedule(d) {
        let id = d.detail["id"].clone();
        let q =
            json!({"action":"research_schedule","id":id,"intervalHours":INTERVAL,"count":COUNT});
        send(s, tx, q);
    }
}
