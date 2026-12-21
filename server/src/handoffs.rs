//! Keep only the last explicitly submitted timing trace. The caller cannot
//! supply paths, free text, terminal contents or additional fields.
use crate::{Service, commands, snapshot};
use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::io::Write;

fn valid(v: &Value) -> bool {
    let Some(duration) = v["duration_ms"].as_u64().filter(|d| *d <= 300_000) else {
        return false;
    };
    if v.as_object().map(|o| o.len()) != Some(7)
        || v["format"] != "collie.handoffs.v1"
        || !v["version"].as_str().is_some_and(|s| {
            s.len() <= 24
                && s.split('.').count() == 3
                && s.split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
    {
        return false;
    }
    for field in ["rex_ms", "interactive_ms", "http_ms", "events_ms"] {
        let Some(samples) = v[field].as_array() else {
            return false;
        };
        let mut previous = 0;
        for sample in samples {
            let stamp = if field == "events_ms" {
                let Some([stamp, label]) = sample.as_array().map(Vec::as_slice) else {
                    return false;
                };
                if !matches!(
                    label.as_str(),
                    Some(
                        "wifi"
                            | "cellular"
                            | "unknown"
                            | "both"
                            | "network"
                            | "rex_stall"
                            | "tcp_start"
                            | "tcp_ready"
                            | "tcp_timeout"
                            | "ssh_ready"
                            | "ssh_ping"
                            | "ssh_recheck"
                            | "candidate_start"
                            | "candidate_auth"
                            | "candidate_used"
                            | "candidate_dropped"
                            | "Reply"
                            | "No reply"
                            | "Closed"
                            | "Timeout"
                            | "control_ready"
                            | "frame_received"
                            | "frame_draw"
                            | "size_request"
                            | "size_owned"
                            | "size_denied"
                    )
                ) {
                    return false;
                }
                stamp
            } else {
                sample
            };
            let Some(time) = stamp.as_u64().filter(|t| (previous..=duration).contains(t)) else {
                return false;
            };
            previous = time;
        }
    }
    true
}

pub async fn handle(service: &Service, request: Request) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let data = commands::read_object(request)
        .await
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    if !valid(&data) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let root = service.root.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(root.as_ref())?;
        file.write_all(data.to_string().as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(root.join("handoff-latest.json"))?;
        Ok(())
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"saved":true})).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_timings() {
        let good = json!({"format":"collie.handoffs.v1","duration_ms":10,"version":"0.2.252",
          "rex_ms":[0,10],"interactive_ms":[],"http_ms":[],"events_ms":[[0,"wifi"],[10,"frame_draw"]]});
        assert!(valid(&good));
        for (key, value) in [
            ("extra", json!("text")),
            ("version", json!("other")),
            ("http_ms", json!([11])),
            ("rex_ms", json!([10, 2])),
            ("events_ms", json!([[3, "free text"]])),
        ] {
            let mut bad = good.clone();
            bad[key] = value;
            assert!(!valid(&bad));
        }
    }
}
