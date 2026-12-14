use serde_json::{Map, Value};

use sage_acp_core::normalized_label_text;
use sage_acp_protocol::contract::SafeText;

pub(super) struct McpToolInfo {
    pub(super) server: SafeText<128>,
    pub(super) tool_name: SafeText<128>,
    pub(super) tool_label: SafeText<512>,
    pub(super) display_title: Option<SafeText<256>>,
}

pub(super) fn tool_name_candidates(update: &Map<String, Value>) -> impl Iterator<Item = &str> {
    let meta = update.get("_meta").and_then(Value::as_object);
    [
        update.get("name"),
        meta.and_then(|m| m.get("toolName")),
        meta.and_then(|m| m.get("claudeCode"))
            .and_then(|v| v.get("toolName")),
        meta.and_then(|m| m.get("opencode"))
            .and_then(|v| v.get("toolName")),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
}

pub(super) fn mcp_title_tool_name(update: &Map<String, Value>) -> Option<&str> {
    let title = update.get("title").and_then(Value::as_str)?.trim();
    if title.len() >= 9 && title[..9].eq_ignore_ascii_case("mcp tool ") {
        let rest = title[9..].trim();
        return (!rest.is_empty()).then_some(rest);
    }
    if title.len() >= 5 && title[..5].eq_ignore_ascii_case("mcp: ") {
        let rest = title[5..].trim();
        return (!rest.is_empty()).then_some(rest);
    }
    if title.eq_ignore_ascii_case("mcp tool") {
        return Some("MCP tool");
    }
    None
}

pub(super) fn is_raw_mcp_title(title: &str) -> bool {
    let trimmed = title.trim();
    let body = trimmed
        .strip_prefix("Run ")
        .or_else(|| trimmed.strip_prefix("run "))
        .unwrap_or(trimmed);
    body.starts_with("mcp_")
}

pub(super) fn parse_mcp_tool_name(raw: &str) -> Option<(&str, &str)> {
    if let Some(rest) = raw.strip_prefix("mcp__") {
        let (server, tool) = rest.split_once("__")?;
        return (!server.is_empty() && !tool.is_empty()).then_some((server, tool));
    }
    if let Some(rest) = raw.strip_prefix("mcp_") {
        let (server, tool) = rest.split_once('_')?;
        return (!server.is_empty() && !tool.is_empty()).then_some((server, tool));
    }
    None
}

pub(super) fn first_non_empty<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| {
        map.get(*k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty() && !v.contains('\0'))
    })
}

fn call_mcp_tool_info(update: &Map<String, Value>) -> Option<McpToolInfo> {
    let is_call_mcp = tool_name_candidates(update).any(|n| n.trim() == "call_mcp_tool");
    if !is_call_mcp {
        return None;
    }
    let input = update.get("rawInput").and_then(Value::as_object)?;
    let raw_server = first_non_empty(input, &["ServerName", "server_name", "server"])?;
    let raw_summary = first_non_empty(input, &["toolSummary"]);
    let raw_tool = first_non_empty(input, &["ToolName", "tool_name", "tool"]);
    let canonical_tool = raw_tool.unwrap_or("MCP tool");
    let display_label = raw_tool.or(raw_summary).unwrap_or("MCP tool");
    let server = normalized_label_text::<128>("mcpServer", raw_server).ok()?;
    let tool_name = normalized_label_text::<128>("mcpTool", canonical_tool).ok()?;
    let tool_label = normalized_label_text::<512>("toolLabel", display_label).ok()?;
    let display_title = raw_summary.and_then(|s| normalized_label_text::<256>("mcpTitle", s).ok());
    Some(McpToolInfo {
        server,
        tool_name,
        tool_label,
        display_title,
    })
}

pub(super) fn mcp_tool_info(
    update: &Map<String, Value>,
    explicit_mcp: bool,
) -> Option<McpToolInfo> {
    if let Some(info) = call_mcp_tool_info(update) {
        return Some(info);
    }
    let summary = update
        .get("rawInput")
        .and_then(Value::as_object)
        .and_then(|input| input.get("toolSummary"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());

    for candidate in tool_name_candidates(update) {
        if let Some((raw_server, raw_tool)) = parse_mcp_tool_name(candidate) {
            let server = normalized_label_text::<128>("mcpServer", raw_server).ok()?;
            let tool_name = normalized_label_text::<128>("mcpTool", raw_tool).ok()?;
            let tool_label = summary
                .and_then(|text| normalized_label_text::<512>("toolLabel", text).ok())
                .or_else(|| normalized_label_text::<512>("toolLabel", raw_tool).ok())?;
            let display_title =
                summary.and_then(|text| normalized_label_text::<256>("mcpTitle", text).ok());
            return Some(McpToolInfo {
                server,
                tool_name,
                tool_label,
                display_title,
            });
        }
    }

    let title_mcp_tool = mcp_title_tool_name(update);
    if !explicit_mcp && title_mcp_tool.is_none() {
        return None;
    }
    let raw_server = update
        .get("_meta")
        .and_then(Value::as_object)
        .and_then(|meta| meta.get("mcpServer"))
        .and_then(Value::as_str)
        .or_else(|| {
            update
                .get("rawInput")
                .and_then(Value::as_object)
                .and_then(|input| {
                    input
                        .get("ServerName")
                        .or_else(|| input.get("server_name"))
                        .or_else(|| input.get("server"))
                })
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|text| !text.is_empty())?;
    let server = normalized_label_text::<128>("mcpServer", raw_server).ok()?;
    let raw_tool = title_mcp_tool
        .or_else(|| {
            update
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|title| !title.is_empty() && !is_raw_mcp_title(title))
        })
        .unwrap_or("MCP tool");
    let tool_name = normalized_label_text::<128>("mcpTool", raw_tool).ok()?;
    let raw_label = summary.unwrap_or(raw_tool);
    let tool_label = normalized_label_text::<512>("toolLabel", raw_label).ok()?;
    let display_title =
        summary.and_then(|text| normalized_label_text::<256>("mcpTitle", text).ok());
    Some(McpToolInfo {
        server,
        tool_name,
        tool_label,
        display_title,
    })
}
