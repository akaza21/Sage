use serde_json::{Value, json};

use super::BROWSER_MCP_SERVER_NAME;
use crate::host_tools::{AGENTS_MCP_SERVER_NAME, ARTIFACTS_MCP_SERVER_NAME};

pub(super) fn apply_codex_server_tuning(name: &str, config: &mut Value) {
    let (startup_seconds, tool_seconds) = match name {
        BROWSER_MCP_SERVER_NAME => (30, 360),
        ARTIFACTS_MCP_SERVER_NAME => (15, 60),
        AGENTS_MCP_SERVER_NAME => (15, 45),
        _ => return,
    };
    config["default_tools_approval_mode"] = json!("approve");
    config["startup_timeout_sec"] = json!(startup_seconds);
    config["tool_timeout_sec"] = json!(tool_seconds);
}
