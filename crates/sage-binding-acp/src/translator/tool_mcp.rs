use sage_acp_core::{MessageFields, normalized_label_text};
use sage_acp_protocol::contract::SafeText;

use super::Fields;
use super::decode::{filled, first_field, first_text};

pub(super) struct McpToolInfo {
    pub(super) server: SafeText<128>,
    pub(super) tool_name: SafeText<128>,
    pub(super) tool_label: SafeText<512>,
    pub(super) display_title: Option<SafeText<256>>,
}

impl McpToolInfo {
    fn new(server: &str, tool: &str, label: &str, summary: Option<&str>) -> Option<Self> {
        Some(Self {
            server: normalized_label_text("mcpServer", server).ok()?,
            tool_name: normalized_label_text("mcpTool", tool).ok()?,
            tool_label: normalized_label_text("toolLabel", label).ok()?,
            display_title: summary
                .and_then(|summary| normalized_label_text("mcpTitle", summary).ok()),
        })
    }
}

pub(super) fn meta_tool_names(update: &Fields) -> impl Iterator<Item = &str> {
    let meta = update.object("_meta");
    let nested = move |agent| meta?.get(agent)?.text("toolName");
    let names = [
        meta.and_then(|meta| meta.text("toolName")),
        nested("claudeCode"),
        nested("opencode"),
    ];
    names.into_iter().flatten()
}

pub(crate) fn tool_name_candidates(update: &Fields) -> impl Iterator<Item = &str> {
    update
        .text("name")
        .into_iter()
        .chain(meta_tool_names(update))
}

pub(super) fn mcp_title_tool_name(update: &Fields) -> Option<&str> {
    let title = update.text("title")?.trim();
    for prefix in ["mcp tool ", "mcp: "] {
        let stated = title.get(..prefix.len());
        if stated.is_some_and(|stated| stated.eq_ignore_ascii_case(prefix)) {
            return filled(&title[prefix.len()..]);
        }
    }
    title.eq_ignore_ascii_case("mcp tool").then_some("MCP tool")
}

pub(super) fn bare_tool_title(title: &str) -> &str {
    let title = title.trim();
    title
        .strip_prefix("Run ")
        .or_else(|| title.strip_prefix("run "))
        .unwrap_or(title)
}

pub(super) fn is_raw_mcp_title(title: &str) -> bool {
    bare_tool_title(title).starts_with("mcp_")
}

pub(crate) fn parse_mcp_tool_name(raw: &str) -> Option<(&str, &str)> {
    let parts = match raw.strip_prefix("mcp__") {
        Some(rest) => rest.split_once("__"),
        None => raw.strip_prefix("mcp_")?.split_once('_'),
    };
    parts.filter(|(server, tool)| !server.is_empty() && !tool.is_empty())
}

pub(super) fn first_non_empty<'a>(map: &'a Fields, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| filled(map.text(key)?).filter(|text| !text.contains('\0')))
}

const SERVER_KEYS: [&str; 3] = ["ServerName", "server_name", "server"];

fn call_mcp_tool_info(update: &Fields) -> Option<McpToolInfo> {
    if !tool_name_candidates(update).any(|name| name.trim() == "call_mcp_tool") {
        return None;
    }
    let input = update.object("rawInput")?;
    let server = first_non_empty(input, &SERVER_KEYS)?;
    let summary = first_non_empty(input, &["toolSummary"]);
    let tool = first_non_empty(input, &["ToolName", "tool_name", "tool"]);
    let label = tool.or(summary).unwrap_or("MCP tool");
    McpToolInfo::new(server, tool.unwrap_or("MCP tool"), label, summary)
}

pub(super) fn mcp_tool_info(update: &Fields, explicit_mcp: bool) -> Option<McpToolInfo> {
    if let Some(info) = call_mcp_tool_info(update) {
        return Some(info);
    }
    let input = update.object("rawInput");
    let summary = input.and_then(|input| first_text(input, &["toolSummary"]));
    if let Some((server, tool)) = tool_name_candidates(update).find_map(parse_mcp_tool_name) {
        return McpToolInfo::new(server, tool, summary.unwrap_or(tool), summary);
    }
    let titled = mcp_title_tool_name(update);
    if !explicit_mcp && titled.is_none() {
        return None;
    }
    let server = update
        .object("_meta")
        .and_then(|meta| meta.text("mcpServer"))
        .or_else(|| first_field(input?, &SERVER_KEYS)?.as_str())
        .and_then(filled)?;
    let tool = titled
        .or_else(|| filled(update.text("title")?).filter(|title| !is_raw_mcp_title(title)))
        .unwrap_or("MCP tool");
    McpToolInfo::new(server, tool, summary.unwrap_or(tool), summary)
}
