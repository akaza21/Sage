//! How much of a turn's work is open, and the words of its folded lines.

use sage_acp_protocol::lifecycle::{ServerRequestState, ToolState};
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_core::text::{clip_chars, counted};
use sage_workbench_store::{ToolTurnDisplay, TranscriptDisplayPrefs};

use super::format::format_work_duration;
use super::tool_families::is_mcp_tool_label;
use super::tool_wording::tool_preview_line;

/// Returns true when a turn's working items (running or completed) should fold into a single
/// expandable work group (`Working for Xs · N actions` / `Worked for Xs · N actions`).
pub fn should_collapse_turn_work(prefs: TranscriptDisplayPrefs) -> bool {
    prefs.tool_turn_display == ToolTurnDisplay::Collapsed || prefs.collapse_completed_tool_turns
}

/// Default open state for multi-item tool groups (`live` groups open while streaming;
/// `ToolTurnDisplay::Expanded` defaults completed groups open too).
pub fn default_tool_group_expanded(prefs: TranscriptDisplayPrefs, group_live: bool) -> bool {
    group_live || prefs.tool_turn_display == ToolTurnDisplay::Expanded
}

pub(super) fn default_tool_expanded(
    presentation: &ToolPresentation,
    prefs: TranscriptDisplayPrefs,
) -> bool {
    matches!(presentation, ToolPresentation::Execute { label, .. }
        if !is_mcp_tool_label(label.as_str()))
        && prefs.tool_turn_display == ToolTurnDisplay::Expanded
}

pub(super) fn is_tool_live(state: Option<ToolState>) -> bool {
    matches!(state, Some(ToolState::InProgress | ToolState::Pending))
}

/// First line of a failed command's output worth showing under its collapsed card: skips blank
/// lines and the bare `Command exited with code N` trailer the status chip already shows (`L-S9`).
pub fn shell_error_line(output: &str) -> Option<&str> {
    output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("Command exited with code "))
}

/// Returns true if a working item produces visible transcript content under `prefs`.
pub fn is_working_item_visible(item: &ItemProjection, prefs: TranscriptDisplayPrefs) -> bool {
    match &item.content {
        ItemContent::ThoughtSummary { .. } => !prefs.hide_thinking_blocks,
        ItemContent::ToolCall { .. }
        | ItemContent::CompactionNotice {}
        | ItemContent::Unsupported { .. }
        | ItemContent::Text { .. }
        | ItemContent::Error { .. }
        | ItemContent::ExtensionMessage { .. }
        | ItemContent::Collaboration { .. } => true,
        ItemContent::UserPrompt { text } => !text.as_str().trim().is_empty(),
        ItemContent::PermissionRequest { state, .. } => !matches!(
            state,
            ServerRequestState::Received | ServerRequestState::Asked
        ),
        _ => false,
    }
}

/// Formats the work-group disclosure label for both running (`Working for Xs · N actions`)
/// and completed (`Worked for Xs · N actions`) turns.
pub fn turn_work_summary_label(
    running: bool,
    created_at: i64,
    ended_at: i64,
    action_count: usize,
) -> String {
    let verb = if running { "Working" } else { "Worked" };
    let actions = counted(action_count, "action");
    match format_work_duration(created_at, ended_at) {
        Some(dur) => format!("{verb} for {dur} · {actions}"),
        None => format!("{verb} · {actions}"),
    }
}

/// Extracts a concise single-line preview of the latest visible working item (tool, thought,
/// subagent, or interim narration) for the collapsed live work group.
pub fn latest_working_item_preview(
    items: &[&ItemProjection],
    prefs: TranscriptDisplayPrefs,
) -> Option<String> {
    items
        .iter()
        .rev()
        .filter(|item| is_working_item_visible(item, prefs))
        .find_map(|item| {
            let tool_line;
            let raw = match &item.content {
                ItemContent::ToolCall {
                    presentation,
                    input_summary,
                    ..
                } => {
                    tool_line = tool_preview_line(
                        presentation,
                        item.tool_state,
                        input_summary.as_ref().map(|s| s.as_str()),
                    );
                    tool_line.as_str()
                }
                ItemContent::ThoughtSummary { summary, .. } => {
                    let t = summary.as_str().trim();
                    if t.is_empty() {
                        if item.lifecycle.is_terminal() {
                            "Thought"
                        } else {
                            "Thinking…"
                        }
                    } else {
                        t
                    }
                }
                ItemContent::Text { text, .. } => text.as_str().trim(),
                ItemContent::Collaboration { label, summary, .. } => {
                    let s = summary.as_str().trim();
                    if s.is_empty() { label.as_str() } else { s }
                }
                ItemContent::Error { message, .. } => message.as_str().trim(),
                ItemContent::CompactionNotice {} => "Context compacted",
                _ => return None,
            };
            let line = raw
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("")
                .trim_start_matches(['#', '*', '-', '>', '`', ' ']);
            (!line.is_empty()).then(|| clip_chars(line, 120, "…"))
        })
}
