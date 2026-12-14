use serde_json::{Map, Value};

use super::{ResourceMapper, StandardAcpTranslator};
use sage_acp_core::sanitize_command_summary_with_roots;
use sage_acp_protocol::{
    contract::SafeText,
    intent::{SafeResourceLocation, ToolCategory, UnavailableResourceReason},
};
use sage_core::limits::LIMITS;

pub(super) fn command_input_patch(
    category: ToolCategory,
    update: &Map<String, Value>,
    has_existing_input: bool,
    resources: &impl ResourceMapper,
) -> Option<Option<SafeText<65536>>> {
    if category == ToolCategory::WebSearch {
        return web_search_query(update).map(|q| sanitized_command_input(q, resources));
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
        return Some(
            command
                .as_str()
                .and_then(|cmd| sanitized_command_input(cmd, resources)),
        );
    }
    if has_existing_input {
        return None;
    }
    let title = update.get("title")?.as_str()?.trim();
    if title.is_empty() || is_generic_execute_title(title) {
        return None;
    }
    sanitized_command_input(title, resources).map(Some)
}

pub(super) fn command_cwd(
    update: &Map<String, Value>,
    resources: &impl ResourceMapper,
) -> Option<SafeResourceLocation> {
    let input = update.get("rawInput")?.as_object()?;
    let path = input
        .get("cwd")
        .or_else(|| input.get("Cwd"))
        .or_else(|| input.get("workdir"))
        .or_else(|| input.get("WorkingDirectory"))
        .and_then(Value::as_str)
        .filter(|path| {
            !path.is_empty()
                && path.len() <= LIMITS.wire.absolute_path_bytes_native_only as usize
                && !path.contains('\0')
        })?;
    match resources.map_existing(path) {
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

pub(super) fn command_exit_code(update: &Map<String, Value>) -> Option<i32> {
    if let Some(output) = update.get("rawOutput").and_then(Value::as_object) {
        let meta = output.get("metadata").and_then(Value::as_object);
        if let Some(code) = output
            .get("exitCode")
            .or_else(|| output.get("exit_code"))
            .or_else(|| {
                meta.and_then(|m| {
                    m.get("exit")
                        .or_else(|| m.get("exitCode"))
                        .or_else(|| m.get("exit_code"))
                })
            })
            .and_then(Value::as_i64)
            .and_then(|code| i32::try_from(code).ok())
        {
            return Some(code);
        }
        if let Some(raw) = output.get("output").and_then(Value::as_str)
            && let (Some(code), _) = super::tool_snapshots::unwrap_command_envelope(raw)
        {
            return Some(code);
        }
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

pub(super) fn web_search_query(update: &Map<String, Value>) -> Option<&str> {
    let input = update.get("rawInput")?.as_object()?;
    if input.contains_key("url") || input.contains_key("Url") {
        return None;
    }
    input
        .get("query")
        .or_else(|| input.get("Query"))?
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

fn sanitized_command_input(
    command: &str,
    resources: &impl ResourceMapper,
) -> Option<SafeText<65536>> {
    let roots = resources.lexical_roots();
    let shown = sanitize_command_summary_with_roots(command, &roots).ok()?;
    let text = shown.as_str().trim();
    if text.is_empty() {
        return None;
    }
    SafeText::new("toolInput", text).ok()
}

pub(super) fn extract_raw_output_text(value: &Value) -> Option<String> {
    let max_bytes = LIMITS.wire.frame_bytes as usize;
    match value {
        Value::Null => None,
        Value::String(s) => (!s.trim().is_empty()).then(|| s.clone()),
        Value::Array(items) => {
            let joined = super::tool_snapshots::join_bounded_blocks(
                items
                    .iter()
                    .filter_map(super::tool_snapshots::content_block_text),
                max_bytes,
            );
            if !joined.trim().is_empty() {
                return Some(joined);
            }
            (!items.is_empty()).then(|| bounded_json(value, max_bytes))?
        }
        Value::Object(obj) => {
            if let Some(arr) = obj.get("content").and_then(Value::as_array) {
                let joined = super::tool_snapshots::join_bounded_blocks(
                    arr.iter()
                        .filter_map(super::tool_snapshots::content_block_text),
                    max_bytes,
                );
                if !joined.trim().is_empty() {
                    return Some(joined);
                }
            }
            if let Some(err) = obj.get("error")
                && let Some(msg) = err
                    .as_str()
                    .or_else(|| err.get("message").and_then(Value::as_str))
                    .filter(|s| !s.trim().is_empty())
            {
                return Some(msg.to_owned());
            }
            for key in [
                "output", "result", "text", "message", "summary", "stderr", "stdout",
            ] {
                if let Some(text) = obj
                    .get(key)
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    return Some(text.to_owned());
                }
            }
            if let Some(structured) = obj.get("structuredContent").filter(|v| !v.is_null()) {
                return bounded_json(structured, max_bytes);
            }
            (!obj.is_empty()).then(|| bounded_json(value, max_bytes))?
        }
        other => bounded_json(other, max_bytes),
    }
}

fn bounded_json(value: &Value, max_bytes: usize) -> Option<String> {
    let raw = serde_json::to_string(value).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" || trimmed == "[]" {
        return None;
    }
    if trimmed.len() <= max_bytes {
        return Some(trimmed.to_owned());
    }
    let mut end = max_bytes;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(trimmed[..end].to_owned())
}
