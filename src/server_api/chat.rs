//! Resolve the server before dispatch. Only the current Chat visit owns a receiver.
pub mod report;
use super::{Client, Worker, decode};
use crate::server_id::{local, server_of};
use anyhow::{Result, ensure};
use collie_protocol::chat::Page;
use std::{sync::mpsc, time::Duration};

pub type Pending<T = Page> = mpsc::Receiver<Result<T, String>>;
#[cfg(feature = "client")]
pub struct AttachmentImage {
    pub original: std::sync::Arc<[u8]>,
    pub extension: &'static str,
    pub preview: Option<crate::worker::download::Content>,
}

type Response = ureq::http::Response<ureq::Body>;

type Wake = std::sync::Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Options {
    compact: bool,
    watch: Option<tokio::sync::SemaphorePermit<'static>>,
    wake: Option<Wake>,
}

fn request<T: Send + 'static>(
    client: Client,
    url: String,
    query: Option<String>,
    read: impl FnOnce(Response) -> Result<T> + Send + 'static,
) -> Result<Pending<T>> {
    fetch(client, url, query, Options::default(), read)
}

fn fetch<T: Send + 'static>(
    client: Client,
    url: String,
    query: Option<String>,
    options: Options,
    read: impl FnOnce(Response) -> Result<T> + Send + 'static,
) -> Result<Pending<T>> {
    let (send, receive) = mpsc::channel();
    let failure = "Couldn’t read this conversation. Check the connection, server version and local transcript.";
    std::thread::Builder::new()
        .name("server-chat".into())
        .spawn(move || {
            let _permit = options.watch;
            let wait = _permit.is_some();
            let fetch = || -> Result<T> {
                let request = client
                    .agent
                    .get(url)
                    .config()
                    .timeout_global(Some(Duration::from_secs(if wait { 28 } else { 8 })))
                    .build()
                    .header("Authorization", &client.authorization);
                let request = if options.compact { request.header("collie-chat-compact", "1") } else { request };
                let request = if wait { request.header("collie-chat-wait", "1") } else { request };
                let response = match query {
                    Some(query) => request.header("collie-chat-find", query).call()?,
                    None => request.call()?,
                };
                read(response)
            };
            if send.send(fetch().map_err(|_| failure.to_owned())).is_ok()
                && let Some(wake) = options.wake { wake(); }
        })?;
    Ok(receive)
}

/// Keep the server's own explanation, unlike transcript reads.
fn exchange<R: serde::de::DeserializeOwned, T: Send + 'static>(
    client: Client,
    url: String,
    body: Option<serde_json::Value>,
    timeout: Duration,
    finish: impl FnOnce(R) -> Result<T> + Send + 'static,
) -> Result<Pending<T>> {
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new().name("server-model".into()).spawn(move || {
        let run = || -> Result<T> {
            let response = match body {
                Some(body) => client.agent.post(url).config().timeout_global(Some(timeout))
                    .http_status_as_error(false).build()
                    .header("Authorization", &client.authorization).send_json(body)?,
                None => client.agent.get(url).config().timeout_global(Some(timeout))
                    .http_status_as_error(false).build()
                    .header("Authorization", &client.authorization).call()?,
            };
            if response.status() == ureq::http::StatusCode::NOT_FOUND {
                anyhow::bail!("Model choices need a newer Collie Server, or this conversation has ended.");
            }
            finish(decode(response, 256 * 1024)?)
        };
        let _ = send.send(run().map_err(|e| {
            if e.downcast_ref::<ureq::Error>().is_some() {
                "Couldn’t reach Collie Server. Check your connection.".to_owned()
            } else {
                e.to_string()
            }
        }));
    })?;
    Ok(receive)
}

impl Worker {
    fn agent_endpoint(&self, agent: &str, endpoint: &str) -> Result<(Client, String)> {
        let client = self.client_for(server_of(agent))?;
        let id = local(agent);
        ensure!(
            id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid chat identity"
        );
        let url = format!("{}/v1/agents/{id}/{endpoint}", client.origin);
        Ok((client, url))
    }

    fn chat_url(&self, agent: &str, generation: Option<&str>) -> Result<(Client, String)> {
        let (client, mut url) = self.agent_endpoint(agent, "chat")?;
        if let Some(generation) = generation {
            ensure!(
                generation.len() == 24 && generation.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid chat cursor"
            );
            url.push_str(&format!("?generation={generation}"));
        }
        Ok((client, url))
    }

    #[cfg(feature = "client")]
    pub fn chat_thumbnail(
        &self,
        agent: &str,
        generation: &str,
        offset: u64,
        index: u8,
    ) -> Result<Pending<crate::worker::download::Content>> {
        let (client, url) = self.chat_url(agent, Some(generation))?;
        request(
            client,
            format!("{url}&image={offset}&part={index}&thumbnail=1"),
            None,
            |mut response| {
                let bytes = response
                    .body_mut()
                    .with_config()
                    .limit(256 * 1024)
                    .read_to_vec()?;
                crate::worker::download::decode(&bytes)
            },
        )
    }

    pub fn chat_detail(
        &self,
        agent: &str,
        generation: &str,
        offset: u64,
        index: u32,
    ) -> Result<Pending<String>> {
        let (client, url) = self.chat_url(agent, Some(generation))?;
        request(
            client,
            format!("{url}&detail={offset}&part={index}"),
            None,
            |mut response| {
                Ok(String::from_utf8(
                    response
                        .body_mut()
                        .with_config()
                        .limit(8 * 1024 * 1024)
                        .read_to_vec()?,
                )?)
            },
        )
    }

    /// Only the main transcript opts into compact results. Explicit lookups
    /// and searches keep the full projection, including on older servers.
    pub fn transcript(&self, agent: &str, cursor: Option<(&str, u64, bool)>, wait: bool,
        wake: Option<Wake>) -> Result<Pending<(Page, bool)>> {
        // Navigating away drops the receiver. Bound abandoned blocking reads.
        static WATCHES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
        let watch = wait.then(|| WATCHES.try_acquire().ok()).flatten();
        let url = self.page_url(agent, cursor)?;
        fetch(url.0, url.1, None, Options { compact: true, watch, wake }, move |response| {
            let waited = response.headers().get("collie-chat-wait").is_some_and(|v| v == "1");
            let available = !wait && response.headers().contains_key("collie-chat-watch");
            Ok((decode(response, 2 * 1024 * 1024)?, waited || available))
        })
    }

    fn page_url(&self, agent: &str, cursor: Option<(&str, u64, bool)>) -> Result<(Client, String)> {
        let (client, mut url) = self.chat_url(agent, cursor.map(|c| c.0))?;
        if let Some((_, offset, older)) = cursor {
            let direction = if older { "before" } else { "after" };
            url.push_str(&format!("&{direction}={offset}"));
        }
        Ok((client, url))
    }

    pub fn completions(&self, agent: &str) -> Result<Pending<Vec<collie_protocol::chat::Completion>>> {
        let (client, url) = self.agent_endpoint(agent, "completions")?;
        request(client, url, None, |response| decode(response, 1024 * 1024))
    }

    /// The models the provider lists for this conversation, and its saved choice.
    pub fn models(&self, agent: &str) -> Result<Pending<collie_protocol::chat::ModelCatalog>> {
        let (client, url) = self.agent_endpoint(agent, "models")?;
        exchange(client, url, None, Duration::from_secs(10), Ok)
    }

    /// The context limit Claude reports for the model a conversation runs.
    pub fn context_window(&self, agent: &str, model: &str)
        -> Result<Pending<collie_protocol::chat::ContextWindow>> {
        ensure!(collie_protocol::chat::model_value(model), "Invalid model");
        let (client, url) = self.agent_endpoint(agent, "context-window")?;
        exchange(client, format!("{url}?model={model}"), None, Duration::from_secs(15), Ok)
    }

    /// Save the choice and restart the conversation with it. Returns the
    /// replacement terminal.
    pub fn choose_model(&self, agent: &str, choice: &collie_protocol::chat::ModelChoice)
        -> Result<Pending<crate::backend::Target>> {
        let (client, url) = self.agent_endpoint(agent, "model")?;
        let server = client.server.clone();
        exchange(client, url, Some(serde_json::to_value(choice)?), Duration::from_secs(45),
            move |target| Ok(super::servers::qualified_target(&server, target)))
    }

    pub fn chat_page(&self, agent: &str, cursor: Option<(&str, u64, bool)>) -> Result<Pending> {
        let (client, url) = self.page_url(agent, cursor)?;
        request(client, url, None, |response| {
            decode(response, 2 * 1024 * 1024)
        })
    }

    pub fn chat_index(
        &self,
        agent: &str,
        generation: &str,
        before: Option<u64>,
        mode: &str,
        query: &str,
    ) -> Result<Pending> {
        use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
        ensure!(matches!(
            mode,
            "prompts" | "changes" | "agents" | "find" | "output"
        ));
        let (client, mut url) = self.chat_url(agent, Some(generation))?;
        url.push_str(&format!("&index={mode}"));
        if let Some(end) = before {
            url.push_str(&format!("&before={end}"));
        }
        let filter = matches!(mode, "find" | "output")
            .then(|| utf8_percent_encode(query, NON_ALPHANUMERIC).to_string());
        request(client, url, filter, |response| {
            decode(response, 2 * 1024 * 1024)
        })
    }

    #[cfg(feature = "client")]
    pub fn chat_image(
        &self,
        agent: &str,
        generation: &str,
        offset: u64,
        index: u8,
    ) -> Result<Pending<AttachmentImage>> {
        let (client, url) = self.chat_url(agent, Some(generation))?;
        request(
            client,
            format!("{url}&image={offset}&part={index}"),
            None,
            |mut response| {
                let bytes = response
                    .body_mut()
                    .with_config()
                    .limit(4 * 1024 * 1024)
                    .read_to_vec()?;
                let extension = match image::guess_format(&bytes)? {
                    image::ImageFormat::Png => "png",
                    image::ImageFormat::Jpeg => "jpg",
                    _ => anyhow::bail!("Unsupported attachment"),
                };
                // An image can exceed the decoder's dimension limit yet still
                // be safe to download. Never export the scaled preview.
                Ok(AttachmentImage {
                    preview: crate::worker::download::decode(&bytes).ok(),
                    original: bytes.into(),
                    extension,
                })
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Permission {
    pub question: String,
    pub tool: String,
    pub input: String,
}

impl Worker {
    pub fn chat_permission(
        &self,
        agent: &str,
        question: Option<&str>,
        action: &'static str,
    ) -> Result<Pending<Option<Permission>>> {
        let server = server_of(agent);
        let (client, _) = self.chat_url(agent, None)?;
        if let Some(q) = question {
            ensure!(
                server_of(q) == server && super::token_valid(local(q), 32),
                "Invalid permission owner"
            );
        }
        let question = question.unwrap_or_default().to_owned();
        let payload =
            serde_json::json!({"agent":local(agent),"question":local(&question),"action":action});
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("chat-permission".into())
            .spawn(move || {
                let send = || -> Result<Option<Permission>> {
                    let response: serde_json::Value = client.post_json_with_timeout(
                        "/v1/chat/permission",
                        Some(payload),
                        Duration::from_secs(4),
                    )?;
                    if action != "watch" || question.is_empty() {
                        return Ok(None);
                    }
                    ensure!(
                        response["question"] == local(&question) && response["input"].is_object()
                    );
                    let tool = response["tool"].as_str().unwrap_or_default().to_owned();
                    let input = serde_json::to_string_pretty(&response["input"])?;
                    Ok(Some(Permission {
                        question,
                        tool,
                        input,
                    }))
                };
                let _ = tx.send(
                    send()
                        .map_err(|_| "Permission no longer available. Check Terminal.".to_owned()),
                );
            })?;
        Ok(rx)
    }
}
