//! How much of a turn's work is open, and the words of its folded lines.

use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::{ServerRequestState, ToolState};
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_workbench_store::{ToolTurnDisplay, TranscriptDisplayPrefs};

use super::format::{ToolFamily, ToolRunGroup, format_work_duration, is_mcp_tool_label};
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

pub(super) fn family_icon(family: ToolFamily) -> Option<AssetIcon> {
    match family {
        ToolFamily::Shell => Some(AssetIcon::Terminal),
        ToolFamily::Explored => Some(AssetIcon::Eye),
        ToolFamily::Edited => Some(AssetIcon::FileDiff),
        ToolFamily::Web => Some(AssetIcon::Globe),
        ToolFamily::Mcp => Some(AssetIcon::Plug),
        ToolFamily::Other => Some(AssetIcon::Wrench),
        ToolFamily::Subagents | ToolFamily::Artifact => None,
    }
}

/// First line of a failed command's output worth showing under its collapsed card: skips blank
/// lines and the bare `Command exited with code N` trailer the status chip already shows (`L-S9`).
pub fn shell_error_line(output: &str) -> Option<&str> {
    output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("Command exited with code "))
}

fn distinct_subagent_count(items: &[&ItemProjection]) -> usize {
    let mut keys: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for item in items {
        let key = match &item.content {
            ItemContent::ToolCall {
                presentation:
                    ToolPresentation::Subagent {
                        activity_id: Some(aid),
                        ..
                    },
                ..
            } => aid.as_str(),
            _ => item.id.as_str(),
        };
        keys.insert(key);
    }
    keys.len()
}

pub fn group_summary_label(group: &ToolRunGroup<'_>, live: bool) -> String {
    let gated = |it: &&ItemProjection| it.tool_state == Some(ToolState::WaitingForApproval);
    if group.items.iter().any(gated) {
        return "Waiting for approval".into();
    }
    if live {
        return match group.family {
            ToolFamily::Edited => format!("Editing {} files…", group.items.len()),
            ToolFamily::Explored => format!("Exploring {} files…", group.items.len()),
            ToolFamily::Web => format!("Searching the web ({})…", group.items.len()),
            ToolFamily::Shell => format!("Running {} commands…", group.items.len()),
            ToolFamily::Subagents => {
                let n = distinct_subagent_count(&group.items);
                if n == 1 {
                    "Running 1 subagent…".into()
                } else {
                    format!("Running {n} subagents…")
                }
            }
            ToolFamily::Mcp => format!("Calling {} MCP tools…", group.items.len()),
            ToolFamily::Other | ToolFamily::Artifact => {
                format!("Running {} tools…", group.items.len())
            }
        };
    }
    let declined = |it: &&&ItemProjection| it.tool_state == Some(ToolState::Declined);
    let refused = group.items.iter().filter(declined).count();
    if refused == group.items.len() {
        return format!("{refused} requests declined");
    }
    if refused > 0 {
        let items = group
            .items
            .iter()
            .filter(|it| !declined(it))
            .copied()
            .collect();
        let family = group.family;
        let done = group_summary_label(&ToolRunGroup { family, items }, false);
        return format!("{done}, {refused} declined");
    }
    if group.family == ToolFamily::Subagents {
        return group
            .family
            .group_label(distinct_subagent_count(&group.items));
    }
    if group.family == ToolFamily::Explored {
        let (mut reads, mut searches) = (0usize, 0usize);
        for item in &group.items {
            if let ItemContent::ToolCall { presentation, .. } = &item.content {
                match presentation {
                    ToolPresentation::Read { .. }
                    | ToolPresentation::List { .. }
                    | ToolPresentation::ImageView { .. } => {
                        reads += 1;
                    }
                    ToolPresentation::Search { .. } => searches += 1,
                    _ => {}
                }
            }
        }
        return match (reads, searches) {
            (r, s) if r > 0 && s > 0 => format!(
                "Read {} {}, searched workspace",
                r,
                if r == 1 { "file" } else { "files" }
            ),
            (r, 0) if r > 0 => format!("Read {} {}", r, if r == 1 { "file" } else { "files" }),
            (0, s) if s > 0 => format!(
                "Searched workspace ({s} {})",
                if s == 1 { "query" } else { "queries" }
            ),
            _ => group.family.group_label(group.items.len()),
        };
    }
    group.family.group_label(group.items.len())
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
    let actions = if action_count == 1 {
        "1 action".to_owned()
    } else {
        format!("{action_count} actions")
    };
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
            (!line.is_empty()).then(|| {
                let mut out: String = line.chars().take(120).collect();
                if line.chars().count() > 120 {
                    out.push('…');
                }
                out
            })
        })
}
