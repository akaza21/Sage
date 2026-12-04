//! Early live tool-start projection (`content_block_start`) and live
//! `tool_progress` updates for Claude Code's `stream-json` protocol.

use serde_json::Value;

use super::{BridgeEvent, Inbound, SdkBridge};
use crate::acp::bindings::claude::sdk::tools::result_text;

impl SdkBridge {
    pub(super) fn stream_tool_block_start(&mut self, event: &Value, inbound: &mut Inbound) {
        let block = &event["content_block"];
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            return;
        }
        let (Some(id), Some(name)) = (
            block.get("id").and_then(Value::as_str),
            block.get("name").and_then(Value::as_str),
        ) else {
            return;
        };
        if matches!(
            name,
            "Read"
                | "Write"
                | "Edit"
                | "MultiEdit"
                | "NotebookEdit"
                | "Bash"
                | "PowerShell"
                | "Grep"
                | "Glob"
                | "WebFetch"
                | "WebSearch"
        ) && !self.tools.contains_key(id)
            && !self.subagents.contains_key(id)
        {
            inbound.events.push(BridgeEvent::ToolStart {
                id: id.to_owned(),
                name: name.to_owned(),
                input: block.get("input").cloned().unwrap_or(Value::Null),
            });
        }
    }

    pub(super) fn tool_progress(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let Some(id) = sdk.get("tool_use_id").and_then(Value::as_str) else {
            return;
        };
        if !self.tools.contains_key(id) {
            return;
        }
        let output = sdk
            .get("output")
            .or_else(|| sdk.get("stdout"))
            .or_else(|| sdk.get("stderr"))
            .or_else(|| sdk.get("content"))
            .and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| result_text(Some(v)))
            })
            .filter(|text| !text.trim().is_empty());
        let progress = sdk
            .get("progress")
            .or_else(|| sdk.get("description"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                sdk.get("elapsed_time_seconds")
                    .and_then(Value::as_f64)
                    .filter(|secs| secs.is_finite() && *secs >= 1.0)
                    .map(|secs| format!("Running ({}s)", secs.floor() as u64))
            });
        if output.is_some() || progress.is_some() {
            inbound.events.push(BridgeEvent::ToolProgress {
                id: id.to_owned(),
                output,
                progress,
            });
        }
    }
}
