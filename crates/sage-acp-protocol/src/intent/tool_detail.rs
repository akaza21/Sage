use serde::{Deserialize, Serialize};

use sage_core::limits::COMMAND_RESOURCE_LIMIT;

use super::{FileChangeOperation, SafeResourceLocation};
use crate::contract::{BoundedVec, RequiredText, SafeText};

pub const MAX_WEB_SOURCES: usize = 16;

/// Distinguishes Codex/harness commentary messages from final answers on `Text` items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextPhase {
    Commentary,
    FinalAnswer,
}

/// One structured web search citation returned by a harness tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSource {
    pub title: SafeText<256>,
    pub url: RequiredText<2048>,
    pub domain: SafeText<128>,
}

impl WebSource {
    /// Builds a bounded `WebSource` from an optional title and an `http(s)` URL,
    /// deriving `domain` from the URL host and falling back to `domain` when `title` is empty.
    pub fn from_parts(title: Option<&str>, url: &str) -> Option<Self> {
        let url_trimmed = url.trim();
        if !(url_trimmed.starts_with("http://") || url_trimmed.starts_with("https://")) {
            return None;
        }
        let domain_raw = extract_url_domain(url_trimmed).unwrap_or(url_trimmed);
        let title_raw = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(domain_raw);
        let title = SafeText::new("webTitle", clip_clean_text(title_raw, 256)?).ok()?;
        let url = RequiredText::new("webUrl", clip_clean_text(url_trimmed, 2048)?).ok()?;
        let domain = SafeText::new("webDomain", clip_clean_text(domain_raw, 128)?).ok()?;
        Some(Self { title, url, domain })
    }

    /// Parses and appends a unique `WebSource` to `out`, respecting `MAX_WEB_SOURCES`.
    pub fn push_unique(out: &mut Vec<Self>, title: Option<&str>, url: &str) {
        if out.len() >= MAX_WEB_SOURCES {
            return;
        }
        let trimmed = url.trim();
        if out.iter().any(|existing| existing.url.as_str() == trimmed) {
            return;
        }
        if let Some(source) = Self::from_parts(title, trimmed) {
            out.push(source);
        }
    }
}

/// Extracts the bare display host (without scheme, port, path, or leading `www.`) from an HTTP(S) URL.
fn extract_url_domain(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?.split('@').next_back()?;
    let host = host.split(':').next()?;
    let clean = host.strip_prefix("www.").unwrap_or(host);
    (!clean.is_empty()).then_some(clean)
}

fn clip_clean_text(raw: &str, limit: usize) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean: String = trimmed
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return None;
    }
    let mut end = clean.len().min(limit);
    while end > 0 && !clean.is_char_boundary(end) {
        end -= 1;
    }
    (!clean[..end].is_empty()).then(|| clean[..end].to_owned())
}

/// Typed per-category tool call metadata populated by each binding at the adapter boundary
/// and projected 1:1 by `sage-acp-store` without UI string heuristics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "detailKind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ToolDetail {
    Read {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_start: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_end: Option<u32>,
    },
    Search {
        query: SafeText<512>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        match_count: Option<u32>,
        #[serde(default)]
        truncated: bool,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry_count: Option<u32>,
    },
    FileChange {
        operation: FileChangeOperation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        additions: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deletions: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview_hunk: Option<SafeText<8192>>,
        #[serde(default, skip_serializing_if = "BoundedVec::is_empty")]
        original_resources: BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>,
    },
    WebSearch {
        query: SafeText<512>,
        #[serde(default)]
        sources: BoundedVec<WebSource, MAX_WEB_SOURCES>,
    },
    WebFetch {
        url: RequiredText<2048>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<SafeText<256>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_type: Option<SafeText<128>>,
    },
    Mcp {
        server: SafeText<128>,
        tool: SafeText<128>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_title: Option<SafeText<256>>,
        #[serde(default)]
        read_only: bool,
    },
    SwitchMode {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode_id: Option<SafeText<64>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode_label: Option<SafeText<128>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plan_markdown: Option<SafeText<65536>>,
    },
    Execute {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_command: Option<SafeText<2048>>,
    },
    #[serde(other)]
    Unknown,
}
