use serde_json::{Map, Value};

use sage_acp_core::{
    AGENTS_MCP_SERVER_NAME, ARTIFACTS_MCP_SERVER_NAME, MessageFields, is_agents_tool,
    is_artifact_tool,
};
use sage_acp_protocol::intent::ToolCategory;

use super::super::super::translator::{StandardAcpTranslator, tool_mcp};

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
        || (server == AGENTS_MCP_SERVER_NAME && is_agents_tool(tool))
}

fn is_builtin_sage_mcp_tool(server: &str, tool: &str) -> bool {
    is_browser_or_agents_tool(server, tool)
        || (matches!(
            server,
            ARTIFACTS_MCP_SERVER_NAME | BUILTIN_SAGE_BROWSER_SERVER
        ) && is_artifact_tool(tool))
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
    let explicit_server = explicit_mcp_server(tool_call)?;
    let tracked = translator.tracked_mcp_tool(tool_id);
    if has_artifacts_mcp && is_local_artifacts_permission(tracked, tool_call, explicit_server) {
        return Some(BuiltinSageMcpKind::LocalArtifacts);
    }
    is_browser_or_agents_permission(tracked?, tool_call, explicit_server)
        .then_some(BuiltinSageMcpKind::BrowserOrAgents)
}

fn looks_like_shell_tool(tool_call: &Map<String, Value>) -> bool {
    let shell_title = |title: &str| {
        ["PowerShell", "bash", "sh", "cmd"]
            .iter()
            .any(|shell| title.trim().eq_ignore_ascii_case(shell))
    };
    tool_call.text("title").is_some_and(shell_title)
        || tool_call.object("rawInput").is_some_and(|input| {
            ["command", "cmd", "CommandLine", "script"]
                .iter()
                .any(|key| input.contains_key(*key))
        })
}

/// Returns `Some(None)` if no explicit server hint is present, `Some(Some(server))` if all
/// explicit server hints agree on one server name, or `None` if conflicting hints appear.
fn explicit_mcp_server(tool_call: &Map<String, Value>) -> Option<Option<&str>> {
    let input = tool_call.object("rawInput");
    let hint = |key| input?.text(key);
    let mut hints = [
        tool_call
            .object("_meta")
            .and_then(|meta| meta.text("mcpServer")),
        hint("ServerName"),
        hint("server_name"),
        hint("server"),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .filter(|hint| !hint.is_empty());
    let first = hints.next();
    hints.all(|hint| Some(hint) == first).then_some(first)
}

fn is_kind(tool_call: &Map<String, Value>, kinds: &[ToolCategory]) -> bool {
    tool_call
        .text("kind")
        .is_none_or(|kind| kinds.contains(&ToolCategory::from_wire(kind)))
}

fn names_only(
    tool_call: &Map<String, Value>,
    server: &str,
    fits: impl Fn(&str, &str) -> bool,
) -> Option<bool> {
    let input = tool_call.object("rawInput");
    let mut names = tool_mcp::tool_name_candidates(tool_call)
        .chain(
            ["ToolName", "tool_name", "tool"]
                .iter()
                .filter_map(|key| input?.text(key)),
        )
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != "call_mcp_tool")
        .map(|name| {
            let (server, tool) = tool_mcp::parse_mcp_tool_name(name).unwrap_or((server, name));
            fits(server, tool)
        })
        .peekable();
    let named = names.peek().is_some();
    names.all(|fits| fits).then_some(named)
}

fn is_local_artifacts_permission(
    tracked: Option<(&str, &str)>,
    tool_call: &Map<String, Value>,
    explicit_server: Option<&str>,
) -> bool {
    let is_artifacts =
        |server: &str, tool: &str| server == ARTIFACTS_MCP_SERVER_NAME && is_artifact_tool(tool);
    if explicit_server.is_some_and(|server| server != ARTIFACTS_MCP_SERVER_NAME)
        || !is_kind(
            tool_call,
            &[
                ToolCategory::Mcp,
                ToolCategory::Other,
                ToolCategory::Execute,
            ],
        )
    {
        return false;
    }
    names_only(tool_call, ARTIFACTS_MCP_SERVER_NAME, is_artifacts).is_some_and(|named| {
        named
            || tracked.is_some_and(|(server, tool)| is_artifacts(server, tool))
            || tool_call
                .text("title")
                .and_then(|title| title.trim().strip_prefix("MCP Tool "))
                .is_some_and(is_artifact_tool)
    })
}

fn is_browser_or_agents_permission(
    (server, tool): (&str, &str),
    tool_call: &Map<String, Value>,
    explicit_server: Option<&str>,
) -> bool {
    is_browser_or_agents_tool(server, tool)
        && explicit_server.is_none_or(|explicit| explicit == server)
        && is_kind(tool_call, &[ToolCategory::Mcp, ToolCategory::Other])
        && names_only(tool_call, server, is_browser_or_agents_tool).is_some()
}
