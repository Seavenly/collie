//! Provider-independent, visible transcript events. Offsets are stable within one generation.
use serde::{Deserialize, Serialize};

/// A live Claude session before its first transcript. Fits the normal cursor format.
pub const PENDING_GENERATION: &str = "000000000000000000000000";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    User,
    Assistant,
    Progress,
    Tool,
    Result,
    Plan,
    Patch,
    Agent,
    Notice,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub offset: u64,
    pub index: u32,
    pub kind: Kind,
    pub title: String,
    pub text: String,
    pub time: String,
    pub call: String,
    pub failed: bool,
    #[serde(default)]
    pub images: u8,
    /// A completed operation reported separately from the enclosing tool call.
    #[serde(default)]
    pub recorded: bool,
    /// A compact successful output that fits the normal inline detail budget.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preview: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Page {
    pub generation: String,
    pub start: u64,
    pub end: u64,
    pub newer: bool,
    #[serde(default)]
    pub source_end: u64,
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub usage: Usage,
}

/// Context is the provider's latest observed input, never a cumulative bill.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Usage {
    pub model: Option<String>,
    pub tokens: Option<u64>,
    pub window: Option<u64>,
    /// The effort the latest reply ran at, when the provider records it.
    #[serde(default)]
    pub effort: Option<String>,
}

/// The context limit the provider reports for one model.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextWindow {
    pub window: u64,
}

// Terminal paste places the reference before the caption. Chat appends it.
// On a later visit only recover complete Collie upload tokens at either edge.
// Parsing a reference does not grant access to the corresponding file.
fn upload_path(token: &str) -> Option<&str> {
    let path = token
        .strip_prefix('\'')
        .and_then(|t| t.strip_suffix('\''))
        .unwrap_or(token);
    let (root, name) = path.rsplit_once("/clipboard-images/collie-")?;
    let id = if let Some(file) = name.strip_prefix("file-") {
        let (id, extension) = file.split_once('.')?;
        if !(1..=12).contains(&extension.len())
            || !extension.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return None;
        }
        id
    } else {
        name.strip_prefix("image-")?.strip_suffix(".png")?
    };
    (root.starts_with('/')
        && !root.split('/').any(|part| matches!(part, "." | ".."))
        && !root.contains(char::is_control)
        && id.len() == 32
        && id.bytes().all(|c| c.is_ascii_hexdigit()))
    .then_some(path)
}

pub fn upload_references(mut text: &str) -> (&str, Vec<&str>) {
    let mut images = Vec::new();
    if !text.contains("/clipboard-images/collie-") {
        return (text, images);
    }
    while images.len() < 24 {
        let trimmed = text.trim_start();
        let token = trimmed.split_whitespace().next().unwrap_or("");
        let Some(path) = upload_path(token.trim_end_matches('.')) else {
            break;
        };
        images.push(path);
        text = trimmed[token.len()..].trim_start();
    }
    let first = images.len();
    while images.len() < 24 {
        let Some(token) = text.split_whitespace().next_back() else {
            break;
        };
        let Some(path) = upload_path(token) else {
            break;
        };
        let Some(body) = text.strip_suffix(token) else {
            break;
        };
        if body.trim_end().ends_with(':') || body.starts_with('>') {
            break;
        }
        images.push(path);
        text = body.trim_end();
    }
    images[first..].reverse();
    (text, images)
}

/// Names exclude the provider-specific trigger. No skill bodies or local paths.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Completion {
    pub name: String,
    pub description: String,
}

pub fn completion_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && !name.starts_with("__")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

/// A model the provider offers this conversation. `id` None is the
/// provider's own default, launched without a model flag.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelOption {
    pub id: Option<String>,
    pub name: String,
    pub description: String,
    pub efforts: Vec<Effort>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Effort {
    pub id: String,
    pub description: String,
}

/// What Collie passes when it resumes the conversation. None leaves the
/// provider's configured value in place.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelChoice {
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelCatalog {
    pub models: Vec<ModelOption>,
    pub choice: ModelChoice,
}

/// Model and effort names become launch arguments. Allow only the
/// characters provider names use, including Claude's `[1m]` suffix.
pub fn model_value(value: &str) -> bool {
    !value.is_empty() && value.len() <= 96 && !value.starts_with('-')
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.:[]".contains(&b))
}

/// The label a user sees for an effort id.
pub fn effort_label(id: &str) -> String {
    match id {
        "xhigh" => "xHigh".into(),
        _ => {
            let mut chars = id.chars();
            chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
    }
}
