use serde_json::Value;

use super::MAX_LINE_BYTES;
use crate::delegation::{AGENTS_MCP_ADDR_ENV, AGENTS_MCP_BRIDGE_ARG, AGENTS_MCP_TOKEN_ENV};
use crate::mcp_tcp::run_stdio_tcp_bridge_if_requested;

pub(super) fn parse_request_id(trimmed: &str) -> Option<Value> {
    let val = serde_json::from_str::<Value>(trimmed).ok()?;
    let id = val.get("id")?;
    (id.is_string() || id.is_number()).then(|| id.clone())
}

pub(super) enum Incoming {
    Cancel(Value),
    Wait(Value),
    Other,
}

pub(super) fn classify(frame: &str) -> Incoming {
    let value = serde_json::from_str::<Value>(frame).unwrap_or_default();
    match value["method"].as_str() {
        Some("notifications/cancelled") => Incoming::Cancel(value["params"]["requestId"].clone()),
        Some("tools/call") if value["params"]["name"] == "sage_wait_subthread" => value
            .get("id")
            .map_or(Incoming::Other, |id| Incoming::Wait(id.clone())),
        _ => Incoming::Other,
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
