use std::sync::Arc;

use serde_json::Value;

use crate::incoming::{IncomingEvent, IngressDisposition};
use sage_acp_core::{MessageFields, canonical_artifact_tool_name};

use super::CodexRuntime;

const SAGE_BROWSER_MCP_SERVER: &str = "sage-browser";

impl CodexRuntime {
    pub(super) fn snapshot_artifact_stream_frame(&self, value: &Value) -> Option<Value> {
        self.mcp.artifact_capability()?;
        let method = value.text("method")?;
        if !matches!(method, "item/started" | "item/completed") {
            return None;
        }
        let item = value.pointer("/params/item")?.as_object()?;
        if item.text("type") != Some("mcpToolCall")
            || item.text("server") != Some(SAGE_BROWSER_MCP_SERVER)
        {
            return None;
        }
        item.text("tool").and_then(canonical_artifact_tool_name)?;
        Some(value.clone())
    }

    pub(super) fn observe_artifact_stream_frame(
        &mut self,
        disposition: &IngressDisposition,
        value: &Value,
    ) {
        let Some(capability) = self.mcp.artifact_capability().map(Arc::as_ref) else {
            return;
        };
        let IngressDisposition::Events(events) = disposition else {
            return;
        };
        if !events
            .iter()
            .any(|event| matches!(event, IncomingEvent::Item { .. }))
        {
            return;
        }
        let Some(method) = value.text("method") else {
            return;
        };
        if !matches!(method, "item/started" | "item/completed") {
            return;
        }
        let Some(item) = value.pointer("/params/item").and_then(Value::as_object) else {
            return;
        };
        if item.text("type") != Some("mcpToolCall")
            || item.text("server") != Some(SAGE_BROWSER_MCP_SERVER)
        {
            return;
        }
        let Some(tool_call_id) = item.text("id") else {
            return;
        };
        let Some(tool_name) = item.text("tool").and_then(canonical_artifact_tool_name) else {
            return;
        };
        if let Some(arguments) = item.get("arguments") {
            match arguments {
                Value::Object(_) => {
                    self.artifact_stream.observe_raw_input(
                        tool_call_id,
                        tool_name,
                        arguments,
                        Some(capability),
                    );
                }
                Value::String(raw) => {
                    if let Ok(parsed @ Value::Object(_)) = serde_json::from_str::<Value>(raw) {
                        self.artifact_stream.observe_raw_input(
                            tool_call_id,
                            tool_name,
                            &parsed,
                            Some(capability),
                        );
                    } else if self.artifact_stream.start_tool(tool_call_id, tool_name) {
                        self.artifact_stream
                            .push_json_delta(tool_call_id, raw, Some(capability));
                    }
                }
                _ => {}
            }
        }
        let terminal = method == "item/completed"
            || matches!(
                item.text("status"),
                Some("completed" | "failed" | "cancelled")
            );
        if terminal {
            self.artifact_stream
                .finish_tool(tool_call_id, Some(capability));
        }
    }
}
