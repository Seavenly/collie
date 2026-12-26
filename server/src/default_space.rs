//! The host owns one empty-by-default Rex session, independent of client profiles.
use crate::rex;
use anyhow::{Context, Result};
use serde_json::json;
use std::{
    io::Write,
    path::Path,
    sync::{Arc, OnceLock},
    time::Duration,
};

pub fn start(root: Arc<std::path::PathBuf>, id: Arc<OnceLock<String>>) {
    // Rex may start later than Collie. Never delay the HTTP listener or autostart Rex.
    tokio::spawn(async move {
        let mut delay = 1;
        loop {
            match ensure(&root).await {
                Ok(session) => {
                    let _ = id.set(session);
                    return;
                }
                Err(error) => {
                    if delay == 1 {
                        eprintln!("Waiting to provision the default Space: {error:#}");
                    }
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                    delay = (delay * 2).min(30);
                }
            }
        }
    });
}

async fn ensure(root: &Path) -> Result<String> {
    let path = root.join("default-space");
    let saved = match std::fs::read_to_string(&path) {
        Ok(id) => Some(id),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let catalog = rex::call("session.list", json!({})).await?;
    let sessions = match catalog.get("sessions").context("Missing Rex sessions")? {
        serde_json::Value::Null => &[][..],
        value => value.as_array().context("Invalid Rex sessions")?.as_slice(),
    };
    if let Some(id) = &saved
        && sessions.iter().any(|s| s["session_id"] == *id)
    {
        return rex::target("session", Some(id));
    }
    // Prefer the current spelling, but reuse a pre-upgrade Space without renaming it.
    let existing = sessions
        .iter()
        .find(|s| s["label"] == "default")
        .or_else(|| sessions.iter().find(|s| s["label"] == "Default"));
    let session = match existing {
        Some(s) => rex::target("session", s["session_id"].as_str())?,
        None => {
            let key = format!("collie-default-{}", saved.as_deref().unwrap_or("initial"));
            let result = rex::call(
                "session.create",
                json!({"label":"default","idempotency_key":key}),
            )
            .await?;
            rex::target("session", result["session_id"].as_str())?
        }
    };
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    file.write_all(session.as_bytes())?;
    file.persist(path)?;
    Ok(session)
}
