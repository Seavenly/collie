//! Confirm only a freshly reconstructed plan. Retransmitting the same
//! confirmation can read the job id even after the terminals disappear.
use super::{RUN_SECONDS, execute, plan::Plan};
use crate::{Service, attention::Feed, commands, host, snapshot};
use anyhow::{Context, Result, ensure};
use aws_lc_rs::hmac;
use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::Instant,
};
use subtle::ConstantTimeEq;

const EXPIRED: &str = "The cleanup preview expired or the task changed. Check the current plan.";
const PREVIEW_SECONDS: u64 = 120;

struct Accepted {
    request: Value,
    id: String,
    at: Instant,
}
pub(crate) struct Runs {
    secret: hmac::Key,
    epoch: Instant,
    submissions: Mutex<BTreeMap<String, Accepted>>,
}
impl Runs {
    pub fn new() -> Result<Self> {
        let mut key = [0; 32];
        getrandom::fill(&mut key)?;
        Ok(Self {
            secret: hmac::Key::new(hmac::HMAC_SHA256, &key),
            epoch: Instant::now(),
            submissions: Default::default(),
        })
    }
    fn sign(&self, plan: &Plan, deadline: u64) -> Result<String> {
        let signature = hmac::sign(&self.secret, &serde_json::to_vec(&(deadline, plan))?);
        let hex: String = signature
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok(format!("{deadline}.{hex}"))
    }
    fn validate(&self, plan: &Plan, receipt: &str) -> Result<()> {
        let now = self.epoch.elapsed().as_secs();
        let deadline = receipt
            .split_once('.')
            .and_then(|(s, _)| s.parse::<u64>().ok())
            .context(EXPIRED)?;
        ensure!(
            (now..=now + PREVIEW_SECONDS).contains(&deadline)
                && bool::from(
                    self.sign(plan, deadline)?
                        .as_bytes()
                        .ct_eq(receipt.as_bytes())
                ),
            EXPIRED
        );
        Ok(())
    }
    fn submit(&self, service: &Service, feed: Feed, data: Value) -> Result<Value> {
        let receipt = data["receipt"]
            .as_str()
            .filter(|s| s.len() <= 80)
            .context("Open the cleanup preview before running it.")?
            .to_owned();
        let mut accepted = self
            .submissions
            .lock()
            .map_err(|_| anyhow::anyhow!("Cleanup unavailable."))?;
        accepted.retain(|_, r| r.at.elapsed().as_secs() < RUN_SECONDS as u64);
        if let Some(prior) = accepted.get(&receipt) {
            ensure!(
                prior.request == data,
                "That preview was used with different cleanup choices."
            );
            return Ok(json!({"id":prior.id}));
        }
        let plan = Plan::resolve(&service.root, &data)?;
        self.validate(&plan, &receipt)?;
        let selected = choices(&plan, &data)?;
        let id = host::random_hex::<16>()?;
        execute::start(service.clone(), feed, plan, selected, id.clone())?;
        accepted.insert(
            receipt,
            Accepted {
                request: data,
                id: id.clone(),
                at: Instant::now(),
            },
        );
        Ok(json!({"id":id}))
    }
}

fn choices(plan: &Plan, data: &Value) -> Result<BTreeSet<String>> {
    let steps: BTreeMap<_, _> = plan.body.steps.iter().map(|s| (s.id.as_str(), s)).collect();
    let check = |name: &str| -> Result<BTreeSet<String>> {
        let invalid = "Choose steps from the current cleanup preview.";
        let values = data[name].as_array().context(invalid)?;
        let mut set = BTreeSet::new();
        for value in values {
            let id = value.as_str().context(invalid)?;
            ensure!(steps.contains_key(id) && set.insert(id.to_owned()), invalid);
        }
        Ok(set)
    };
    let mut selected = check("steps")?;
    let confirmed = check("confirmed")?;
    if plan.archived_at.is_none() {
        ensure!(
            selected.contains("stop"),
            "Closing this task requires stopping its listed terminals."
        );
        if plan.owner.is_some() {
            selected.insert("archive".into());
        }
    } else {
        ensure!(
            !selected.is_empty(),
            "Choose a worktree or review to clean up."
        );
    }
    ensure!(
        selected.iter().all(|s| steps[s.as_str()].available),
        "A selected cleanup step is unavailable."
    );
    let required = selected
        .iter()
        .filter(|s| steps[s.as_str()].confirmation)
        .cloned()
        .collect::<BTreeSet<_>>();
    ensure!(
        confirmed == required,
        "Confirm each worktree or review with an incomplete usage check."
    );
    Ok(selected)
}

pub(crate) async fn post(
    service: Service,
    feed: Feed,
    request: Request,
) -> Result<Response, StatusCode> {
    if !snapshot::authorized(request.headers(), &service.authorization) {
        return Err(StatusCode::NOT_FOUND);
    }
    let start = request.uri().path().ends_with("/start");
    let data = match commands::read_object(request).await {
        Ok(v) => v,
        Err(response) => return Ok(response),
    };
    let result = tokio::task::spawn_blocking(move || {
        if start {
            return service.cleanups.submit(&service, feed, data);
        }
        let plan = Plan::resolve(&service.root, &data)?;
        let mut value = serde_json::to_value(&plan.body)?;
        value["receipt"] = service
            .cleanups
            .sign(
                &plan,
                service.cleanups.epoch.elapsed().as_secs() + PREVIEW_SECONDS,
            )?
            .into();
        Ok(value)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => snapshot::error(StatusCode::CONFLICT, &e.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::plan::Step;
    #[test]
    fn receipts_bind_generation_server_and_expiration() -> Result<()> {
        let mut plan = Plan {
            archived_at: Some(12),
            ..Default::default()
        };
        let mut runs = Runs::new()?;
        let receipt = runs.sign(&plan, PREVIEW_SECONDS)?;
        runs.validate(&plan, &receipt)?;
        assert!(Runs::new()?.validate(&plan, &receipt).is_err());
        plan.archived_at = Some(13);
        assert!(runs.validate(&plan, &receipt).is_err());
        plan.archived_at = Some(12);
        runs.epoch -= std::time::Duration::from_secs(PREVIEW_SECONDS + 1);
        assert!(runs.validate(&plan, &receipt).is_err());
        Ok(())
    }

    #[test]
    fn ambiguous_or_incomplete_choices_cannot_start() {
        let mut plan = Plan {
            owner: Some("agent".into()),
            ..Default::default()
        };
        plan.body.steps = vec![
            Step::new("stop", "stop", "", ""),
            Step::new("archive", "archive", "", ""),
            Step::new("held", "worktree", "", "").assess(&["busy".into()], &[]),
            Step::new("unknown", "review", "", "").assess(&[], &["incomplete".into()]),
        ];
        for invalid in [
            json!([]),
            json!(["stop", "stop"]),
            json!(["stop", "unknown"]),
            json!(["stop", "held"]),
            json!(["stop", false]),
            json!(["stop", "other"]),
        ] {
            assert!(choices(&plan, &json!({"steps":invalid,"confirmed":[]})).is_err());
        }
        let mut request = json!({"steps":["stop","unknown"],"confirmed":["unknown"]});
        assert!(choices(&plan, &request).unwrap().contains("archive"));
        request["confirmed"] = json!(["stop", "unknown"]);
        assert!(choices(&plan, &request).is_err());
    }
}
