use serde_json::{Map, Value};

use sage_acp_protocol::{contract::SafeText, intent::ToolCategory};

use super::TranslationError;
use super::decode::fits_permission_payload;
use sage_acp_core::{CommandSummaryError, sanitize_permission_command_with_cwd};

const SWITCH_TEXT_CHARS: usize = 16_384;
const COMMAND_TOO_LONG: &str = "command too long to display";
const COMMAND_UNDISPLAYABLE: &str = "command cannot be displayed safely";
const COMMAND_HIDDEN: &str =
    "command hidden: contains content Sage will not display; review before approving";

pub(super) fn card_summary(
    label: &str,
    category: ToolCategory,
    tool: &Map<String, Value>,
) -> Result<SafeText<65536>, TranslationError> {
    let shown = match category {
        ToolCategory::SwitchMode => with_text_content(label, tool),
        ToolCategory::Edit | ToolCategory::Create | ToolCategory::Delete => {
            pending_file_action(label).unwrap_or_else(|| label.to_owned())
        }
        _ => label.to_owned(),
    };
    Ok(SafeText::new("permissionSummary", shown)
        .or_else(|_| SafeText::new("permissionSummary", label))?)
}

fn with_text_content(label: &str, tool: &Map<String, Value>) -> String {
    let text = tool
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("content")?.get("text")?.as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut limit = SWITCH_TEXT_CHARS;
    while limit > 0 && !text.is_empty() {
        let mut shown = format!("{label}\n\n");
        shown.extend(text.chars().take(limit));
        if text.chars().nth(limit).is_some() {
            shown.push('…');
        }
        if fits_permission_payload(&shown) {
            return shown;
        }
        limit /= 2;
    }
    label.to_owned()
}

fn pending_file_action(label: &str) -> Option<String> {
    [
        ("Edited ", "Edit "),
        ("Created ", "Create "),
        ("Deleted ", "Delete "),
    ]
    .into_iter()
    .find_map(|(done, ask)| label.strip_prefix(done).map(|path| format!("{ask}{path}?")))
}

pub(super) fn permission_command(
    tool: &Map<String, Value>,
    workspace_roots: &[&std::path::Path],
) -> Result<Option<SafeText<65536>>, TranslationError> {
    let Some(input) = tool.get("rawInput").and_then(Value::as_object) else {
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
    let shown =
        sanitize_permission_command_with_cwd(command, cwd, workspace_roots).map_err(|error| {
            match error {
                CommandSummaryError::TooLong => COMMAND_TOO_LONG,
                CommandSummaryError::Undisplayable => COMMAND_UNDISPLAYABLE,
                CommandSummaryError::Hidden => COMMAND_HIDDEN,
            }
        })?;
    if !fits_permission_payload(shown.as_str()) {
        return Err(COMMAND_TOO_LONG);
    }
    Ok(shown)
}
