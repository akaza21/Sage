//! Paseo-inspired `TranscriptDisplayPrefs` resolution helpers and collapsed completed-turn
//! summary row (`Worked for Xs · N actions >`) for `ChatPane`.

use std::collections::HashMap;

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::{ServerRequestState, ToolState};
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_workbench_store::{ToolTurnDisplay, TranscriptDisplayPrefs};

use super::ChatPane;
use super::format::{ToolFamily, ToolRunGroup, format_work_duration, is_mcp_tool_label};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

/// Resolves whether a collapsible transcript element is currently open given optional
/// per-element user click overrides and the preference-derived default.
pub fn resolve_disclosure(
    overrides: &HashMap<String, bool>,
    key: &str,
    default_open: bool,
) -> bool {
    overrides.get(key).copied().unwrap_or(default_open)
}

/// Flips a collapsible element's open state; removes the override once it returns to `default_open`
/// so future changes in `Settings -> Chats` take effect cleanly.
pub fn toggle_disclosure(overrides: &mut HashMap<String, bool>, key: &str, default_open: bool) {
    let next = !resolve_disclosure(overrides, key, default_open);
    if next == default_open {
        overrides.remove(key);
    } else {
        overrides.insert(key.to_owned(), next);
    }
}

/// Returns true when a completed turn's working items should fold into a single expandable
/// summary row (`Worked for Xs · N actions >`).
pub fn should_collapse_completed_turn(prefs: TranscriptDisplayPrefs, turn_completed: bool) -> bool {
    turn_completed
        && (prefs.tool_turn_display == ToolTurnDisplay::Collapsed
            || prefs.collapse_completed_tool_turns)
}

/// Default open state for `ItemContent::ThoughtSummary` blocks.
pub const fn default_thought_expanded(prefs: TranscriptDisplayPrefs) -> bool {
    prefs.auto_expand_reasoning
}

/// Default open state for multi-item tool groups (`live` groups open while streaming;
/// `ToolTurnDisplay::Expanded` defaults completed groups open too).
pub fn default_tool_group_expanded(prefs: TranscriptDisplayPrefs, group_live: bool) -> bool {
    group_live || prefs.tool_turn_display == ToolTurnDisplay::Expanded
}

/// Default open state for collapsible shell command cards.
pub fn default_shell_expanded(prefs: TranscriptDisplayPrefs) -> bool {
    prefs.tool_turn_display == ToolTurnDisplay::Expanded
}

/// Default disclosure state for a tool item: shell commands obey `TranscriptDisplayPrefs`,
/// while all other tools stay collapsed by default.
pub(super) fn default_tool_expanded(
    presentation: &ToolPresentation,
    _tool_state: Option<ToolState>,
    prefs: TranscriptDisplayPrefs,
) -> bool {
    match presentation {
        ToolPresentation::Execute { label, .. } if !is_mcp_tool_label(label.as_str()) => {
            default_shell_expanded(prefs)
        }
        _ => false,
    }
}

pub(super) fn is_tool_live(state: Option<ToolState>) -> bool {
    matches!(state, Some(ToolState::InProgress | ToolState::Pending))
}

pub(super) struct ToolRowEnv<'a> {
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub tool_state: Option<ToolState>,
    pub input_summary: Option<&'a str>,
    pub output_summary: Option<&'a str>,
    pub detail_expanded: bool,
    pub detail_default_expanded: bool,
    pub shimmer_phase: f32,
    pub pane: &'a Entity<ChatPane>,
    pub state: &'a Entity<WorkbenchState>,
    pub palette: &'a SagePalette,
}

impl ToolRowEnv<'_> {
    pub(super) fn toggle_key(&self) -> String {
        format!("{}-sh-{}", self.slot_tag, self.item_id)
    }
}

pub(super) fn family_icon(family: ToolFamily) -> AssetIcon {
    match family {
        ToolFamily::Shell => AssetIcon::Terminal,
        ToolFamily::Explored => AssetIcon::Eye,
        ToolFamily::Edited => AssetIcon::FileDiff,
        ToolFamily::Web => AssetIcon::Globe,
        ToolFamily::Mcp => AssetIcon::Plug,
        ToolFamily::Other => AssetIcon::Wrench,
        ToolFamily::Subagents => AssetIcon::Bot,
    }
}

pub(super) fn group_summary_label(group: &ToolRunGroup<'_>, live: bool) -> String {
    if live {
        return match group.family {
            ToolFamily::Edited => format!("Editing {} files…", group.items.len()),
            ToolFamily::Explored => format!("Exploring {} files…", group.items.len()),
            ToolFamily::Web => format!("Searching the web ({})…", group.items.len()),
            ToolFamily::Shell => format!("Running {} commands…", group.items.len()),
            ToolFamily::Subagents => format!("Running {} subagents…", group.items.len()),
            ToolFamily::Mcp => format!("Calling {} MCP tools…", group.items.len()),
            ToolFamily::Other => format!("Running {} tools…", group.items.len()),
        };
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

/// Formats the collapsed completed-turn disclosure label (`Worked for Xs · N actions`).
pub fn collapsed_turn_summary_label(created_at: i64, ended_at: i64, action_count: usize) -> String {
    let actions = if action_count == 1 {
        "1 action".to_owned()
    } else {
        format!("{action_count} actions")
    };
    match format_work_duration(created_at, ended_at) {
        Some(dur) => format!("Worked for {dur} · {actions}"),
        None => format!("Worked · {actions}"),
    }
}

pub(super) fn render_collapsed_turn_header(
    turn_key: String,
    label: String,
    open: bool,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let hover = palette.row_hover;
    let (toggle_pane, toggle_key) = (pane.clone(), turn_key.clone());
    let dbg_label = label.clone();
    let state_tag = if open { "open" } else { "closed" };
    h_flex()
        .id(SharedString::from(turn_key))
        .debug_selector(move || format!("turn-work-hdr:{state_tag}:{dbg_label}"))
        .h(px(26.0))
        .px(px(4.0))
        .gap(px(7.0))
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(move |_, _, cx| {
            toggle_pane.update(cx, |this, cx| {
                if !this.expanded_turns.remove(&toggle_key) {
                    this.expanded_turns.insert(toggle_key.clone());
                }
                cx.notify();
            });
        })
        .child(
            Icon::new(AssetIcon::Wrench)
                .size(px(13.5))
                .text_color(palette.text_muted),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(11.0))
            .text_color(palette.text_dim),
        )
        .into_any_element()
}
