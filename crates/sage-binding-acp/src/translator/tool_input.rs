use std::path::Path;

use serde_json::Value;

use sage_acp_core::{MessageFields, sanitize_command_summary_with_roots};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{SafeResourceLocation, ToolCategory, UnavailableResourceReason},
};
use sage_core::limits::LIMITS;

use super::decode::{filled, first_field};
use super::events::block_text;
use super::tool_snapshots::unwrap_command_envelope;
use super::{Fields, ResourceMapper};

const COMMAND_KEYS: [&str; 3] = ["command", "CommandLine", "cmd"];

pub(super) fn command_input_patch(
    category: ToolCategory,
    update: &Fields,
    has_existing_input: bool,
    resources: &impl ResourceMapper,
) -> Option<Option<SafeText<65536>>> {
    let roots = resources.lexical_roots();
    let shown = |command| sanitized_tool_input(command, &roots);
    if category == ToolCategory::WebSearch {
        return web_search_query(update).map(shown);
    }
    if category != ToolCategory::Execute {
        return None;
    }
    if let Some(input) = update.get("rawInput") {
        let command = first_field(input.as_object()?, &COMMAND_KEYS)?;
        return Some(command.as_str().and_then(shown));
    }
    let title = filled(update.text("title")?)
        .filter(|title| !has_existing_input && !is_generic_execute_title(title))?;
    shown(title).map(Some)
}

pub(super) fn command_cwd(
    update: &Fields,
    resources: &impl ResourceMapper,
) -> Option<SafeResourceLocation> {
    let keys = ["cwd", "Cwd", "workdir", "WorkingDirectory"];
    let path = first_field(update.object("rawInput")?, &keys)?
        .as_str()
        .filter(|path| {
            !path.is_empty()
                && path.len() <= LIMITS.wire.absolute_path_bytes_native_only as usize
                && !path.contains('\0')
        })?;
    let resource = match resources.map_existing(path) {
        Err(UnavailableResourceReason::Missing) => resources.map_missing_display(path),
        mapped => mapped.ok(),
    }?;
    Some(SafeResourceLocation::Resource { resource })
}

fn is_generic_execute_title(title: &str) -> bool {
    matches!(
        title.to_ascii_lowercase().as_str(),
        "run" | "run command" | "command tool" | "powershell" | "bash" | "sh" | "terminal"
    )
}

pub(super) fn command_exit_code(update: &Fields) -> Option<i32> {
    let output = update.get("rawOutput");
    let stated = output.and_then(Value::as_object).and_then(|output| {
        first_field(output, &["exitCode", "exit_code"])
            .or_else(|| {
                let meta = output.object("metadata")?;
                first_field(meta, &["exit", "exitCode", "exit_code"])
            })?
            .as_i64()?
            .try_into()
            .ok()
    });
    let entry_text = |entry| entry_output(entry)?.as_str();
    let content = update.list("content").into_iter().flatten();
    stated.or_else(|| {
        output
            .and_then(|output| output.as_str().or_else(|| output.text("output")))
            .into_iter()
            .chain(content.filter_map(entry_text))
            .find_map(|text| unwrap_command_envelope(text).0)
    })
}

fn entry_output(entry: &Value) -> Option<&Value> {
    entry.get("output").or_else(|| block_text(entry))
}

pub(super) fn web_search_query(update: &Fields) -> Option<&str> {
    let input = update.object("rawInput")?;
    if first_field(input, &["url", "Url"]).is_some() {
        return None;
    }
    let query = first_field(input, &["query", "Query"])?.as_str()?;
    (!query.trim().is_empty()).then_some(query)
}

fn sanitized_tool_input(text: &str, roots: &[&Path]) -> Option<SafeText<65536>> {
    let shown = sanitize_command_summary_with_roots(text, roots).ok()?;
    SafeText::new("toolInput", filled(shown.as_str())?).ok()
}
