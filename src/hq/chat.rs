//! Resolve the server before dispatch. Only the current Chat visit owns a receiver.
pub mod report;
use super::{Client, Worker, decode};
use crate::server_id::{local, server_of};
use anyhow::{Result, ensure};
use collie_protocol::chat::Page;
use std::{sync::mpsc, time::Duration};

pub type Pending<T = Page> = mpsc::Receiver<Result<T, String>>;
pub struct AttachmentImage {
    pub original: std::sync::Arc<[u8]>,
    pub extension: &'static str,
    pub preview: Option<crate::worker::download::Content>,
}

type Response = ureq::http::Response<ureq::Body>;

fn request<T: Send + 'static>(
    client: Client,
    url: String,
    query: Option<String>,
    read: impl FnOnce(Response) -> Result<T> + Send + 'static,
) -> Result<Pending<T>> {
    let (send, receive) = mpsc::channel();
    let failure = "Couldn’t read this conversation. Check the connection, server version and local transcript.";
    std::thread::Builder::new()
        .name("hq-chat".into())
        .spawn(move || {
            let fetch = || -> Result<T> {
                let request = client
                    .agent
                    .get(url)
                    .config()
                    .timeout_global(Some(Duration::from_secs(8)))
                    .build()
                    .header("Authorization", &client.authorization);
                let response = match query {
                    Some(query) => request.header("collie-chat-find", query).call()?,
                    None => request.call()?,
                };
                read(response)
            };
            let _ = send.send(fetch().map_err(|_| failure.to_owned()));
        })?;
    Ok(receive)
}

impl Worker {
    fn chat_url(&self, agent: &str, generation: Option<&str>) -> Result<(Client, String)> {
        let client = self.client_for(server_of(agent))?;
        let id = local(agent);
        ensure!(
            id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid chat identity"
        );
        let mut url = format!("{}/v1/agents/{id}/chat", client.origin);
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

    pub fn chat_page(&self, agent: &str, cursor: Option<(&str, u64, bool)>) -> Result<Pending> {
        let (client, mut url) = self.chat_url(agent, cursor.map(|c| c.0))?;
        if let Some((_, offset, older)) = cursor {
            let direction = if older { "before" } else { "after" };
            url.push_str(&format!("&{direction}={offset}"));
        }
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
