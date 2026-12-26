use serde_json::Value;

use sage_acp_core::{
    MessageFields, compact_json, sanitize_command_summary_with_roots, sanitized_content_output,
};
use sage_acp_protocol::{contract::SafeText, intent::ToolCategory};

use super::collaboration_parse::has_structural_subagent_shape;
use super::decode::{filled, first_field};
use super::structural_tools::verified_write_file;
use super::tool_input::web_search_query;
use super::tool_mcp::{
    McpToolInfo, first_non_empty, mcp_title_tool_name, mcp_tool_info, meta_tool_names,
    tool_name_candidates,
};
use super::{Fields, ResourceMapper};

fn structural_subagent(update: &Fields) -> bool {
    has_structural_subagent_shape(update)
        || meta_tool_names(update)
            .any(|name| name.eq_ignore_ascii_case("task") || name.eq_ignore_ascii_case("agent"))
}

fn is_powershell_title(update: &Fields) -> bool {
    let title = update.text("title");
    title.is_some_and(|title| title.eq_ignore_ascii_case("PowerShell"))
}

pub(super) fn is_side_effect_other_tool_name(name: &str) -> bool {
    matches!(name.trim(), "schedule" | "manage_task")
}

pub(super) fn refine_category(
    base: ToolCategory,
    update: &Fields,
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
    let fallback = if is_powershell_title(update) {
        ToolCategory::Execute
    } else {
        ToolCategory::Other
    };
    classify_by_tool_name(update).unwrap_or(fallback)
}

pub(super) fn refine_permission_category(
    requested: Option<ToolCategory>,
    existing: Option<ToolCategory>,
    tool: &Fields,
) -> ToolCategory {
    let is_mcp = mcp_tool_info(tool, requested == Some(ToolCategory::Mcp)).is_some()
        || mcp_title_tool_name(tool).is_some();
    match requested {
        Some(ToolCategory::Execute) if is_mcp || existing == Some(ToolCategory::Mcp) => {
            ToolCategory::Mcp
        }
        Some(cat) => cat,
        None if is_mcp => ToolCategory::Mcp,
        None if is_powershell_title(tool) => ToolCategory::Execute,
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

fn classify_by_tool_name(update: &Fields) -> Option<ToolCategory> {
    tool_name_candidates(update)
        .chain(update.text("title"))
        .find_map(|name| classify_tool_name(name.trim()))
}

fn mcp_arguments(input: &Fields) -> Option<String> {
    let stated = first_field(input, &["Arguments", "arguments"]).filter(|args| !args.is_null());
    if let Some(args) = stated {
        return compact_json(args);
    }
    let mut rest = input.clone();
    rest.retain(|key, _| {
        !matches!(
            key.as_str(),
            "toolSummary"
                | "ServerName"
                | "server_name"
                | "server"
                | "ToolName"
                | "tool_name"
                | "tool"
        )
    });
    compact_json(&Value::Object(rest))
}

pub(super) fn structured_input_summary(
    category: ToolCategory,
    update: &Fields,
    resources: &impl ResourceMapper,
) -> Option<SafeText<65536>> {
    let input = update.object("rawInput")?;
    let stated = |keys: &[&str]| first_non_empty(input, keys).map(str::to_owned);
    let raw = match category {
        ToolCategory::Fetch => stated(&["Url", "url", "uri", "href"]),
        ToolCategory::Search => {
            stated(&["Query", "query", "Pattern", "pattern", "SearchPath", "path"])
        }
        ToolCategory::Mcp => mcp_arguments(input),
        ToolCategory::Think => {
            stated(&["question", "thought", "summary", "plan", "Prompt", "prompt"]).or_else(|| {
                let question = input.list("questions")?.first()?.text("question")?;
                filled(question).map(str::to_owned)
            })
        }
        ToolCategory::Subagent => stated(&[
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
        ]),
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
            let plain = path
                .strip_prefix(r"\\?\")
                .or_else(|| path.strip_prefix("//?/"));
            Some(plain.unwrap_or(path).to_owned())
        }
        ToolCategory::Execute => stated(&[
            "toolSummary",
            "Action",
            "action",
            "CronExpression",
            "Prompt",
        ]),
        ToolCategory::Other | ToolCategory::Extension => stated(&[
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
        ])
        .or_else(|| compact_json(&Value::Object(input.clone()))),
        _ => None,
    }?;
    let roots = resources.lexical_roots();
    let open_ended = matches!(
        category,
        ToolCategory::Mcp | ToolCategory::Other | ToolCategory::Extension
    );
    match sanitize_command_summary_with_roots(&raw, &roots) {
        Ok(shown) => SafeText::new("toolInput", filled(shown.as_str())?).ok(),
        Err(_) if open_ended => {
            let single = sanitized_content_output(&raw)
                .ok()?
                .replace(['\n', '\r'], " ");
            SafeText::new("toolInput", filled(&single)?).ok()
        }
        Err(_) => None,
    }
}

pub(crate) const PATH_KEYS: [&str; 11] = [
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
];

pub(super) fn raw_input_path(update: &Fields) -> Option<&str> {
    let input = update.object("rawInput")?;
    first_non_empty(input, &PATH_KEYS)
}
