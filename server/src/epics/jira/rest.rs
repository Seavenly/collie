//! Build each request for the validated origin. Never follow redirects.
use super::{LIMIT, Rows, key};
use crate::host;
use anyhow::{Context, Result, ensure};
use axum::{
    body::{Body, to_bytes},
    http::{HeaderValue, Request, header},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use serde_json::Value;
use std::{
    collections::HashSet, fs, io::Read, os::unix::fs::OpenOptionsExt, path::PathBuf, time::Duration,
};
use zeroize::Zeroizing;

#[derive(Debug)]
pub(crate) struct HttpError(pub u16);
impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Jira returned HTTP {}", self.0)
    }
}
impl std::error::Error for HttpError {}

pub(super) struct Cloud {
    client: Client<HttpsConnector<HttpConnector>, Body>,
    origin: String,
    email: String,
    token: PathBuf,
}
impl Cloud {
    pub fn new(origin: &str, email: String, token: PathBuf) -> Result<Self> {
        let token = if let Ok(path) = token.strip_prefix("~") {
            host::home()?.join(path)
        } else {
            token
        };
        let connector = HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(rustls::crypto::aws_lc_rs::default_provider())?
            .https_only()
            .enable_http1()
            .build();
        Ok(Self {
            origin: origin.into(),
            email,
            token,
            client: Client::builder(TokioExecutor::new()).build(connector),
        })
    }
    fn request(&self, path: &str, params: &[(&str, &str)]) -> Result<Request<Body>> {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&self.token)?;
        ensure!(file.metadata()?.is_file(), "Invalid token file");
        let mut token = Zeroizing::new(Vec::new());
        file.take(4097).read_to_end(&mut token)?;
        let token = token.trim_ascii();
        ensure!(!token.is_empty() && token.len() <= 4096, "Invalid token");
        let mut raw = Zeroizing::new(self.email.as_bytes().to_vec());
        raw.push(b':');
        raw.extend_from_slice(token);
        let mut basic = Zeroizing::new(String::from("Basic "));
        STANDARD.encode_string(raw, &mut basic);
        let mut auth = HeaderValue::from_str(&basic)?;
        auth.set_sensitive(true);
        let query = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(params.iter().copied())
            .finish();
        Ok(Request::get(format!("{}{path}?{query}", self.origin))
            .header(header::AUTHORIZATION, auth)
            .header(header::ACCEPT, "application/json")
            .body(Body::empty())?)
    }
    pub async fn get(&self, path: &str, params: &[(&str, &str)]) -> Result<Value> {
        tokio::time::timeout(Duration::from_secs(7), async {
            let response = self.client.request(self.request(path, params)?).await?;
            if !response.status().is_success() {
                return Err(HttpError(response.status().as_u16()).into());
            }
            let bytes = to_bytes(Body::new(response.into_body()), LIMIT as usize).await?;
            Ok(serde_json::from_slice(&bytes)?)
        })
        .await?
    }

    pub(super) async fn post(&self, path: &str, payload: &Value) -> Result<()> {
        let mut request = self.request(path, &[])?;
        *request.method_mut() = axum::http::Method::POST;
        request.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        *request.body_mut() = Body::from(serde_json::to_vec(payload)?);
        let response =
            tokio::time::timeout(Duration::from_secs(15), self.client.request(request)).await??;
        if !response.status().is_success() {
            return Err(HttpError(response.status().as_u16()).into());
        }
        Ok(())
    }

    pub async fn search(&self, jql: &str, summary: bool) -> Result<Rows> {
        self.search_fields(
            jql,
            if summary {
                "summary"
            } else {
                "summary,status,labels,issuelinks"
            },
        )
        .await
    }

    pub(super) async fn search_fields(&self, jql: &str, fields: &str) -> Result<Rows> {
        let mut pages = Pages::default();
        loop {
            let mut params = vec![("fields", fields), ("jql", jql), ("maxResults", "100")];
            if !pages.cursor.is_empty() {
                params.push(("nextPageToken", &pages.cursor));
            }
            let page = self.get("/rest/api/3/search/jql", &params).await?;
            if !pages.append(page)? {
                return Ok(pages.rows);
            }
        }
    }
}

#[derive(Default)]
struct Pages {
    rows: Rows,
    cursors: HashSet<String>,
    cursor: String,
}
impl Pages {
    fn append(&mut self, page: Value) -> Result<bool> {
        for row in page["issues"].as_array().context("Invalid issues")? {
            if let Some(id) = key(row) {
                let mut ranked = row.clone();
                ranked["position"] = self.rows.len().into();
                self.rows.insert(id, ranked);
            }
        }
        ensure!(self.rows.len() <= 500, "Too many issues");
        if page["nextPageToken"].is_null() || page["nextPageToken"] == "" {
            return Ok(false);
        }
        self.cursor = page["nextPageToken"]
            .as_str()
            .context("Invalid cursor")?
            .into();
        ensure!(
            self.cursor.len() <= 2048 && self.cursors.insert(self.cursor.clone()),
            "Invalid page token"
        );

        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn fixed_origin_and_rotated_credentials() -> Result<()> {
        use super::super::site;
        for invalid in [
            "http://example.atlassian.net",
            "https://example.atlassian.net.evil.test",
            "https://user@example.atlassian.net",
            "https://example.atlassian.net/?x",
            "https://example.atlassian.net:8443",
            "https://example.atlassian.net/other",
        ] {
            assert!(site(invalid).is_err());
        }
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("token");
        let cloud = Cloud::new(
            &site("https://fixture.atlassian.net/")?,
            "fixture".into(),
            path.clone(),
        )?;
        for value in ["one", "two"] {
            fs::write(&path, format!("{value}\n"))?;
            let request =
                cloud.request("/rest/api/3/search/jql", &[("jql", "key in (A-2, A-3)")])?;
            assert_eq!(request.uri().host(), Some("fixture.atlassian.net"));
            assert_eq!(request.uri().query(), Some("jql=key+in+%28A-2%2C+A-3%29"));
            let auth = &request.headers()[header::AUTHORIZATION];
            assert!(auth.is_sensitive());
            assert_eq!(
                auth,
                format!("Basic {}", STANDARD.encode(format!("fixture:{value}"))).as_str()
            );
        }
        fs::write(&path, vec![b'a'; 4097])?;
        assert!(cloud.request("/", &[]).is_err());
        Ok(())
    }

    #[test]
    fn pages_require_unique_cursors_and_bounded_issue_counts() -> Result<()> {
        let mut pages = Pages::default();
        let page = json!({"issues":[{"key":"TASK-1"},{"key":"INVALID"}],"nextPageToken":"more"});
        assert!(pages.append(page.clone())?);
        assert_eq!(pages.rows.len(), 1);
        assert!(pages.append(page).is_err());
        assert!(!pages.append(json!({"issues":[{"key":"TASK-2"}]}))?);
        assert_eq!(pages.rows.len(), 2);
        assert!(
            pages
                .append(json!({"issues":[],"nextPageToken":true}))
                .is_err()
        );
        let issues = (1..=501)
            .map(|n| json!({"key":format!("TASK-{n}")}))
            .collect::<Vec<_>>();
        assert!(pages.append(json!({"issues":issues})).is_err());
        Ok(())
    }
}
