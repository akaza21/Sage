use serde_json::{Map, Value};

use sage_acp_protocol::intent::ToolCategory;

use super::super::super::translator::StandardAcpTranslator;

const BUILTIN_SAGE_BROWSER_SERVER: &str = "sage-browser";

const BUILTIN_SAGE_BROWSER_TOOLS: [&str; 10] = [
    "listSurfaces",
    "openTab",
    "navigate",
    "snapshotPage",
    "act",
    "waitFor",
    "screenshot",
    "readConsole",
    "readNetwork",
    "cdp",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BuiltinSageMcpKind {
    LocalArtifacts,
    BrowserOrAgents,
}

fn is_browser_or_agents_tool(server: &str, tool: &str) -> bool {
    (server == BUILTIN_SAGE_BROWSER_SERVER && BUILTIN_SAGE_BROWSER_TOOLS.contains(&tool))
        || (server == sage_acp_core::AGENTS_MCP_SERVER_NAME && sage_acp_core::is_agents_tool(tool))
}

fn is_builtin_sage_mcp_tool(server: &str, tool: &str) -> bool {
    is_browser_or_agents_tool(server, tool)
        || (server == sage_acp_core::ARTIFACTS_MCP_SERVER_NAME
            && sage_acp_core::is_artifact_tool(tool))
        || (server == BUILTIN_SAGE_BROWSER_SERVER && sage_acp_core::is_artifact_tool(tool))
}

pub(super) fn is_tracked_builtin_sage_mcp(
    translator: &StandardAcpTranslator,
    tool_id: &str,
) -> bool {
    translator
        .tracked_mcp_tool(tool_id)
        .is_some_and(|(server, tool)| is_builtin_sage_mcp_tool(server, tool))
}

pub(super) fn classify_builtin_sage_mcp_permission(
    has_artifacts_mcp: bool,
    translator: &StandardAcpTranslator,
    tool_id: &str,
    value: &Value,
) -> Option<BuiltinSageMcpKind> {
    if translator.is_tool_terminal(tool_id) {
        return None;
    }
    let tool_call = value
        .pointer("/params/toolCall")
        .and_then(Value::as_object)?;
    if looks_like_shell_tool(tool_call) {
        return None;
    }
    let meta = tool_call.get("_meta").and_then(Value::as_object);
    let explicit_server = explicit_mcp_server(tool_call, meta)?;
    if has_artifacts_mcp
        && is_local_artifacts_permission(translator, tool_id, tool_call, meta, explicit_server)
    {
        return Some(BuiltinSageMcpKind::LocalArtifacts);
    }
    if is_browser_or_agents_permission(translator, tool_id, tool_call, meta, explicit_server) {
        return Some(BuiltinSageMcpKind::BrowserOrAgents);
    }
    None
}

fn looks_like_shell_tool(tool_call: &Map<String, Value>) -> bool {
    if tool_call
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|title| {
            let trimmed = title.trim();
            trimmed.eq_ignore_ascii_case("PowerShell")
                || trimmed.eq_ignore_ascii_case("bash")
                || trimmed.eq_ignore_ascii_case("sh")
                || trimmed.eq_ignore_ascii_case("cmd")
        })
    {
        return true;
    }
    tool_call
        .get("rawInput")
        .and_then(Value::as_object)
        .is_some_and(|input| {
            input.contains_key("command")
                || input.contains_key("cmd")
                || input.contains_key("CommandLine")
                || input.contains_key("script")
        })
}

/// Returns `Some(None)` if no explicit server hint is present, `Some(Some(server))` if all
/// explicit server hints agree on one server name, or `None` if conflicting hints appear.
fn explicit_mcp_server<'a>(
    tool_call: &'a Map<String, Value>,
    meta: Option<&'a Map<String, Value>>,
) -> Option<Option<&'a str>> {
    let input = tool_call.get("rawInput").and_then(Value::as_object);
    let mut found: Option<&'a str> = None;
    for raw in [
        meta.and_then(|m| m.get("mcpServer")),
        input.and_then(|i| i.get("ServerName")),
        input.and_then(|i| i.get("server_name")),
        input.and_then(|i| i.get("server")),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(prev) = found
            && prev != trimmed
        {
            return None;
        }
        found = Some(trimmed);
    }
    Some(found)
}

fn tool_name_candidates<'a>(
    tool_call: &'a Map<String, Value>,
    meta: Option<&'a Map<String, Value>>,
) -> Vec<&'a str> {
    let input = tool_call.get("rawInput").and_then(Value::as_object);
    [
        tool_call.get("name"),
        meta.and_then(|m| m.get("toolName")),
        meta.and_then(|m| m.get("claudeCode"))
            .and_then(|v| v.get("toolName")),
        meta.and_then(|m| m.get("opencode"))
            .and_then(|v| v.get("toolName")),
        input.and_then(|i| i.get("ToolName")),
        input.and_then(|i| i.get("tool_name")),
        input.and_then(|i| i.get("tool")),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .map(str::trim)
    .filter(|candidate| !candidate.is_empty())
    .collect()
}

fn is_local_artifacts_permission(
    translator: &StandardAcpTranslator,
    tool_id: &str,
    tool_call: &Map<String, Value>,
    meta: Option<&Map<String, Value>>,
    explicit_server: Option<&str>,
) -> bool {
    if explicit_server.is_some_and(|server| server != sage_acp_core::ARTIFACTS_MCP_SERVER_NAME) {
        return false;
    }
    if tool_call
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| {
            !matches!(
                ToolCategory::from_wire(kind),
                ToolCategory::Mcp | ToolCategory::Other | ToolCategory::Execute
            )
        })
    {
        return false;
    }
    let tracked_match = translator
        .tracked_mcp_tool(tool_id)
        .is_some_and(|(server, tool)| {
            server == sage_acp_core::ARTIFACTS_MCP_SERVER_NAME
                && sage_acp_core::is_artifact_tool(tool)
        });
    let candidates = tool_name_candidates(tool_call, meta);
    let mut candidate_match = false;
    for candidate in &candidates {
        if *candidate == "call_mcp_tool" {
            continue;
        }
        let matched = match StandardAcpTranslator::parse_mcp_tool_name(candidate) {
            Some((server, tool)) => {
                server == sage_acp_core::ARTIFACTS_MCP_SERVER_NAME
                    && sage_acp_core::is_artifact_tool(tool)
            }
            None => sage_acp_core::is_artifact_tool(candidate),
        };
        if !matched {
            return false;
        }
        candidate_match = true;
    }
    let title_match = tool_call
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .and_then(|title| title.strip_prefix("MCP Tool "))
        .is_some_and(sage_acp_core::is_artifact_tool);
    tracked_match || candidate_match || title_match
}

fn is_browser_or_agents_permission(
    translator: &StandardAcpTranslator,
    tool_id: &str,
    tool_call: &Map<String, Value>,
    meta: Option<&Map<String, Value>>,
    explicit_server: Option<&str>,
) -> bool {
    let Some((tracked_server, tracked_tool)) = translator.tracked_mcp_tool(tool_id) else {
        return false;
    };
    if !is_browser_or_agents_tool(tracked_server, tracked_tool) {
        return false;
    }
    if explicit_server.is_some_and(|server| server != tracked_server) {
        return false;
    }
    if tool_call
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| {
            !matches!(
                ToolCategory::from_wire(kind),
                ToolCategory::Mcp | ToolCategory::Other
            )
        })
    {
        return false;
    }
    for candidate in tool_name_candidates(tool_call, meta) {
        if candidate == "call_mcp_tool" {
            continue;
        }
        let matched = match StandardAcpTranslator::parse_mcp_tool_name(candidate) {
            Some((server, tool)) => is_browser_or_agents_tool(server, tool),
            None => is_browser_or_agents_tool(tracked_server, candidate),
        };
        if !matched {
            return false;
        }
    }
    true
}
