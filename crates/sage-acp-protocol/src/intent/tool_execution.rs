use serde::{Deserialize, Serialize};

use super::{SafeResourceLocation, SafeText, ToolDetail};

pub const TOOL_PROGRESS_BYTES: usize = 512;
pub const TOOL_OUTPUT_HEAD_BYTES: usize = 8 * 1024;

/// Path-free reference to a disposable redacted tool-output spill blob.
/// Intentionally omits `deny_unknown_fields` so future additive fields stay
/// forward- and backward-compatible with v38 rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpillRef {
    pub digest: SafeText<64>,
    pub total_bytes: u64,
    pub lines: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolExecution {
    pub cwd: Option<SafeResourceLocation>,
    pub exit_code: Option<i32>,
    pub output_tail: Option<SafeText<16384>>,
    pub output_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_lifecycle: Option<bool>,
    /// MCP server identity as the harness names it; never a display name
    /// Sage invents. Boxed so tool payloads stay compact in adapter events.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_server: Option<Box<SafeText<128>>>,
    /// Latest status line a running tool reported, replaced on each report
    /// and absent once the tool is terminal. Capped at
    /// [`TOOL_PROGRESS_BYTES`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<Box<SafeText<TOOL_PROGRESS_BYTES>>>,
    /// Retained UTF-8 head of truncated command output (≤ 8 KiB). Stored inside
    /// `ToolExecution` (which omits `deny_unknown_fields`) for zero-migration
    /// forward and backward compatibility with v38 rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_head: Option<Box<SafeText<TOOL_OUTPUT_HEAD_BYTES>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_omitted_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_omitted_lines: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_spill: Option<Box<SpillRef>>,
    /// Explicitly marks non-shell/non-file tools (e.g., `schedule`, `manage_task`)
    /// that mutate external/scheduler state and must stay gated in Plan/Ask modes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub side_effect: bool,
    /// Typed per-category metadata populated by the adapter at the boundary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Box<ToolDetail>>,
}

fn is_false(value: &bool) -> bool {
    !*value
}
