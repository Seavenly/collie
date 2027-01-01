//! Match only alerts in the phone's foreground snapshot. Keep unmatched IDs
//! for later session switches and for attention arriving after a cold start.
use super::{center, completion, rex_completion};
use collie::{backend::Target, server_api::Attention};

pub(super) fn take_viewed(
    active: &mut Vec<String>,
    attention: &Attention,
    target: &Target,
) -> Vec<String> {
    active
        .extract_if(.., |id| belongs_to_target(attention, id, target))
        .collect()
}

fn belongs_to_target(attention: &Attention, id: &str, target: &Target) -> bool {
    if crate::server_id::server_of(id) != crate::server_id::server_of(&target.block) {
        return false;
    }
    if let Some(block) = rex_completion::block_id(id) {
        return crate::server_id::local(&target.block).strip_prefix("block:") == Some(block);
    }
    if completion::agent_id(id).is_some() {
        return attention
            .agents
            .iter()
            .any(|agent| &agent.target == target && completion::matches(id, agent));
    }
    attention
        .notifications
        .iter()
        .any(|event| event.id == id && center::event_target(attention, event) == Some(target))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewed_alerts_follow_the_exact_terminal_and_server_after_attention_loads() {
        use crate::server_id::qualify;
        use serde_json::json;

        let block = "12345678-1234-1234-1234-123456789012";
        let target = Target {
            session: "session:one".into(),
            block: format!("block:{block}"),
        };
        let other = Target {
            block: "block:other".into(),
            ..target.clone()
        };
        let agent = "a".repeat(32);
        let completion = format!("done-{agent}-5");
        let request = "b".repeat(32);
        let wait = "c".repeat(32);
        let rex = format!("rex-done-{block}-0123456789abcdef");
        let mut attention = Attention::default();
        let mut active = vec![
            completion.clone(),
            request.clone(),
            wait.clone(),
            rex.clone(),
        ];
        assert_eq!(take_viewed(&mut active, &attention, &target), [rex.clone()]);
        attention.agents.push(
            serde_json::from_value(json!({
                "id":agent, "provider":"codex", "title":"Task", "starting":false,
                "session":target.session, "block":target.block
            }))
            .unwrap(),
        );
        for event in [
            json!({"id":request, "source":"agent", "agent":agent, "question":"pending"}),
            json!({"id":wait, "source":"wait", "target":other}),
        ] {
            let mut event = event;
            event["title"] = json!("Task");
            event["body"] = json!("");
            event["level"] = json!("info");
            attention
                .notifications
                .push(serde_json::from_value(event).unwrap());
        }
        for id in [&completion, &request, &wait, &rex] {
            assert_eq!(belongs_to_target(&attention, id, &target), id != &wait);
            assert!(!belongs_to_target(
                &attention,
                &qualify("office", id),
                &target
            ));
        }
        assert_eq!(
            take_viewed(&mut active, &attention, &target),
            [completion, request]
        );
        assert!(take_viewed(&mut active, &attention, &target).is_empty());
        assert_eq!(take_viewed(&mut active, &attention, &other), [wait]);
        assert!(active.is_empty());
        assert!(
            attention
                .notifications
                .iter()
                .all(|event| event.dismissed.is_none())
        );
    }
}
