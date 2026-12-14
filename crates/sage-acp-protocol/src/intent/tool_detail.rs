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
