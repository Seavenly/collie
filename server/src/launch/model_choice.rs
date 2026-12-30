//! A conversation's model and effort, chosen in Chat. Collie applies them
//! as launch flags whenever it resumes the conversation, including restarts
//! and Rex restores, so the choice lasts until the user changes it again.
//! The choice lives beside the database so older servers can still open it.
use super::resume;
use crate::{Service, commands, host};
use anyhow::{Context, Result, ensure};
use collie_protocol::chat::{ModelChoice, ModelOption, model_value};
use serde_json::Value;
use std::{io::Write, path::Path, path::PathBuf};

fn path(root: &Path, agent: &str) -> Option<PathBuf> {
    commands::valid(agent).then(|| root.join("model-choices").join(format!("{agent}.json")))
}

fn valid(choice: &ModelChoice) -> bool {
    [&choice.model, &choice.effort]
        .into_iter()
        .flatten()
        .all(|v| model_value(v))
}

/// A missing or damaged file means the provider's own settings. Never block
/// a resume on it.
pub(crate) fn load(root: &Path, agent: &str) -> ModelChoice {
    path(root, agent)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice::<ModelChoice>(&bytes).ok())
        .filter(valid)
        .unwrap_or_default()
}

fn save(root: &Path, agent: &str, choice: &ModelChoice) -> Result<()> {
    let file = path(root, agent).context("Invalid conversation")?;
    if *choice == ModelChoice::default() {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let dir = file.parent().unwrap();
    host::create(dir)?;
    let mut pending = tempfile::NamedTempFile::new_in(dir)?;
    pending.write_all(&serde_json::to_vec(choice)?)?;
    pending.persist(file)?;
    Ok(())
}

/// Flags for `claude --resume` and `codex resume`.
pub(crate) fn arguments(provider: &str, choice: &ModelChoice) -> Vec<String> {
    let mut args = Vec::new();
    if !valid(choice) {
        return args;
    }
    let codex = provider == "codex";
    if let Some(model) = &choice.model {
        args.extend([if codex { "-m" } else { "--model" }.into(), model.clone()]);
    }
    if let Some(effort) = &choice.effort {
        if codex {
            args.extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
        } else {
            args.extend(["--effort".into(), effort.clone()]);
        }
    }
    args
}

fn requested(data: &Value) -> Result<ModelChoice> {
    let field = |key: &str| -> Result<Option<String>> {
        match &data[key] {
            Value::Null => Ok(None),
            Value::String(s) if model_value(s) => Ok(Some(s.clone())),
            _ => anyhow::bail!("Invalid {key}."),
        }
    };
    Ok(ModelChoice {
        model: field("model")?,
        effort: field("effort")?,
    })
}

/// Accept only a model the provider listed, and an effort that model lists.
fn check(models: &[ModelOption], choice: &ModelChoice) -> Result<()> {
    let model = models
        .iter()
        .find(|m| m.id == choice.model)
        .context("That model is no longer available. Reopen the picker.")?;
    ensure!(
        choice
            .effort
            .as_ref()
            .is_none_or(|e| model.efforts.iter().any(|l| &l.id == e)),
        "That effort level isn't available for {}.",
        model.name
    );
    Ok(())
}

/// Save the choice and restart the conversation with it. A refused restart
/// restores the previous choice, so nothing changes until a restart works.
pub(super) async fn apply(service: &Service, agent: &str, data: &Value) -> Result<Value> {
    let choice = requested(data)?;
    let models = crate::transcript::models::options(service, agent)
        .await
        .ok()
        .context("The provider didn’t list its models on this host.")?;
    check(&models, &choice)?;
    let service = service.clone();
    let agent = agent.to_owned();
    tokio::task::spawn_blocking(move || {
        static APPLYING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = APPLYING.lock().unwrap_or_else(|e| e.into_inner());
        let root = &service.root;
        let previous = load(root, &agent);
        save(root, &agent, &choice)?;
        let result = resume::open(&service, &agent, &Value::Null, true);
        if result.is_err() {
            save(root, &agent, &previous)?;
        }
        result
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use collie_protocol::chat::Effort;
    use serde_json::json;

    const AGENT: &str = "0123456789abcdef0123456789abcdef";

    fn choice(model: Option<&str>, effort: Option<&str>) -> ModelChoice {
        ModelChoice {
            model: model.map(Into::into),
            effort: effort.map(Into::into),
        }
    }

    #[test]
    fn a_saved_choice_round_trips_and_clearing_it_removes_the_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        assert_eq!(load(root, AGENT), ModelChoice::default());
        save(root, AGENT, &choice(Some("opus"), Some("high")))?;
        assert_eq!(load(root, AGENT), choice(Some("opus"), Some("high")));
        save(root, AGENT, &ModelChoice::default())?;
        assert!(!path(root, AGENT).unwrap().exists());
        save(root, AGENT, &ModelChoice::default())?;
        std::fs::create_dir_all(root.join("model-choices"))?;
        std::fs::write(
            path(root, AGENT).unwrap(),
            br#"{"model":"--settings","effort":null}"#,
        )?;
        assert_eq!(load(root, AGENT), ModelChoice::default());
        assert!(path(root, "../x").is_none());
        Ok(())
    }

    #[test]
    fn each_provider_gets_its_own_flags() {
        let c = choice(Some("gpt-a"), Some("high"));
        assert_eq!(
            arguments("codex", &c),
            ["-m", "gpt-a", "-c", "model_reasoning_effort=\"high\""]
        );
        assert_eq!(
            arguments("claude", &choice(Some("opus[1m]"), Some("max"))),
            ["--model", "opus[1m]", "--effort", "max"]
        );
        assert_eq!(
            arguments("claude", &choice(None, Some("low"))),
            ["--effort", "low"]
        );
        assert!(arguments("claude", &ModelChoice::default()).is_empty());
    }

    #[test]
    fn only_listed_models_and_their_levels_are_accepted() {
        let models = [
            ModelOption {
                id: None,
                name: "Default".into(),
                description: String::new(),
                efforts: Vec::new(),
            },
            ModelOption {
                id: Some("opus".into()),
                name: "Opus".into(),
                description: String::new(),
                efforts: vec![Effort {
                    id: "high".into(),
                    description: String::new(),
                }],
            },
        ];
        assert!(check(&models, &choice(None, None)).is_ok());
        assert!(check(&models, &choice(Some("opus"), Some("high"))).is_ok());
        assert!(check(&models, &choice(Some("opus"), Some("max"))).is_err());
        assert!(check(&models, &choice(None, Some("high"))).is_err());
        assert!(check(&models, &choice(Some("sonnet"), None)).is_err());
        assert!(requested(&json!({"model":"opus","effort":null})).is_ok());
        assert!(requested(&json!({"model":"-x"})).is_err());
        assert!(requested(&json!({"model":7})).is_err());
    }
}
