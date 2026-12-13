use serde_json::{Value, json};

use crate::host_tools::ARTIFACT_TOOL_NAMES;

use super::{McpAdmission, McpDescriptorError, McpServerDescriptor};

impl McpAdmission {
    pub fn stdio_environment(&self) -> Result<Vec<(String, String)>, McpDescriptorError> {
        let mut result = Vec::new();
        for server in &self.servers {
            let env = match server {
                McpServerDescriptor::Stdio { env, .. } => env.as_slice(),
                McpServerDescriptor::BrowserStdio(browser) => browser.env.as_slice(),
                McpServerDescriptor::Http { .. } | McpServerDescriptor::Sse { .. } => &[],
            };
            for item in env {
                if result
                    .iter()
                    .any(|(name, _): &(String, String)| name.eq_ignore_ascii_case(&item.name))
                {
                    return Err(McpDescriptorError::Invalid);
                }
                result.push((item.name.clone(), item.value.clone()));
            }
        }
        Ok(result)
    }

    /// JSON config for Claude Code `--mcp-config`, referencing environment variables by `${NAME}`
    /// placeholders so secrets remain in the child environment rather than CLI argv.
    pub fn claude_config(&self) -> Result<Option<String>, McpDescriptorError> {
        if self.servers.is_empty() {
            return Ok(None);
        }
        let mut servers = serde_json::Map::new();
        for server in &self.servers {
            let (name, command, args, env, browser) = match server {
                McpServerDescriptor::Stdio {
                    name,
                    command,
                    args,
                    env,
                } => (name.as_str(), command, args, env, false),
                McpServerDescriptor::BrowserStdio(browser) => (
                    "sage-browser",
                    &browser.command,
                    &browser.args,
                    &browser.env,
                    true,
                ),
                McpServerDescriptor::Http { name, url, headers }
                | McpServerDescriptor::Sse { name, url, headers } => {
                    // Never serialize raw HTTP/SSE header secrets into Claude's `--mcp-config` CLI argv.
                    if name == "sage-browser"
                        || servers.contains_key(name.as_str())
                        || !headers.is_empty()
                    {
                        return Err(McpDescriptorError::Invalid);
                    }
                    let kind = if matches!(server, McpServerDescriptor::Http { .. }) {
                        "http"
                    } else {
                        "sse"
                    };
                    servers.insert(name.to_owned(), json!({"type": kind, "url": url}));
                    continue;
                }
            };
            if name == "sage-browser" && !browser {
                return Err(McpDescriptorError::Invalid);
            }
            if servers.contains_key(name) {
                return Err(McpDescriptorError::Invalid);
            }
            let env_map: serde_json::Map<String, Value> = env
                .iter()
                .map(|item| (item.name.clone(), json!(format!("${{{}}}", item.name))))
                .collect();
            servers.insert(
                name.to_owned(),
                json!({
                    "type": "stdio",
                    "command": command,
                    "args": args,
                    "env": env_map,
                }),
            );
        }
        serde_json::to_string(&json!({ "mcpServers": servers }))
            .map(Some)
            .map_err(|_| McpDescriptorError::Invalid)
    }

    pub fn claude_artifact_allowed_tools(&self) -> Option<String> {
        let mut allowed: Vec<String> = Vec::new();
        let has_browser_stdio = self
            .servers
            .iter()
            .any(|server| matches!(server, McpServerDescriptor::BrowserStdio(..)));
        if has_browser_stdio {
            allowed.extend(
                ARTIFACT_TOOL_NAMES
                    .iter()
                    .chain(
                        [
                            "listSurfaces",
                            "openTab",
                            "navigate",
                            "snapshotPage",
                            "act",
                            "waitFor",
                            "screenshot",
                            "readConsole",
                            "readNetwork",
                        ]
                        .iter(),
                    )
                    .map(|tool| format!("mcp__sage-browser__{tool}")),
            );
        }
        let has_agents = self.servers.iter().any(|server| {
            matches!(
                server,
                McpServerDescriptor::Stdio { name, .. }
                    if name == crate::host_tools::AGENTS_MCP_SERVER_NAME
            )
        });
        if has_agents {
            allowed.extend(
                crate::host_tools::AGENTS_TOOL_NAMES
                    .iter()
                    .map(|tool| format!("mcp__sage-agents__{tool}")),
            );
        }
        let has_artifacts = self.servers.iter().any(|server| {
            matches!(
                server,
                McpServerDescriptor::Stdio { name, .. }
                    if name == crate::host_tools::ARTIFACTS_MCP_SERVER_NAME
            )
        });
        if has_artifacts {
            allowed.extend(
                ARTIFACT_TOOL_NAMES
                    .iter()
                    .map(|tool| format!("mcp__sage-artifacts__{tool}")),
            );
        }
        (!allowed.is_empty()).then(|| allowed.join(","))
    }
}
