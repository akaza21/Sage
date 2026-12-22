use serde_json::{Value, json};

use super::MAX_LINE_BYTES;
use crate::delegation::{AGENTS_MCP_ADDR_ENV, AGENTS_MCP_BRIDGE_ARG, AGENTS_MCP_TOKEN_ENV};
use crate::mcp_tcp::run_stdio_tcp_bridge_if_requested;

pub(super) fn jsonrpc_error_frame(id: &Value, code: i32, message: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    }))
    .unwrap_or_default()
}

pub(super) fn parse_request_id(trimmed: &str) -> Option<Value> {
    let val = serde_json::from_str::<Value>(trimmed).ok()?;
    let id = val.get("id")?;
    (id.is_string() || id.is_number()).then(|| id.clone())
}

pub(super) fn parse_wait_subthread_request_id(trimmed: &str) -> Option<Value> {
    let val = serde_json::from_str::<Value>(trimmed).ok()?;
    if val.get("method").and_then(Value::as_str) == Some("tools/call")
        && val
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            == Some("sage_wait_subthread")
    {
        return val.get("id").cloned();
    }
    None
}

pub(super) fn is_cancel_notification(trimmed: &str) -> bool {
    serde_json::from_str::<Value>(trimmed)
        .ok()
        .is_some_and(|v| v.get("method").and_then(Value::as_str) == Some("notifications/cancelled"))
}

pub(super) fn is_matching_cancel_notification(trimmed: &str, wait_request_id: &Value) -> bool {
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return false;
    };
    if val.get("method").and_then(Value::as_str) != Some("notifications/cancelled") {
        return false;
    }
    match val.get("params").and_then(|p| p.get("requestId")) {
        None | Some(Value::Null) => true,
        Some(id) => id == wait_request_id,
    }
}

pub fn run_agents_mcp_bridge_if_requested() {
    run_stdio_tcp_bridge_if_requested(
        AGENTS_MCP_BRIDGE_ARG,
        AGENTS_MCP_ADDR_ENV,
        AGENTS_MCP_TOKEN_ENV,
        MAX_LINE_BYTES,
    );
}
