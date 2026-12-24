//! Requests to provider account APIs on behalf of the host's own sign-ins.
//! Tokens stay in zeroized buffers and sensitive headers; redirects are never
//! followed and responses are size-limited.
use super::MAX;
use anyhow::{Context, Result, bail, ensure};
use axum::{
    body::{Body, to_bytes},
    http::{HeaderValue, Method, Request, header},
};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug)]
pub(super) struct Status(pub u16);
impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP {}", self.0)
    }
}
impl std::error::Error for Status {}

/// The origin for a provider API. Tests point it at a loopback fixture;
/// anything else must be HTTPS.
pub(super) fn origin(variable: &str, default: &str) -> Result<String> {
    let Some(value) = crate::host::setting(variable) else {
        return Ok(default.into());
    };
    let parsed = url::Url::parse(&value).context("Invalid provider origin")?;
    let loopback = parsed.scheme() == "http"
        && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    ensure!(
        parsed.scheme() == "https" || loopback,
        "Provider origins must use HTTPS"
    );
    Ok(value.trim_end_matches('/').into())
}

pub(super) struct Call<'a> {
    pub method: Method,
    pub url: String,
    pub token: &'a str,
    pub headers: &'a [(&'static str, &'a str)],
    pub body: Option<Value>,
}

pub(super) async fn json(call: Call<'_>) -> Result<Value> {
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_webpki_roots(rustls::crypto::aws_lc_rs::default_provider())?
        .https_or_http()
        .enable_http1()
        .build();
    let client: Client<_, Body> = Client::builder(TokioExecutor::new()).build(connector);
    let mut bearer = zeroize::Zeroizing::new(format!("Bearer {}", call.token));
    let mut auth = HeaderValue::from_str(&bearer)?;
    auth.set_sensitive(true);
    zeroize::Zeroize::zeroize(&mut *bearer);
    let mut request = Request::builder()
        .method(call.method)
        .uri(&call.url)
        .header(header::AUTHORIZATION, auth)
        .header(header::ACCEPT, "application/json")
        .header(
            header::USER_AGENT,
            concat!("collie-server/", env!("CARGO_PKG_VERSION")),
        );
    for (name, value) in call.headers {
        request = request.header(*name, *value);
    }
    let request = match call.body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))?,
        None => request.body(Body::empty())?,
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        let response = client.request(request).await?;
        let status = response.status();
        if !status.is_success() {
            bail!(Status(status.as_u16()));
        }
        let bytes = to_bytes(Body::new(response.into_body()), MAX as usize).await?;
        Ok(serde_json::from_slice(&bytes)?)
    })
    .await
    .context("The provider did not answer in time")?
}
