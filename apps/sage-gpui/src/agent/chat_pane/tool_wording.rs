//! Words for a tool call that follow its state, so a row never reports work that has not happened.

use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::ToolPresentation;

use super::tool_detail::format_file_tool_display;

/// The done, running and plain form of what a file tool does, such as `Edited`, `Editing`, `edit`.
fn file_verbs(
    presentation: &ToolPresentation,
) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match presentation {
        ToolPresentation::Edit { .. } => ("Edited", "Editing", "edit"),
        ToolPresentation::Create { .. } => ("Created", "Creating", "create"),
        ToolPresentation::Delete { .. } => ("Deleted", "Deleting", "delete"),
        ToolPresentation::Move { .. } => ("Moved", "Moving", "move"),
        ToolPresentation::Read { .. } => ("Read", "Reading", "read"),
        ToolPresentation::List { .. } => ("Listed", "Listing", "list"),
        ToolPresentation::ImageView { .. } => ("Viewed", "Viewing", "view"),
        _ => return None,
    })
}

/// The line of a file tool, or `None` for any other tool.
pub fn file_tool_line(
    presentation: &ToolPresentation,
    state: Option<ToolState>,
    input_summary: Option<&str>,
) -> Option<String> {
    let (done, running, plain) = file_verbs(presentation)?;
    let (ToolPresentation::Edit {
        label, resources, ..
    }
    | ToolPresentation::Create {
        label, resources, ..
    }
    | ToolPresentation::Delete {
        label, resources, ..
    }
    | ToolPresentation::Move {
        label, resources, ..
    }
    | ToolPresentation::Read {
        label, resources, ..
    }
    | ToolPresentation::List {
        label, resources, ..
    }
    | ToolPresentation::ImageView { label, resources }) = presentation
    else {
        return None;
    };
    let verb = match state {
        Some(ToolState::WaitingForApproval) => format!("Wants to {plain}"),
        Some(ToolState::Failed | ToolState::Declined | ToolState::Cancelled) => {
            format!("{}{}", plain[..1].to_uppercase(), &plain[1..])
        }
        Some(ToolState::InProgress | ToolState::Pending) => running.to_owned(),
        _ => done.to_owned(),
    };
    let label = match label.as_str().trim() {
        "" if matches!(presentation, ToolPresentation::ImageView { .. }) => "image",
        label => label,
    };
    Some(format_file_tool_display(
        label,
        &verb,
        resources.as_slice(),
        input_summary,
    ))
}

/// The word at the end of a row for a tool call that did not simply run.
pub(super) fn tool_state_word(state: Option<ToolState>) -> Option<&'static str> {
    match state? {
        ToolState::Failed => Some("failed"),
        ToolState::WaitingForApproval => Some("approval"),
        ToolState::Declined => Some("declined"),
        ToolState::Cancelled => Some("stopped"),
        ToolState::Pending | ToolState::InProgress | ToolState::Completed => None,
    }
}

/// The line of any tool call for places that show one line and no separate state.
pub(super) fn tool_preview_line(
    presentation: &ToolPresentation,
    state: Option<ToolState>,
    input_summary: Option<&str>,
) -> String {
    let (ToolPresentation::Read { label, .. }
    | ToolPresentation::Edit { label, .. }
    | ToolPresentation::Create { label, .. }
    | ToolPresentation::Delete { label, .. }
    | ToolPresentation::Move { label, .. }
    | ToolPresentation::List { label, .. }
    | ToolPresentation::Search { label, .. }
    | ToolPresentation::Execute { label, .. }
    | ToolPresentation::Fetch { label, .. }
    | ToolPresentation::WebSearch { label, .. }
    | ToolPresentation::ImageView { label, .. }
    | ToolPresentation::Think { label }
    | ToolPresentation::SwitchMode { label, .. }
    | ToolPresentation::Mcp { label, .. }
    | ToolPresentation::Subagent { label, .. }
    | ToolPresentation::Other { label, .. }) = presentation;
    let label = match presentation {
        ToolPresentation::Execute {
            display_command: Some(command),
            ..
        } => command.as_str(),
        _ => label.as_str(),
    };
    let file_line = file_tool_line(presentation, state, input_summary);
    let waiting_is_said = file_line.is_some();
    let line = file_line.unwrap_or_else(|| {
        let first = label.lines().map(str::trim).find(|line| !line.is_empty());
        first.unwrap_or_default().to_owned()
    });
    match state {
        Some(ToolState::WaitingForApproval) if waiting_is_said => line,
        Some(ToolState::WaitingForApproval) => format!("{line} · waiting for approval"),
        _ => match tool_state_word(state) {
            Some(word) => format!("{line} · {word}"),
            None => line,
        },
    }
}
