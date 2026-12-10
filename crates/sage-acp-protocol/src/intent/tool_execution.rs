use serde::{Deserialize, Serialize};

use super::{SafeResourceLocation, SafeText};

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
}

#[cfg(test)]
mod tests {
    use super::{SafeText, SpillRef, ToolExecution};

    #[test]
    fn legacy_execution_rows_decode_without_optional_facts_and_omit_them_on_write() {
        let legacy: ToolExecution =
            serde_json::from_str(r#"{"exitCode":0,"outputTruncated":false}"#).expect("legacy");
        assert_eq!(legacy.mcp_server, None);
        assert_eq!(legacy.output_head, None);
        assert_eq!(legacy.output_total_bytes, None);
        assert_eq!(legacy.output_omitted_bytes, None);
        assert_eq!(legacy.output_omitted_lines, None);
        assert_eq!(legacy.output_spill, None);
        let written = serde_json::to_value(&legacy).expect("encode");
        assert!(written.get("mcpServer").is_none());
        assert!(written.get("progress").is_none());
        assert!(written.get("outputHead").is_none());
        assert!(written.get("outputTotalBytes").is_none());
        assert!(written.get("outputOmittedBytes").is_none());
        assert!(written.get("outputOmittedLines").is_none());
        assert!(written.get("outputSpill").is_none());
    }

    #[test]
    fn head_tail_and_spill_fields_round_trip_and_ignore_unknown_future_fields() {
        let exec = ToolExecution {
            exit_code: Some(0),
            output_truncated: true,
            output_head: Some(Box::new(
                SafeText::new("outputHead", "first line\n").unwrap(),
            )),
            output_total_bytes: Some(5_000_000),
            output_omitted_bytes: Some(4_934_464),
            output_omitted_lines: Some(61_204),
            output_spill: Some(Box::new(SpillRef {
                digest: SafeText::new("digest", "a".repeat(64)).unwrap(),
                total_bytes: 5_000_000,
                lines: 61_404,
            })),
            ..ToolExecution::default()
        };
        let mut json = serde_json::to_value(&exec).expect("encode");
        json["futureField"] = serde_json::json!("ignored");
        json["outputSpill"]["futureSpillField"] = serde_json::json!(true);
        let decoded: ToolExecution = serde_json::from_value(json).expect("decode");
        assert_eq!(decoded, exec);
    }
}
