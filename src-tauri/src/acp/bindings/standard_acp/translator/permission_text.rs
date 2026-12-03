//! What a permission card says about the tool it asks for, beyond the tool's
//! label: the text a mode switch carries (a plan to approve), and file
//! actions worded as the pending question they are.

use serde_json::{Map, Value};

use sage_acp_protocol::{contract::SafeText, intent::ToolCategory};

use super::TranslationError;
use super::decode::fits_permission_payload;
use crate::acp::bindings::command_summary::{CommandSummaryError, sanitize_command_summary};

/// The most characters of a mode switch's text a card shows.
const SWITCH_TEXT_CHARS: usize = 16_384;
const COMMAND_TOO_LONG: &str = "command too long to display";
const COMMAND_UNDISPLAYABLE: &str = "command cannot be displayed safely";
const COMMAND_HIDDEN: &str =
    "command hidden: contains content Sage will not display; review before approving";

/// The card summary for a tool named `label`.
pub(super) fn card_summary(
    label: &str,
    category: ToolCategory,
    tool: &Map<String, Value>,
) -> Result<SafeText<65536>, TranslationError> {
    let shown = match category {
        ToolCategory::SwitchMode => with_text_content(label, tool),
        ToolCategory::Edit | ToolCategory::Delete => {
            pending_file_action(label).unwrap_or_else(|| label.to_owned())
        }
        _ => label.to_owned(),
    };
    // Text the card cannot hold (a NUL in a plan) leaves the label.
    Ok(SafeText::new("permissionSummary", shown)
        .or_else(|_| SafeText::new("permissionSummary", label))?)
}

/// The label followed by the tool call's text content, cut to fit the card;
/// the label alone when the call carries no text.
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

/// A file action's label while it still waits for approval: "Edit a.rs?"
/// rather than the "Edited a.rs" its row reads once it ran.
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
) -> Result<Option<SafeText<65536>>, TranslationError> {
    let Some(command) = tool
        .get("rawInput")
        .and_then(Value::as_object)
        .and_then(|input| {
            input
                .get("command")
                .or_else(|| input.get("CommandLine"))
                .or_else(|| input.get("cmd"))
        })
        .and_then(Value::as_str)
        .filter(|command| !command.trim().is_empty())
    else {
        return Ok(None);
    };
    let shown = match displayable_command(command) {
        Ok(shown) => shown,
        Err(placeholder) => SafeText::new("permissionCommand", placeholder)?,
    };
    Ok(Some(shown))
}

fn displayable_command(command: &str) -> Result<SafeText<65536>, &'static str> {
    let shown = sanitize_command_summary(command).map_err(|error| match error {
        CommandSummaryError::TooLong => COMMAND_TOO_LONG,
        CommandSummaryError::Undisplayable => COMMAND_UNDISPLAYABLE,
        CommandSummaryError::Hidden => COMMAND_HIDDEN,
    })?;
    if !fits_permission_payload(shown.as_str()) {
        return Err(COMMAND_TOO_LONG);
    }
    Ok(shown)
}
