use sage_acp_core::MessageFields;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{Inbound, MAX_STARTUP_NOTICES, SdkBridge, SessionNoticeLevel, push_named_notice};

fn trimmed(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

fn notice(source: &str, name: &str, text: String) -> (String, String) {
    let id = format!("{source}:{:x}", Sha256::digest(name.as_bytes()));
    (id, text)
}

fn server_notice(server: &Value) -> Option<(String, String)> {
    let name = trimmed(server.text("name")).unwrap_or("unknown");
    let trouble = match server.text("status")? {
        "failed" => "failed to connect; its tools are unavailable.",
        "needs-auth" | "needs_auth" => "needs sign-in before its tools can be used.",
        _ => return None,
    };
    let text = format!("The MCP server {name} {trouble}");
    Some(notice("mcp-init", name, text))
}

fn plugin_notice(plugin: &Value) -> (String, String) {
    let name = plugin
        .get("plugin")
        .or_else(|| plugin.get("name"))
        .and_then(Value::as_str)
        .or_else(|| plugin["managed_lock"].text("name"));
    let name = trimmed(name).unwrap_or("plugin");
    let detail = ["message", "error", "reason", "type"]
        .iter()
        .find_map(|key| plugin.text(key));
    let text = trimmed(detail).map_or_else(
        || format!("Plugin {name} failed to load."),
        |detail| format!("Plugin {name} failed to load: {detail}"),
    );
    notice("plugin-init", name, text)
}

impl SdkBridge {
    pub(super) fn startup_diagnostics(sdk: &Value, inbound: &mut Inbound) {
        let listed = |key| sdk.list(key).into_iter().flatten();
        listed("mcp_servers")
            .filter_map(server_notice)
            .chain(listed("plugin_errors").map(plugin_notice))
            .filter(|(id, text)| {
                push_named_notice(inbound, SessionNoticeLevel::Warning, id, true, text)
            })
            .take(MAX_STARTUP_NOTICES)
            .for_each(drop);
    }
}
