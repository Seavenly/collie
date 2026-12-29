use super::{
    Worker, decode,
    task_cleanup::{Pending, request},
};
use serde_json::Value;
use std::time::Duration;

impl Worker {
    pub fn supports_flock(&self, host: &str) -> bool {
        self.client_for(host)
            .is_ok_and(|c| c.topics.flock.load(std::sync::atomic::Ordering::Relaxed))
    }
    pub fn supports_workflows(&self, host: &str) -> bool {
        self.client_for(host).is_ok_and(|client| {
            client
                .topics
                .workflows
                .load(std::sync::atomic::Ordering::Relaxed)
        })
    }

    pub fn trail_report(
        &self,
        host: &str,
        id: String,
    ) -> anyhow::Result<Pending<crate::worker::download::HtmlPage>> {
        request(self.client_for(host)?, move |client| {
            let query = serde_json::json!({"action":"trails_report", "id":id});
            let response = client.post("/v1/workflows", Some(query), Duration::from_secs(30))?;
            let value: Value = decode(response, 3 * 1024 * 1024)?;
            anyhow::ensure!(value["id"] == id, "Review report unavailable");
            let html = value["html"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("Review report unavailable"))?;
            crate::worker::download::HtmlPage::stage(html.as_bytes())
        })
    }

    pub fn workflow(&self, host: &str, query: Value) -> anyhow::Result<Pending<Value>> {
        request(self.client_for(host)?, move |client| {
            let response = client.post("/v1/workflows", Some(query), Duration::from_secs(100))?;
            let value: Value = decode(response, 3 * 1024 * 1024)?;
            if let Some(error) = value["error"].as_str().filter(|_| value["id"].is_null()) {
                anyhow::bail!("{error}")
            }
            Ok(value)
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Progress {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub waiting: bool,
    pub count: usize,
    pub title: String,
}

impl Progress {
    pub fn is_proposal(&self) -> bool {
        self.id.starts_with("proposal-") || self.id.starts_with("flock-plan-")
    }

    pub fn action_label(&self) -> &str {
        if self.is_proposal() {
            "Review trail plan"
        } else {
            &self.title
        }
    }

    pub fn awaiting_approval(&self) -> bool {
        self.waiting || self.is_proposal()
    }
}
