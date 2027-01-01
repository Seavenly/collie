//! Diff consecutive snapshots per authenticated server. Keep the baseline
//! across reconnects, including while push is responsible for delivery.
use crate::server_api::Attention;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Default)]
pub(crate) struct Tracker {
    previous: Option<HashSet<String>>,
    completions: super::completion::Tracker,
}

impl Tracker {
    pub(crate) fn observe(
        &mut self,
        attention: &Attention,
        now: u64,
        generation: u64,
        enabled: bool,
        mut deliver: impl FnMut(Value),
    ) {
        let live: HashSet<_> = attention
            .notifications
            .iter()
            .filter(|event| super::system_alert(event))
            .map(|event| event.id.clone())
            .collect();
        let completed = self.completions.observe(&attention.agents, now);
        if let Some(previous) = &self.previous {
            for id in previous.difference(&live) {
                deliver(json!({ "op": "remove", "id": id, "generation": generation }));
            }
            if enabled {
                for event in attention
                    .notifications
                    .iter()
                    .filter(|event| live.contains(&event.id) && !previous.contains(&event.id))
                {
                    let title: String = event.title.chars().take(120).collect();
                    deliver(json!({ "op": "post", "id": event.id, "title": title,
                        "generation": generation }));
                }
                if let Some((agent, id)) = completed
                    .into_iter()
                    .max_by_key(|(agent, _)| agent.phase_changed_at.unwrap_or(now))
                {
                    let task: String = agent.title.chars().take(90).collect();
                    deliver(json!({ "op": "post", "id": id,
                        "title": format!("{} finished · {task}", agent.provider.name()),
                        "generation": generation }));
                }
            }
        }
        self.previous = Some(live);
    }
}
