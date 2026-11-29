//! MCP connection failures/auth prompts and plugin load startup diagnostics.

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{Inbound, MAX_STARTUP_NOTICES, SdkBridge, SessionNoticeLevel, push_notice};

impl SdkBridge {
    /// Surfaces MCP connection failures/auth prompts and plugin load errors cleanly as diagnostics.
    pub(super) fn startup_diagnostics(&self, sdk: &Value, inbound: &mut Inbound) {
        let mut emitted = 0usize;
        for server in sdk
            .get("mcp_servers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if emitted >= MAX_STARTUP_NOTICES {
                break;
            }
            let status = server.get("status").and_then(Value::as_str);
            let name = server
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .unwrap_or("unknown");
            let text = match status {
                Some("failed") => {
                    format!("The MCP server {name} failed to connect; its tools are unavailable.")
                }
                Some("needs-auth" | "needs_auth") => {
                    format!("The MCP server {name} needs sign-in before its tools can be used.")
                }
                _ => continue,
            };
            let id = format!("mcp-init:{:x}", Sha256::digest(name.as_bytes()));
            emitted += usize::from(push_notice(
                inbound,
                SessionNoticeLevel::Warning,
                Some(&id),
                true,
                &text,
            ));
        }
        for plugin in sdk
            .get("plugin_errors")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if emitted >= MAX_STARTUP_NOTICES {
                break;
            }
            let name = plugin
                .get("plugin")
                .or_else(|| plugin.get("name"))
                .and_then(Value::as_str)
                .or_else(|| plugin.pointer("/managed_lock/name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .unwrap_or("plugin");
            let detail = ["message", "error", "reason", "type"]
                .iter()
                .find_map(|k| plugin.get(*k).and_then(Value::as_str))
                .map(str::trim)
                .filter(|d| !d.is_empty());
            let text = detail.map_or_else(
                || format!("Plugin {name} failed to load."),
                |d| format!("Plugin {name} failed to load: {d}"),
            );
            let id = format!("plugin-init:{:x}", Sha256::digest(name.as_bytes()));
            emitted += usize::from(push_notice(
                inbound,
                SessionNoticeLevel::Warning,
                Some(&id),
                true,
                &text,
            ));
        }
    }
}
