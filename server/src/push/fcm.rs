//! Keep OAuth and delivery on fixed Google endpoints. Neither credentials
//! nor provider error bodies are suitable for service logs.
use super::{Outcome, Sender};
use anyhow::{Context, Result, ensure};
use axum::{
    body::{Body, to_bytes},
    http::{HeaderValue, Request, header},
};
use gcp_auth::{CustomServiceAccount, TokenProvider};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use serde_json::Value;
use std::{fs, io::Read, os::unix::fs::OpenOptionsExt, path::Path};
use zeroize::Zeroizing;

const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";

pub struct Firebase {
    account: CustomServiceAccount,
    endpoint: String,
    client: Client<HttpsConnector<HttpConnector>, Body>,
}

impl Firebase {
    pub fn load(path: &Path) -> Result<(String, Self)> {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        ensure!(
            file.metadata()?.is_file(),
            "Expected a service account file"
        );
        let mut raw = Zeroizing::new(String::new());
        file.take(65537).read_to_string(&mut raw)?;
        ensure!(raw.len() <= 65536, "Service account file too large");
        let parsed: Value = serde_json::from_str(&raw)?;
        ensure!(
            parsed["type"] == "service_account"
                && matches!(
                    parsed["token_uri"].as_str(),
                    Some(
                        "https://oauth2.googleapis.com/token"
                            | "https://accounts.google.com/o/oauth2/token"
                            | "https://www.googleapis.com/oauth2/v4/token"
                    )
                ),
            "Invalid service account"
        );
        let account = CustomServiceAccount::from_json(&raw)?;
        let project = account
            .project_id()
            .context("Missing Firebase project")?
            .to_owned();
        ensure!(
            !project.is_empty()
                && project.len() <= 128
                && project
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-.:".contains(&b)),
            "Invalid Firebase project"
        );
        let endpoint = format!("https://fcm.googleapis.com/v1/projects/{project}/messages:send");
        let connector = HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(rustls::crypto::aws_lc_rs::default_provider())?
            .https_only()
            .enable_http1()
            .build();
        let client = Client::builder(TokioExecutor::new()).build(connector);
        Ok((
            project,
            Self {
                account,
                endpoint,
                client,
            },
        ))
    }
}

#[async_trait::async_trait]
impl Sender for Firebase {
    async fn send(&self, message: Value) -> Result<Outcome> {
        let token = self.account.token(&[SCOPE]).await?;
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", token.as_str()))?;
        auth.set_sensitive(true);
        let request = Request::post(&self.endpoint)
            .header(header::AUTHORIZATION, auth)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&message)?))?;
        let response = self.client.request(request).await?;
        let status = response.status().as_u16();
        // A 200 is already an acknowledgement. Don't retry on a truncated
        // receipt. Read enough of error responses to classify dead tokens.
        if status != 404 {
            return classify(status, &[]);
        }
        let body = to_bytes(Body::new(response.into_body()), 65536)
            .await
            .unwrap_or_default();
        classify(status, &body)
    }
}

fn classify(status: u16, body: &[u8]) -> Result<Outcome> {
    if status == 200 {
        return Ok(Outcome::Accepted);
    }
    if status == 404
        && let Ok(error) = serde_json::from_slice::<Value>(body)
        && error["error"]["details"]
            .as_array()
            .is_some_and(|list| list.iter().any(|d| d["errorCode"] == "UNREGISTERED"))
    {
        return Ok(Outcome::Unregistered);
    }
    anyhow::bail!("FCM rejected delivery")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retire_only_an_explicitly_unregistered_token() {
        let missing = br#"{"error":{"details":[{"errorCode":"UNREGISTERED"}]}}"#;
        assert_eq!(classify(404, missing).unwrap(), Outcome::Unregistered);
        assert_eq!(classify(200, b"").unwrap(), Outcome::Accepted);
        assert!(classify(404, b"{}").is_err());
        for status in [302, 400, 401, 403, 429, 500, 503] {
            assert!(classify(status, missing).is_err());
        }
    }
}
