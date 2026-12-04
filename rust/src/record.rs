//! One URL entry as it appears in the JSONL files the Python pipeline writes.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A URL record. Known metadata fields are typed; any other keys are kept in
/// `extra` so a read-then-write round trip does not drop data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UrlRecord {
    pub url: String,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_hash: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,

    /// Crawl depth. Missing depth is treated as 999 when choosing a merge winner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<i64>,

    /// ISO-8601 style timestamp; merging keeps the lexically smallest value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovered_at: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<String>>,

    /// Set by merging: sorted, de-duplicated URL fragments seen for this URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fragments: Option<Vec<String>>,

    /// Set by merging: how many input records were combined into this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_count: Option<usize>,

    /// Set by merging: the original URLs (with fragments) that were combined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_urls: Option<Vec<String>>,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl UrlRecord {
    /// A record with only a URL set, useful for tests and callers that build input by hand.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            url_hash: None,
            content_type: None,
            title: None,
            depth: None,
            discovered_at: None,
            links: None,
            fragments: None,
            merged_count: None,
            source_urls: None,
            extra: Map::new(),
        }
    }
}
