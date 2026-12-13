use serde_json::{Map, Value};

use sage_acp_core::{
    normalized_label_text, sanitize_command_summary_with_roots, sanitized_content_output,
};
use sage_acp_protocol::{contract::SafeText, intent::ToolCategory};

use super::ResourceMapper;
use super::decode::structural_subagent;
use super::structural_tools::{McpToolInfo, mcp_tool_info, verified_write_file};
use super::tool_input::web_search_query;

pub(super) fn refine_category(
    base: ToolCategory,
    update: &Map<String, Value>,
    mcp: Option<&McpToolInfo>,
    resources: &impl ResourceMapper,
) -> ToolCategory {
    if base == ToolCategory::Fetch && web_search_query(update).is_some() {
        return ToolCategory::WebSearch;
    }
    if matches!(base, ToolCategory::Other | ToolCategory::Execute)
        && (mcp.is_some() || mcp_title_tool_name(update).is_some())
    {
        return ToolCategory::Mcp;
    }
    if base != ToolCategory::Other {
        return base;
    }
    if structural_subagent(update) {
        return ToolCategory::Subagent;
    }
    if verified_write_file(update, resources) {
        return ToolCategory::Edit;
    }
    if let Some(inferred) = classify_by_tool_name(update) {
        return inferred;
    }
    if update
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|title| title.eq_ignore_ascii_case("PowerShell"))
    {
        return ToolCategory::Execute;
    }
    ToolCategory::Other
}

pub(super) fn refine_permission_category(
    requested: Option<ToolCategory>,
    existing: Option<ToolCategory>,
    tool: &Map<String, Value>,
) -> ToolCategory {
    let is_mcp = mcp_tool_info(tool, requested == Some(ToolCategory::Mcp)).is_some()
        || mcp_title_tool_name(tool).is_some();
    match requested {
        Some(ToolCategory::Execute) if is_mcp || existing == Some(ToolCategory::Mcp) => {
            ToolCategory::Mcp
        }
        Some(cat) => cat,
        None if is_mcp => ToolCategory::Mcp,
        None if tool
            .get("title")
            .and_then(Value::as_str)
            .is_some_and(|title| title.eq_ignore_ascii_case("PowerShell")) =>
        {
            ToolCategory::Execute
        }
        None => existing.unwrap_or(ToolCategory::Other),
    }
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

fn classify_by_tool_name(update: &Map<String, Value>) -> Option<ToolCategory> {
    for raw in tool_name_candidates(update) {
        let name = raw.trim();
        let cat = match name {
            "read_file" | "read_resource" | "read_terminal" | "view_file" | "view_file_outline"
            | "view_code_item" => Some(ToolCategory::Read),
            "edit_file"
            | "write_file"
            | "write_to_file"
            | "replace_file_content"
            | "multi_replace_file_content" => Some(ToolCategory::Edit),
            "delete_file" => Some(ToolCategory::Delete),
            "move_file" => Some(ToolCategory::Move),
            "run_command" | "command_status" | "send_command_input" | "schedule"
            | "manage_task" | "PowerShell" | "powershell" => Some(ToolCategory::Execute),
            "search_web" | "web_search" => Some(ToolCategory::WebSearch),
            "read_url_content" | "browser" | "open_browser_url" | "read_browser_page"
            | "fetch_url" => Some(ToolCategory::Fetch),
            "grep_search"
            | "find_by_name"
            | "list_dir"
            | "search_code"
            | "list_resources"
            | "search_marketplace"
            | "list_plugin_accounts" => Some(ToolCategory::Search),
            "invoke_subagent" | "define_subagent" | "manage_subagents" | "send_message"
            | "swarm" | "post_message" | "read_board" | "swarm_wait" | "browser_subagent"
            | "run_workflow" => Some(ToolCategory::Subagent),
            "ask_question" | "thought" | "plan" => Some(ToolCategory::Think),
            "image" | "view_image" | "generate_image" => Some(ToolCategory::ImageView),
            "call_mcp_tool" => Some(ToolCategory::Mcp),
            _ => None,
        };
        if cat.is_some() {
            return cat;
        }
    }
    None
}

pub(super) fn call_mcp_tool_info(update: &Map<String, Value>) -> Option<McpToolInfo> {
    let is_call_mcp = tool_name_candidates(update).any(|n| n.trim() == "call_mcp_tool");
    if !is_call_mcp {
        return None;
    }
    let input = update.get("rawInput").and_then(Value::as_object)?;
    let raw_server = first_non_empty(input, &["ServerName", "server_name", "server"])?;
    let raw_tool = first_non_empty(input, &["ToolName", "tool_name", "tool"])
        .or_else(|| first_non_empty(input, &["toolSummary"]))
        .unwrap_or("MCP tool");
    let server = normalized_label_text::<128>("mcpServer", raw_server).ok()?;
    let tool_label = normalized_label_text::<512>("toolLabel", raw_tool).ok()?;
    Some(McpToolInfo { server, tool_label })
}

pub(super) fn structured_input_summary(
    category: ToolCategory,
    update: &Map<String, Value>,
    resources: &impl ResourceMapper,
) -> Option<SafeText<65536>> {
    let input = update.get("rawInput").and_then(Value::as_object)?;
    let raw = match category {
        ToolCategory::Fetch => {
            first_non_empty(input, &["Url", "url", "uri", "href"]).map(str::to_owned)
        }
        ToolCategory::Search => first_non_empty(
            input,
            &["Query", "query", "Pattern", "pattern", "SearchPath", "path"],
        )
        .map(str::to_owned),
        ToolCategory::Mcp => {
            let args = input
                .get("Arguments")
                .or_else(|| input.get("arguments"))
                .filter(|v| !v.is_null());
            if let Some(args) = args {
                compact_value_summary(args)
            } else {
                let filtered: Map<String, Value> = input
                    .iter()
                    .filter(|(k, _)| {
                        !matches!(
                            k.as_str(),
                            "toolSummary"
                                | "ServerName"
                                | "server_name"
                                | "server"
                                | "ToolName"
                                | "tool_name"
                                | "tool"
                        )
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                (!filtered.is_empty())
                    .then(|| Value::Object(filtered))
                    .and_then(|v| compact_value_summary(&v))
            }
        }
        ToolCategory::Think => first_non_empty(
            input,
            &["question", "thought", "summary", "plan", "Prompt", "prompt"],
        )
        .map(str::to_owned)
        .or_else(|| {
            input
                .get("questions")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|q| q.get("question").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        }),
        ToolCategory::Subagent => first_non_empty(
            input,
            &[
                "name",
                "Name",
                "action",
                "Action",
                "Role",
                "role",
                "text",
                "message",
                "Description",
                "description",
                "TaskName",
            ],
        )
        .map(str::to_owned),
        ToolCategory::Read
        | ToolCategory::Edit
        | ToolCategory::Delete
        | ToolCategory::Move
        | ToolCategory::ImageView => {
            let path = raw_input_path(update)?;
            if let Ok(res) = resources.map_existing(path) {
                return SafeText::new("toolInput", res.relative_path.as_str()).ok();
            }
            if let Some(res) = resources.map_missing_display(path) {
                return SafeText::new("toolInput", res.relative_path.as_str()).ok();
            }
            Some(
                path.strip_prefix(r"\\?\")
                    .or_else(|| path.strip_prefix("//?/"))
                    .unwrap_or(path)
                    .to_owned(),
            )
        }
        ToolCategory::Execute => first_non_empty(
            input,
            &[
                "toolSummary",
                "Action",
                "action",
                "CronExpression",
                "Prompt",
            ],
        )
        .map(str::to_owned),
        ToolCategory::Other | ToolCategory::Extension => first_non_empty(
            input,
            &[
                "command",
                "CommandLine",
                "cmd",
                "Path",
                "path",
                "file_path",
                "Url",
                "url",
                "Query",
                "query",
                "toolSummary",
            ],
        )
        .map(str::to_owned)
        .or_else(|| compact_value_summary(&Value::Object(input.clone()))),
        _ => None,
    }?;
    let roots = resources.lexical_roots();
    if let Ok(shown) = sanitize_command_summary_with_roots(&raw, &roots) {
        let trimmed = shown.as_str().trim();
        return (!trimmed.is_empty())
            .then(|| SafeText::new("toolInput", trimmed).ok())
            .flatten();
    }
    if matches!(
        category,
        ToolCategory::Mcp | ToolCategory::Other | ToolCategory::Extension
    ) && let Ok(sanitized) = sanitized_content_output(&raw)
    {
        let single = sanitized.replace(['\n', '\r'], " ");
        let trimmed = single.trim();
        return (!trimmed.is_empty())
            .then(|| SafeText::new("toolInput", trimmed).ok())
            .flatten();
    }
    None
}

pub(super) fn raw_input_path(update: &Map<String, Value>) -> Option<&str> {
    let input = update.get("rawInput").and_then(Value::as_object)?;
    first_non_empty(
        input,
        &[
            "Path",
            "path",
            "file_path",
            "filePath",
            "FilePath",
            "TargetFile",
            "target_file",
            "AbsolutePath",
            "absolute_path",
            "ImagePath",
            "filepath",
        ],
    )
}

fn first_non_empty<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| {
        map.get(*k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty() && !v.contains('\0'))
    })
}

fn compact_value_summary(val: &Value) -> Option<String> {
    if val.as_object().is_some_and(Map::is_empty) {
        return None;
    }
    let raw = match val {
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).ok()?,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return None;
    }
    let mut end = trimmed.len().min(512);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(if end < trimmed.len() {
        format!("{}…", &trimmed[..end])
    } else {
        trimmed.to_owned()
    })
}
