use serde_json::{Value, json};

use crate::host_tools::{AGENTS_MCP_SERVER_NAME, ARTIFACTS_MCP_SERVER_NAME};

struct CodexServerTuning {
    name: &'static str,
    approval_mode: &'static str,
    startup_timeout_sec: u64,
    tool_timeout_sec: u64,
}

const BUILTIN_TUNING: [CodexServerTuning; 3] = [
    CodexServerTuning {
        name: "sage-browser",
        approval_mode: "approve",
        startup_timeout_sec: 30,
        tool_timeout_sec: 360,
    },
    CodexServerTuning {
        name: ARTIFACTS_MCP_SERVER_NAME,
        approval_mode: "approve",
        startup_timeout_sec: 15,
        tool_timeout_sec: 60,
    },
    CodexServerTuning {
        name: AGENTS_MCP_SERVER_NAME,
        approval_mode: "approve",
        startup_timeout_sec: 15,
        tool_timeout_sec: 45,
    },
];

pub(super) fn apply_codex_server_tuning(name: &str, browser: bool, config: &mut Value) {
    let target = if browser { "sage-browser" } else { name };
    if let Some(tuning) = BUILTIN_TUNING.iter().find(|entry| entry.name == target) {
        config["default_tools_approval_mode"] = json!(tuning.approval_mode);
        config["startup_timeout_sec"] = json!(tuning.startup_timeout_sec);
        config["tool_timeout_sec"] = json!(tuning.tool_timeout_sec);
    }
}
