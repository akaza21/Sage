use serde_json::{Map, Value, json};

use crate::host_tools::{
    AGENTS_MCP_SERVER_NAME, AGENTS_TOOL_NAMES, ARTIFACT_TOOL_NAMES, ARTIFACTS_MCP_SERVER_NAME,
};

use super::{BROWSER_MCP_SERVER_NAME, McpAdmission, McpDescriptorError, McpServerDescriptor};

impl McpAdmission {
    pub fn stdio_environment(&self) -> Result<Vec<(String, String)>, McpDescriptorError> {
        let mut result: Vec<(String, String)> = Vec::new();
        for item in self.servers.iter().flat_map(McpServerDescriptor::env) {
            if result
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(&item.name))
            {
                return Err(McpDescriptorError::Invalid);
            }
            result.push((item.name.clone(), item.value.clone()));
        }
        Ok(result)
    }

    /// JSON config for Claude Code `--mcp-config`, referencing environment variables by `${NAME}`
    /// placeholders so secrets remain in the child environment rather than CLI argv.
    pub fn claude_config(&self) -> Result<Option<String>, McpDescriptorError> {
        if self.servers.is_empty() {
            return Ok(None);
        }
        // Never serialize raw HTTP/SSE header secrets into Claude's `--mcp-config` CLI argv.
        if self.servers.iter().any(McpServerDescriptor::has_headers) {
            return Err(McpDescriptorError::Invalid);
        }
        let servers = self.config_servers(|server| match server {
            McpServerDescriptor::Stdio {
                command, args, env, ..
            } => {
                let env: Map<String, Value> = env
                    .iter()
                    .map(|item| (item.name.clone(), json!(format!("${{{}}}", item.name))))
                    .collect();
                json!({"type": "stdio", "command": command, "args": args, "env": env})
            }
            McpServerDescriptor::Http { url, .. } | McpServerDescriptor::Sse { url, .. } => {
                json!({"type": server.transport(), "url": url})
            }
        })?;
        serde_json::to_string(&json!({ "mcpServers": servers }))
            .map(Some)
            .map_err(|_| McpDescriptorError::Invalid)
    }

    pub fn claude_artifact_allowed_tools(&self) -> Option<String> {
        const BROWSER_TOOL_NAMES: [&str; 9] = [
            "listSurfaces",
            "openTab",
            "navigate",
            "snapshotPage",
            "act",
            "waitFor",
            "screenshot",
            "readConsole",
            "readNetwork",
        ];
        let offered = [
            (BROWSER_MCP_SERVER_NAME, &ARTIFACT_TOOL_NAMES[..]),
            (BROWSER_MCP_SERVER_NAME, &BROWSER_TOOL_NAMES),
            (AGENTS_MCP_SERVER_NAME, AGENTS_TOOL_NAMES),
            (ARTIFACTS_MCP_SERVER_NAME, &ARTIFACT_TOOL_NAMES),
        ];
        let is_running = |name: &str| {
            (name != BROWSER_MCP_SERVER_NAME || self.has_browser)
                && self.servers.iter().any(|server| {
                    server.name() == name && matches!(server, McpServerDescriptor::Stdio { .. })
                })
        };
        let allowed: Vec<String> = offered
            .into_iter()
            .filter(|(server, _)| is_running(server))
            .flat_map(|(server, tools)| {
                tools
                    .iter()
                    .map(move |tool| format!("mcp__{server}__{tool}"))
            })
            .collect();
        (!allowed.is_empty()).then(|| allowed.join(","))
    }
}
