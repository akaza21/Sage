use std::path::Path;

use sage_acp_protocol::{contract::SafeText, intent::ToolCategory};

use super::decode::{first_field, fits_permission_payload};
use super::{Fields, TranslationError};
use sage_acp_core::{
    CommandSummaryError, MessageFields, pending_file_action, push_pending_change,
    sanitize_permission_command_with_cwd, sanitize_permission_cwd, text_under_label,
};

pub(super) fn card_summary(
    label: &str,
    category: ToolCategory,
    tool: &Fields,
    workspace_roots: &[&Path],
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

fn with_changes(mut text: String, tool: &Fields, workspace_roots: &[&Path]) -> String {
    let content = tool.list("content").into_iter().flatten();
    let changes: Vec<_> = content
        .filter(|entry| entry.text("type") == Some("diff"))
        .collect();
    for change in &changes {
        let part = |key| change.text(key).unwrap_or_default();
        if changes.len() > 1 {
            let path = sanitize_permission_cwd(part("path"), workspace_roots);
            text.push('\n');
            text.push_str(path.as_deref().unwrap_or("Another file"));
        }
        push_pending_change(&mut text, part("path"), part("oldText"), part("newText"));
    }
    text
}

fn with_text_content(label: &str, tool: &Fields) -> String {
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
    tool: &Fields,
    workspace_roots: &[&Path],
) -> Result<Option<SafeText<65536>>, TranslationError> {
    let input = tool.object("rawInput");
    let written = |keys: &[&str]| {
        let text = first_field(input?, keys)?.as_str()?;
        (!text.trim().is_empty()).then_some(text)
    };
    let Some(command) = written(&["command", "CommandLine", "cmd"]) else {
        return Ok(None);
    };
    let cwd = written(&[
        "cwd",
        "Cwd",
        "WorkingDirectory",
        "workingDirectory",
        "working_directory",
        "workdir",
    ]);
    let refused = match sanitize_permission_command_with_cwd(command, cwd, workspace_roots) {
        Ok(shown) if fits_permission_payload(shown.as_str()) => return Ok(Some(shown)),
        Ok(_) => CommandSummaryError::TooLong,
        Err(refused) => refused,
    };
    Ok(Some(SafeText::new(
        "permissionCommand",
        refused.placeholder(),
    )?))
}
