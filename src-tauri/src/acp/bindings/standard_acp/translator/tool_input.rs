use serde_json::{Map, Value};

use super::{ResourceMapper, StandardAcpTranslator};
use crate::acp::bindings::command_summary::sanitize_command_summary;
use sage_acp_protocol::{
    contract::SafeText,
    intent::{SafeResourceLocation, ToolCategory, UnavailableResourceReason},
};
use sage_core::limits::LIMITS;

/// ACP leaves `rawInput` free-form; an execute tool's command string (`command`,
/// `CommandLine`, or `cmd`) is read generically for every agent rather than per
/// harness, with a non-generic `title` fallback when `rawInput` is absent.
pub(super) fn command_input_patch(
    category: ToolCategory,
    update: &Map<String, Value>,
    has_existing_input: bool,
) -> Option<Option<SafeText<65536>>> {
    if category == ToolCategory::WebSearch {
        return web_search_query(update).map(sanitized_command_input);
    }
    if category != ToolCategory::Execute {
        return None;
    }
    if let Some(raw_input) = update.get("rawInput") {
        let input = raw_input.as_object()?;
        let command = input
            .get("command")
            .or_else(|| input.get("CommandLine"))
            .or_else(|| input.get("cmd"))?;
        return Some(command.as_str().and_then(sanitized_command_input));
    }
    if has_existing_input {
        return None;
    }
    let title = update.get("title")?.as_str()?.trim();
    if title.is_empty() || is_generic_execute_title(title) {
        return None;
    }
    sanitized_command_input(title).map(Some)
}

/// Maps an execute tool's optional working directory (`cwd` / `Cwd` /
/// `WorkingDirectory`) into a workspace-safe resource location, never retaining
/// raw outside-workspace native paths.
pub(super) fn command_cwd(
    update: &Map<String, Value>,
    resources: &impl ResourceMapper,
) -> Option<SafeResourceLocation> {
    let input = update.get("rawInput")?.as_object()?;
    let path = input
        .get("cwd")
        .or_else(|| input.get("Cwd"))
        .or_else(|| input.get("WorkingDirectory"))
        .and_then(Value::as_str)
        .filter(|path| {
            !path.is_empty()
                && path.len() <= LIMITS.wire.absolute_path_bytes_native_only as usize
                && !path.contains('\0')
        })?;
    match resources.map_absolute(path) {
        Ok(resource) => Some(SafeResourceLocation::Resource { resource }),
        Err(UnavailableResourceReason::Missing) => resources
            .map_missing_display(path)
            .map(|resource| SafeResourceLocation::Resource { resource }),
        Err(_) => None,
    }
}

fn is_generic_execute_title(title: &str) -> bool {
    matches!(
        title.to_ascii_lowercase().as_str(),
        "run" | "run command" | "command tool" | "powershell" | "bash" | "sh" | "terminal"
    )
}

/// The exit status an execute tool reports in `rawOutput`, in the ACP
/// `TerminalExitStatus` spelling (`exitCode`) or the snake-case one agents
/// that run commands themselves use.
pub(super) fn command_exit_code(update: &Map<String, Value>) -> Option<i32> {
    if let Some(output) = update.get("rawOutput").and_then(Value::as_object) {
        return output
            .get("exitCode")
            .or_else(|| output.get("exit_code"))?
            .as_i64()
            .and_then(|code| i32::try_from(code).ok());
    }
    if let Some(raw) = update.get("rawOutput").and_then(Value::as_str)
        && let (Some(code), _) = super::tool_snapshots::unwrap_command_envelope(raw)
    {
        return Some(code);
    }
    if let Some(content) = update.get("content").and_then(Value::as_array) {
        for entry in content {
            if let Some(text) = entry
                .get("output")
                .or_else(|| entry.get("text"))
                .or_else(|| entry.pointer("/content/text"))
                .and_then(Value::as_str)
                && let (Some(code), _) = super::tool_snapshots::unwrap_command_envelope(text)
            {
                return Some(code);
            }
        }
    }
    None
}

/// A standard ACP `fetch` tool whose raw input carries a query and no URL is
/// a web search. Only protocol fields decide this, never the harness name.
pub(super) fn web_search_query(update: &Map<String, Value>) -> Option<&str> {
    let input = update.get("rawInput")?.as_object()?;
    if input.contains_key("url") {
        return None;
    }
    input
        .get("query")?
        .as_str()
        .filter(|query| !query.trim().is_empty())
}

impl StandardAcpTranslator {
    pub(super) fn set_command_input(&mut self, id: &str, input: Option<SafeText<65536>>) {
        match input {
            Some(input) => self.tool_inputs.insert(id.to_owned(), input),
            None => self.tool_inputs.remove(id),
        };
    }
}

fn sanitized_command_input(command: &str) -> Option<SafeText<65536>> {
    let shown = sanitize_command_summary(command).ok()?;
    let text = shown.as_str().trim();
    if text.is_empty() {
        return None;
    }
    SafeText::new("toolInput", text).ok()
}
