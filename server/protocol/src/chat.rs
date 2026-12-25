//! Provider-independent, visible transcript events. Offsets are stable within one generation.
use serde::{Deserialize, Serialize};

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
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    pub model: Option<String>,
    pub tokens: Option<u64>,
    pub window: Option<u64>,
}
