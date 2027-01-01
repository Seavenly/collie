//! Carry only one same-host Research selection into a manual brief.
//! Opening this preview never starts a producer or changes the schedule.
use super::{State, engineering, label, target_size};
use crate::ui::{ActionAvailability, controls::secondary_button, primary_button};
use rune::{El, Tx, col, row};
use serde_json::Value;
use time::OffsetDateTime;

pub(super) struct Selection {
    pub(super) id: String,
    pub(super) conclusions: bool,
    data: Value,
}

impl Selection {
    pub(super) fn available(&self) -> bool {
        self.data["expires_at"]
            .as_i64()
            .is_some_and(|until| until > OffsetDateTime::now_utc().unix_timestamp())
            && !items(&self.data["links"]).is_empty()
    }
}

fn items(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

pub(crate) fn preview_research(
    s: &mut State,
    tx: &mut Tx,
    server: &str,
    run: &Value,
    engineering: bool,
) {
    if s.today.worker.is_none()
        || s.server_worker
            .as_ref()
            .is_none_or(|w| w.primary_server() != server)
    {
        crate::command_ui::navigation::set_feedback(
            s,
            "Choose research from the host that runs Today.".into(),
            tx,
        );
        return;
    }
    let Some(id) = run["id"].as_str() else { return };
    let selection = Selection {
        id: id.to_owned(),
        conclusions: false,
        data: run["briefPreview"].clone(),
    };
    s.today.set_day(None);
    s.today.source = None;
    s.today.choosing_brief = false;
    s.today.brief_actions_open = false;
    s.today.engineering = Default::default();
    s.compact_today_terminal = false;
    s.show_today(tx);
    if engineering {
        engineering::open(s, tx);
        s.today.engineering.research = Some(selection);
    } else {
        s.today.standup.research = Some(selection);
        tx.scroll_to_y("today-brief-scroll", 0.);
    }
    tx.focus_when_shown("today-research-cancel", tx.by_keys());
}

pub(super) fn preview(
    selection: &Selection,
    engineering: bool,
    touch: bool,
    disabled: bool,
    generate: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let recipient = if engineering {
        "Codex"
    } else {
        "the standup agent"
    };
    let short: String = selection.id.chars().take(8).collect();
    let data = &selection.data;
    let mut body = col()
        .key("today-research")
        .w_full()
        .gap(5.)
        .py(4.)
        .child(label(format!("Research Trail · {short}")).help(&selection.id));
    let active = selection.available();
    if active {
        if let Some(expires) = data["expires_at"]
            .as_i64()
            .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok())
        {
            body = body.child(
                label(format!(
                    "Sources expire {} at {:02}:{:02} UTC",
                    expires.date(),
                    expires.hour(),
                    expires.minute()
                ))
                .wrap(),
            );
        }
        body = body.child(
            label(format!(
                "Share these links with {recipient} for this brief only."
            ))
            .wrap(),
        );
        let links = items(&data["links"]);
        for (i, link) in links.iter().filter_map(Value::as_str).enumerate() {
            body = body.child(
                label(format!("[{}] {link}", i + 1))
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
        if !items(&data["recommendations"]).is_empty() {
            body = body.child(crate::ui::controls::settings_switch_row(
                "today-research-conclusions",
                "Include recommendations and caveats",
                selection.conclusions,
                target_size(touch, 34.),
                move |s, _| {
                    let state = if engineering {
                        &mut s.today.engineering.research
                    } else {
                        &mut s.today.standup.research
                    };
                    if let Some(selection) = state {
                        selection.conclusions = !selection.conclusions;
                    }
                },
            ));
            if selection.conclusions {
                for rec in items(&data["recommendations"]) {
                    if let Some(text) = rec["text"].as_str() {
                        let refs = items(&rec["sources"])
                            .iter()
                            .filter_map(|source| links.iter().position(|url| url == source))
                            .map(|i| format!("[{}]", i + 1))
                            .collect::<Vec<_>>()
                            .join(" ");
                        body = body.child(label(format!("{text} {refs}")).wrap_anywhere());
                    }
                }
                body = body.child(label("Independent critique"));
                for caveat in items(&data["caveats"]).iter().filter_map(Value::as_str) {
                    body = body.child(label(caveat).wrap_anywhere());
                }
            }
        }
    } else {
        body=body.child(label("No eligible links remain. Choose a web Research Trail with public sources from the last 24 hours.").wrap());
    }
    body.child(
        row()
            .w_full()
            .flex_wrap()
            .gap(6.)
            .child(
                primary_button("today-research-generate", "Generate with sources", generate)
                    .h(target_size(touch, 30.))
                    .disable_action_if(disabled || !active),
            )
            .child(secondary_button(
                "today-research-cancel",
                "Cancel",
                touch,
                |s, tx| {
                    s.today.standup.research = None;
                    s.today.engineering.research = None;
                    tx.focus_when_shown("today-brief", tx.by_keys());
                },
            )),
    )
}
