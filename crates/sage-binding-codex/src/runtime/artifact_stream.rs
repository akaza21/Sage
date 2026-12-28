use std::sync::Arc;

use serde_json::Value;

use crate::incoming::{IncomingEvent, IngressDisposition};
use sage_acp_core::{ARTIFACTS_MCP_SERVER_NAME, MessageFields, canonical_artifact_tool_name};

use super::CodexRuntime;

fn delta_target(value: &Value) -> Option<(&serde_json::Map<String, Value>, &str)> {
    let m = value.text("method")?;
    matches!(
        m,
        "item/mcpToolCall/argumentsDelta" | "item/mcpToolCall/delta"
    )
    .then_some(())?;
    let p = value.get("params")?.as_object()?;
    Some((p, p.text("itemId").or_else(|| p.text("id"))?))
}

fn artifact_mcp_item(
    value: &Value,
) -> Option<(&str, &serde_json::Map<String, Value>, &'static str)> {
    let method = value
        .text("method")
        .filter(|m| matches!(*m, "item/started" | "item/completed"))?;
    let item = value.pointer("/params/item")?.as_object()?;
    let ok = item.text("type") == Some("mcpToolCall")
        && item.text("server") == Some(ARTIFACTS_MCP_SERVER_NAME);
    ok.then(|| canonical_artifact_tool_name(item.text("tool")?).map(|t| (method, item, t)))?
}

impl CodexRuntime {
    pub(super) fn snapshot_artifact_stream_frame(&self, value: &Value) -> Option<Value> {
        self.mcp.artifact_capability()?;
        (delta_target(value).is_some() || artifact_mcp_item(value).is_some()).then(|| value.clone())
    }

    pub(super) fn observe_artifact_stream_frame(
        &mut self,
        disposition: &IngressDisposition,
        value: &Value,
    ) {
        let Some(cap) = self.mcp.artifact_capability().map(Arc::as_ref) else {
            return;
        };
        if let Some((params, id)) = delta_target(value) {
            if let Some(delta) = params.text("delta").filter(|s| !s.is_empty()) {
                self.artifact_stream.push_json_delta(id, delta, Some(cap));
            } else if let Some((args, tool)) = params
                .get("arguments")
                .zip(params.text("tool").and_then(canonical_artifact_tool_name))
            {
                self.artifact_stream.observe_raw_input(id, tool, args, cap);
            }
            return;
        }
        let IngressDisposition::Events(ev) = disposition else {
            return;
        };
        if !ev.iter().any(|e| matches!(e, IncomingEvent::Item { .. })) {
            return;
        }
        let Some((method, item, tool)) = artifact_mcp_item(value) else {
            return;
        };
        let Some(id) = item.text("id") else { return };
        if method == "item/completed"
            || matches!(
                item.text("status"),
                Some("completed" | "failed" | "cancelled")
            )
        {
            self.artifact_stream.finish_tool(id, None);
        } else {
            self.artifact_stream.start_tool(id, tool);
            if let Some(args) = item.get("arguments") {
                self.artifact_stream.observe_raw_input(id, tool, args, cap);
            }
        }
    }
}
