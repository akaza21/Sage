use serde_json::{Map, Value};

use sage_acp_core::{sanitize_command_summary_with_roots, sanitized_content_output};
use sage_acp_protocol::{contract::SafeText, intent::ToolCategory};

use super::ResourceMapper;
use super::decode::structural_subagent;
use super::structural_tools::verified_write_file;
use super::tool_input::web_search_query;
use super::tool_mcp::{
    McpToolInfo, first_non_empty, mcp_title_tool_name, mcp_tool_info, tool_name_candidates,
};

pub(super) fn is_side_effect_other_tool_name(name: &str) -> bool {
    matches!(name.trim(), "schedule" | "manage_task")
}

pub(super) fn refine_category(
    base: ToolCategory,
    update: &Map<String, Value>,
    mcp: Option<&McpToolInfo>,
    resources: &impl ResourceMapper,
) -> ToolCategory {
    if base == ToolCategory::Fetch && web_search_query(update).is_some() {
        return ToolCategory::WebSearch;
    }
    if base == ToolCategory::Search
        && classify_by_tool_name(update) == Some(ToolCategory::WebSearch)
    {
        return ToolCategory::WebSearch;
    }
    if matches!(base, ToolCategory::Read | ToolCategory::Search)
        && classify_by_tool_name(update) == Some(ToolCategory::List)
    {
        return ToolCategory::List;
    }
    if base == ToolCategory::Think && structural_subagent(update) {
        return ToolCategory::Subagent;
    }
    if matches!(base, ToolCategory::Other | ToolCategory::Execute)
        && (mcp.is_some() || mcp_title_tool_name(update).is_some())
    {
        return ToolCategory::Mcp;
    }
    if base == ToolCategory::Execute
        && tool_name_candidates(update).any(is_side_effect_other_tool_name)
    {
        return ToolCategory::Other;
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

fn classify_tool_name(name: &str) -> Option<ToolCategory> {
    match name {
        "read_file" | "read_resource" | "read_terminal" | "view_file" | "view_file_outline"
        | "view_code_item" | "read" | "todoread" => Some(ToolCategory::Read),
        "edit_file"
        | "write_file"
        | "write_to_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "edit"
        | "multiedit"
        | "write"
        | "apply_patch"
        | "patch" => Some(ToolCategory::Edit),
        "delete_file" => Some(ToolCategory::Delete),
        "move_file" => Some(ToolCategory::Move),
        "list" | "list_dir" => Some(ToolCategory::List),
        "run_command" | "command_status" | "send_command_input" | "bash" | "PowerShell"
        | "powershell" => Some(ToolCategory::Execute),
        "search_web" | "web_search" | "websearch" => Some(ToolCategory::WebSearch),
        "read_url_content" | "browser" | "open_browser_url" | "read_browser_page" | "fetch_url"
        | "webfetch" => Some(ToolCategory::Fetch),
        "grep_search"
        | "find_by_name"
        | "search_code"
        | "list_resources"
        | "search_marketplace"
        | "list_plugin_accounts"
        | "grep"
        | "glob" => Some(ToolCategory::Search),
        "invoke_subagent" | "define_subagent" | "manage_subagents" | "send_message" | "swarm"
        | "post_message" | "read_board" | "swarm_wait" | "browser_subagent" | "run_workflow"
        | "task" => Some(ToolCategory::Subagent),
        "ask_question" | "thought" | "plan" => Some(ToolCategory::Think),
        "image" | "view_image" | "generate_image" => Some(ToolCategory::ImageView),
        "call_mcp_tool" => Some(ToolCategory::Mcp),
        name if is_side_effect_other_tool_name(name) => Some(ToolCategory::Other),
        "skill" | "todowrite" | "question" | "lsp" | "codesearch" | "batch" => {
            Some(ToolCategory::Other)
        }
        _ => None,
    }
}

fn classify_by_tool_name(update: &Map<String, Value>) -> Option<ToolCategory> {
    for raw in tool_name_candidates(update) {
        if let Some(cat) = classify_tool_name(raw.trim()) {
            return Some(cat);
        }
    }
    update
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .and_then(classify_tool_name)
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
        | ToolCategory::List
        | ToolCategory::Edit
        | ToolCategory::Create
        | ToolCategory::Delete
        | ToolCategory::Move
        | ToolCategory::ImageView => {
            let path = raw_input_path(update)?;
            if resources.map_existing(path).is_ok() || resources.map_missing_display(path).is_some()
            {
                return None;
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
                "Action",
                "action",
                "CronExpression",
                "Prompt",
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
