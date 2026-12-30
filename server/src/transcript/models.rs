//! Models and effort levels as the provider itself reports them at startup.
//! Never read them from a terminal screen or from undocumented caches.
use crate::{Service, snapshot};
use axum::{
    Json,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use collie_protocol::chat::{Effort, ModelCatalog, ModelOption, model_value};
use serde_json::Value;

const MAX: usize = 64;

fn text(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(180)
        .collect()
}

fn efforts<'a>(rows: impl Iterator<Item = (&'a Value, &'a Value)>) -> Vec<Effort> {
    let mut found: Vec<Effort> = Vec::new();
    for (id, description) in rows.take(16) {
        let Some(id) = id.as_str().filter(|id| model_value(id)) else {
            continue;
        };
        if !found.iter().any(|e| e.id == id) {
            found.push(Effort {
                id: id.into(),
                description: text(description),
            });
        }
    }
    found
}

fn finish(models: Vec<ModelOption>) -> Option<Vec<ModelOption>> {
    (models.iter().any(|m| m.id.is_some())).then_some(models)
}

/// Claude's `initialize` reply. Its `default` entry is the provider's own
/// choice, so Collie launches it without a model flag.
pub(super) fn claude(rows: &Value) -> Option<Vec<ModelOption>> {
    let mut models: Vec<ModelOption> = Vec::new();
    for row in rows.as_array()?.iter().take(MAX) {
        let Some(value) = row["value"].as_str().filter(|v| model_value(v)) else {
            continue;
        };
        let id = (value != "default").then(|| value.to_owned());
        if models.iter().any(|m| m.id == id) {
            continue;
        }
        let levels = if row["supportsEffort"] == true {
            let none = Value::Null;
            efforts(
                row["supportedEffortLevels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|level| (level, &none)),
            )
        } else {
            Vec::new()
        };
        let name = text(&row["displayName"]);
        models.push(ModelOption {
            name: if name.is_empty() { value.into() } else { name },
            description: text(&row["description"]),
            efforts: levels,
            id,
        });
    }
    // Keep the provider default first, wherever Claude lists it.
    models.sort_by_key(|m| m.id.is_some());
    finish(models)
}

/// Codex `model/list` pages. Codex has no default entry, so Collie adds
/// one that leaves the user's Codex settings in charge.
pub(super) fn codex(rows: &[Value]) -> Option<Vec<ModelOption>> {
    let mut models = vec![ModelOption {
        id: None,
        name: "Default".into(),
        description: "Use your Codex settings".into(),
        efforts: Vec::new(),
    }];
    for row in rows.iter().take(MAX) {
        if row["hidden"] == true {
            continue;
        }
        let Some(model) = row["model"].as_str().filter(|v| model_value(v)) else {
            continue;
        };
        if models.iter().any(|m| m.id.as_deref() == Some(model)) {
            continue;
        }
        let name = text(&row["displayName"]);
        models.push(ModelOption {
            id: Some(model.into()),
            name: if name.is_empty() { model.into() } else { name },
            description: text(&row["description"]),
            efforts: efforts(
                row["supportedReasoningEfforts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| (&e["reasoningEffort"], &e["description"])),
            ),
        });
    }
    finish(models)
}

/// Callers must authorize the request first.
pub(crate) async fn options(
    service: &Service,
    agent: &str,
) -> Result<Vec<ModelOption>, StatusCode> {
    super::completions::probe(service, agent)
        .await?
        .models
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)
}

pub(crate) async fn get(
    service: &Service,
    headers: &HeaderMap,
    agent: &str,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(headers, &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let models = match options(service, agent).await {
        Ok(models) => models,
        Err(StatusCode::SERVICE_UNAVAILABLE) => {
            return Ok(snapshot::error(
                StatusCode::SERVICE_UNAVAILABLE,
                "The provider didn’t list its models on this host.",
            ));
        }
        Err(status) => return Err(status),
    };
    let choice = crate::launch::model_choice::load(&service.root, agent);
    Ok(Json(ModelCatalog { models, choice }).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_lists_its_default_first_and_skips_unsafe_values() {
        let rows = json!([
            {"value":"opus","displayName":"Opus","description":"Opus 5.6 · For\ncomplex work",
             "supportsEffort":true,"supportedEffortLevels":["low","high","high","--x"]},
            {"value":"default","displayName":"Default (recommended)","description":"Use the default",
             "supportsEffort":true,"supportedEffortLevels":["low"]},
            {"value":"--settings","displayName":"Bad"},
            {"value":"haiku","displayName":"Haiku","supportsEffort":false,"supportedEffortLevels":["low"]},
            {"value":"opus[1m]","displayName":"Opus 1M"}
        ]);
        let models = claude(&rows).unwrap();
        let ids: Vec<_> = models.iter().map(|m| m.id.as_deref()).collect();
        assert_eq!(ids, [None, Some("opus"), Some("haiku"), Some("opus[1m]")]);
        assert_eq!(models[1].description, "Opus 5.6 · For complex work");
        let levels: Vec<_> = models[1].efforts.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(levels, ["low", "high"]);
        assert!(models[2].efforts.is_empty());
        assert!(claude(&json!([{"value":"default"}])).is_none());
    }

    #[test]
    fn codex_adds_its_settings_default_and_hides_hidden_models() {
        let rows = [
            json!({"model":"gpt-a","displayName":"GPT A","hidden":false,
                "supportedReasoningEfforts":[{"reasoningEffort":"low","description":"Fast"}]}),
            json!({"model":"gpt-hidden","hidden":true}),
            json!({"model":"bad value"}),
        ];
        let models = codex(&rows).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, None);
        assert_eq!(models[1].id.as_deref(), Some("gpt-a"));
        assert_eq!(models[1].efforts[0].description, "Fast");
        assert!(codex(&[]).is_none());
    }
}
