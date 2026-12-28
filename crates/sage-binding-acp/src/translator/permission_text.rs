use std::path::Component;

use serde_json::{Map, Value};

use sage_acp_protocol::{contract::SafeText, intent::ToolCategory};

use super::TranslationError;
use super::decode::fits_permission_payload;
use sage_acp_core::{
    CommandSummaryError, MessageFields, is_admitted_workspace_path, pending_file_action,
    push_pending_change, sanitize_permission_command_with_cwd, sanitize_permission_cwd,
    text_under_label,
};

pub(super) fn card_summary(
    label: &str,
    category: ToolCategory,
    tool: &Map<String, Value>,
    workspace_roots: &[&std::path::Path],
) -> Result<SafeText<65536>, TranslationError> {
    let shown = match category {
        ToolCategory::SwitchMode => with_text_content(label, tool),
        ToolCategory::Edit | ToolCategory::Create | ToolCategory::Delete => {
            let heading = pending_file_action(label).unwrap_or_else(|| label.to_owned());
            with_changes(heading, tool, workspace_roots)
        }
        _ => label.to_owned(),
    };
    Ok(SafeText::new("permissionSummary", shown)
        .or_else(|_| SafeText::new("permissionSummary", label))?)
}

fn with_changes(
    heading: String,
    tool: &Map<String, Value>,
    workspace_roots: &[&std::path::Path],
) -> String {
    let entries = |list| tool.list(list).into_iter().flatten();
    let path_of = |entry: &Value| entry.text("path").unwrap_or_default().to_owned();
    let shown = |path: &str| {
        sanitize_permission_cwd(path, workspace_roots).unwrap_or_else(|| "[redacted]".to_owned())
    };
    let changes: Vec<_> = entries("content")
        .filter(|entry| entry.text("type") == Some("diff"))
        .collect();
    let mut files: Vec<String> = if changes.is_empty() {
        entries("locations").map(path_of).collect()
    } else {
        changes.iter().copied().map(path_of).collect()
    };
    files.retain(|path| !path.trim().is_empty());
    let mut text = match files.as_slice() {
        [path] => naming_file(heading, path, workspace_roots, shown),
        _ => heading,
    };
    if changes.is_empty() && files.len() > 1 {
        for path in &files {
            text.extend(["\n", &shown(path)]);
        }
    }
    for change in &changes {
        let part = |key| change.text(key).unwrap_or_default();
        if changes.len() > 1 {
            text.extend(["\n", &shown(part("path"))]);
        }
        push_pending_change(&mut text, part("path"), part("oldText"), part("newText"));
    }
    text
}

fn naming_file(
    heading: String,
    path: &str,
    workspace_roots: &[&std::path::Path],
    shown: impl Fn(&str) -> String,
) -> String {
    if let Some(action) = heading.strip_suffix(" file?") {
        return format!("{action} {}?", shown(path));
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let mut parts = std::path::Path::new(path).components();
    let is_plain = !path.starts_with('~')
        && parts.all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    let is_below_project = is_plain || is_admitted_workspace_path(path, workspace_roots);
    if is_below_project && heading.contains(name) {
        return heading;
    }
    format!("{heading}\n{}", shown(path))
}

fn with_text_content(label: &str, tool: &Map<String, Value>) -> String {
    let text = tool
        .list("content")
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("content")?.get("text")?.as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    text_under_label(label, &text, fits_permission_payload)
}

pub(super) fn permission_command(
    tool: &Map<String, Value>,
    workspace_roots: &[&std::path::Path],
) -> Result<Option<SafeText<65536>>, TranslationError> {
    let Some(input) = tool.object("rawInput") else {
        return Ok(None);
    };
    let Some(command) = input
        .get("command")
        .or_else(|| input.get("CommandLine"))
        .or_else(|| input.get("cmd"))
        .and_then(Value::as_str)
        .filter(|command| !command.trim().is_empty())
    else {
        return Ok(None);
    };
    let cwd = input
        .get("cwd")
        .or_else(|| input.get("Cwd"))
        .or_else(|| input.get("WorkingDirectory"))
        .or_else(|| input.get("workingDirectory"))
        .or_else(|| input.get("working_directory"))
        .or_else(|| input.get("workdir"))
        .and_then(Value::as_str)
        .filter(|dir| !dir.trim().is_empty());
    let shown = match displayable_command(command, cwd, workspace_roots) {
        Ok(shown) => shown,
        Err(placeholder) => SafeText::new("permissionCommand", placeholder)?,
    };
    Ok(Some(shown))
}

fn displayable_command(
    command: &str,
    cwd: Option<&str>,
    workspace_roots: &[&std::path::Path],
) -> Result<SafeText<65536>, &'static str> {
    let shown = sanitize_permission_command_with_cwd(command, cwd, workspace_roots)
        .map_err(CommandSummaryError::placeholder)?;
    if !fits_permission_payload(shown.as_str()) {
        return Err(CommandSummaryError::TooLong.placeholder());
    }
    Ok(shown)
}
