//! Paseo-inspired `TranscriptDisplayPrefs` resolution helpers and collapsed completed-turn
//! summary row (`Worked for Xs · N actions >`) for `ChatPane`.

use std::collections::HashMap;

use gpui::{
    AnyElement, Div, Entity, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{Icon, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::{ServerRequestState, ToolState};
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_workbench_store::{ToolTurnDisplay, TranscriptDisplayPrefs};

use super::ChatPane;
use super::format::{ToolFamily, ToolRunGroup, format_work_duration, is_mcp_tool_label};
use super::shimmer::render_shimmer_text;
use super::tool_wording::tool_preview_line;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::fold_icon;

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

/// Returns true when a turn's working items (running or completed) should fold into a single
/// expandable work group (`Working for Xs · N actions` / `Worked for Xs · N actions`).
pub fn should_collapse_turn_work(prefs: TranscriptDisplayPrefs) -> bool {
    prefs.tool_turn_display == ToolTurnDisplay::Collapsed || prefs.collapse_completed_tool_turns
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

    pub(super) fn is_live(&self) -> bool {
        is_tool_live(self.tool_state)
    }

    pub(super) fn has_failed(&self) -> bool {
        self.tool_state == Some(ToolState::Failed)
    }

    pub(super) fn state_color(&self, done: Hsla, otherwise: Hsla) -> Hsla {
        match self.tool_state {
            Some(ToolState::Failed) => self.palette.danger.opacity(0.75),
            Some(ToolState::InProgress | ToolState::Pending) => self.palette.accent,
            Some(ToolState::WaitingForApproval) => self.palette.warning,
            Some(ToolState::Completed) => done,
            _ => otherwise,
        }
    }

    /// The color of an icon that does not stand out while the tool waits for approval.
    pub(super) fn quiet_color(&self, done: Hsla) -> Hsla {
        let muted = self.palette.text_muted;
        match self.tool_state {
            Some(ToolState::WaitingForApproval) => muted,
            _ => self.state_color(done, muted),
        }
    }

    pub(super) fn text_color(&self) -> Hsla {
        if self.is_live() {
            self.palette.text_muted
        } else {
            self.palette.text_secondary
        }
    }

    /// `text` in `color`, with light moving over it while the tool runs.
    pub(super) fn moving_text(&self, text: &str, color: Hsla) -> Div {
        div().text_color(color).child(render_shimmer_text(
            text,
            self.is_live(),
            self.shimmer_phase,
            color,
            self.palette,
        ))
    }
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

pub(super) fn render_collapsed_turn_header(
    turn_key: String,
    label: String,
    open: bool,
    running: bool,
    shimmer_phase: f32,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let hover = palette.row_hover;
    let (toggle_pane, toggle_key) = (pane.clone(), turn_key.clone());
    let dbg_label = label.clone();
    let state_tag = if open { "open" } else { "closed" };
    let text_color = if running {
        let wave = 0.5 + 0.5 * (shimmer_phase * std::f32::consts::TAU).sin();
        palette.text_secondary.opacity(0.7 + 0.3 * wave)
    } else {
        palette.text_muted
    };
    let icon_color = if running {
        palette.accent
    } else {
        palette.text_muted
    };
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
                .text_color(icon_color),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(text_color)
                .child(label),
        )
        .child(fold_icon(open).size(px(11.0)).text_color(palette.text_dim))
        .into_any_element()
}

pub(super) fn render_live_work_preview(
    turn_id: &str,
    preview: String,
    palette: &SagePalette,
) -> AnyElement {
    let tid_dbg = turn_id.to_owned();
    h_flex()
        .w_full()
        .min_w_0()
        .pl(px(10.5))
        .child(
            div()
                .debug_selector(move || format!("turn-work-preview-{tid_dbg}"))
                .flex_1()
                .min_w_0()
                .pl(px(13.5))
                .border_l_1()
                .border_color(palette.hairline)
                .truncate()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(preview),
        )
        .into_any_element()
}
