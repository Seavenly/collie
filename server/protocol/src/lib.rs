//! Shared messages for the authenticated Collie event stream.
//! A revision is an opaque identity of a complete snapshot. Clients can
//! reconnect to a restarted server without relying on its in-memory history.
use serde::{Deserialize, Serialize};

/// Negotiated separately so attention-only peers can keep using v1.
pub const WORKSPACES_HEADER: &str = "collie-workspaces";
pub const WORKSPACES_VERSION: &str = "v1";
pub const FLOCK_HEADER:&str="collie-flock";
pub const TRAILS_HEADER: &str = "collie-trails";
pub const WORKFLOWS_HEADER: &str = "collie-workflows";
pub const EPIC_HEADER: &str = "collie-epic";
pub const ENGINEERING_HEADER: &str = "collie-engineering";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Workspace {
    Review,
    Today,
    Engineering,
    Epic,
}

pub mod chat;
pub mod health;
pub const PATH: &str = "/v1/events";
pub const SUBPROTOCOL: &str = "collie.events.v1";
pub const MAX_SNAPSHOT: usize = 16 * 1024 * 1024;

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    SubscribeAttention { revision: Option<String> },
    RefreshAttention,
    Watch { workspace: Workspace, enabled: bool },
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event<T> {
    Attention {
        revision: String,
        snapshot: T,
    },
    Current {
        revision: String,
    },
    /// Revalidate the named workspace. A missing revision asks the client
    /// to resume fallback reads until observation recovers.
    WorkspaceChanged {
        workspace: Workspace,
        revision: Option<String>,
    },
    Unavailable,
}

/// The compatibility HTTP endpoint uses the same content digest for the
/// original JSON and the weak gzip validator. Unknown formats force a snapshot.
pub fn attention_revision(etag: &str) -> Option<&str> {
    let opaque = etag
        .strip_prefix("W/")
        .unwrap_or(etag)
        .strip_prefix('"')?
        .strip_suffix('"')?;
    let digest = opaque.strip_prefix("gzip-").unwrap_or(opaque);
    (digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit())).then_some(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_and_plain_validators_share_a_revision() {
        let digest = "e".repeat(64);
        assert_eq!(
            attention_revision(&format!("W/\"gzip-{digest}\"")),
            Some(digest.as_str())
        );
        assert_eq!(
            attention_revision(&format!("\"{digest}\"")),
            Some(digest.as_str())
        );
        assert_eq!(attention_revision(&digest), None);
        assert_eq!(attention_revision("\"gzip-zzz\""), None);
    }
}

pub mod reference;
pub mod report_link;
pub const HOST_HEADER: &str = "collie-reference-host";
