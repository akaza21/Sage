//! Persisted and session-scoped workbench pane widths and split ratios.

mod persist;

use gpui::Context;
use sage_domain::chat::{
    AGENT_OVERVIEW_BOUNDS, AGENT_PANE_BOUNDS, AGENT_SIDEBAR_BOUNDS, EDITOR_PANEL_BOUNDS,
    EDITOR_TOOL_RAIL_BOUNDS, MAX_SPLIT_PERCENT, MIN_SPLIT_PERCENT, WorkbenchLayout,
    WorkbenchWindowMode,
};

use super::{ActiveOverlay, WorkbenchState};
use crate::agent::artifact_surface::ArtifactOrigin;

pub const AGENT_RIGHT_PANE_MIN_PX: f32 = AGENT_PANE_BOUNDS.0 as f32;
const AGENT_RIGHT_PANE_MAX_PX: f32 = AGENT_PANE_BOUNDS.2 as f32;
const AGENT_RIGHT_PANE_DEFAULT_CAP_PX: f32 = 1046.0;
const SIDEBAR_NARROW_CAP_PX: f32 = 256.0;
const AGENT_CENTER_MIN_PX: f32 = 320.0;
pub const AGENT_SPLIT_CHAT_MIN_PX: f32 = 420.0;
pub const AGENT_SPLIT_CENTER_MIN_PX: f32 = AGENT_SPLIT_CHAT_MIN_PX * 2.0;
const RIGHT_INLINE_MIN_PX: f32 = 360.0;
const RIGHT_DRAWER_MIN_PX: f32 = 420.0;
const RIGHT_DRAWER_MAX_PX: f32 = 560.0;
const RIGHT_DRAWER_GAP_PX: f32 = 68.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AgentRightPaneMode {
    Hidden,
    Expanded,
    Inline { width: f32 },
    OverlaySheet { width: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AgentLayoutPlan {
    pub show_split: bool,
    pub right_mode: AgentRightPaneMode,
}

/// Pure viewport layout resolver for Agent mode (`S-71`, `S-90`, `S-99`):
/// - Keeps both split chats (`>= 420px` each) + inline right pane (`>= 280px`) whenever they fit.
/// - When two 420px chats + a 280px right pane don't fit, temporarily collapses the split to
///   show the active chat + inline right pane (restoring the split when the pane closes) instead
///   of overlaying a floating drawer that clips chats or covers composers.
/// - Uses a modal `OverlaySheet` scrim only when total viewport width is genuinely narrow.
pub fn resolve_agent_layout(
    viewport_w: f32,
    sidebar_w: f32,
    splitter_w: f32,
    right_open: bool,
    right_expanded: bool,
    has_split: bool,
    preferred_right_w: f32,
) -> AgentLayoutPlan {
    let split_fits_viewport = has_split && viewport_w >= 1080.0;
    if !right_open {
        return AgentLayoutPlan {
            show_split: split_fits_viewport,
            right_mode: AgentRightPaneMode::Hidden,
        };
    }
    // S-112: honor right-pane Expand even when a split is active (split stays preserved and
    // restores as soon as the user un-expands or closes the right pane).
    if right_expanded {
        return AgentLayoutPlan {
            show_split: false,
            right_mode: AgentRightPaneMode::Expanded,
        };
    }
    if split_fits_viewport {
        let avail_split =
            viewport_w - sidebar_w - 8.0 - splitter_w * 3.0 - AGENT_SPLIT_CENTER_MIN_PX;
        if avail_split >= AGENT_RIGHT_PANE_MIN_PX {
            return AgentLayoutPlan {
                show_split: true,
                right_mode: AgentRightPaneMode::Inline {
                    width: preferred_right_w.clamp(AGENT_RIGHT_PANE_MIN_PX, avail_split),
                },
            };
        }
        let avail_single = viewport_w - sidebar_w - 8.0 - splitter_w * 2.0 - AGENT_CENTER_MIN_PX;
        if avail_single >= AGENT_RIGHT_PANE_MIN_PX {
            return AgentLayoutPlan {
                show_split: false,
                right_mode: AgentRightPaneMode::Inline {
                    width: preferred_right_w.clamp(AGENT_RIGHT_PANE_MIN_PX, avail_single),
                },
            };
        }
    } else {
        // S-128: push chat inline whenever single chat + right pane both fit (>= 280px), even at 960px.
        let avail_single = viewport_w - sidebar_w - 8.0 - splitter_w * 2.0 - AGENT_CENTER_MIN_PX;
        let min_inline = if viewport_w >= 1080.0 {
            RIGHT_INLINE_MIN_PX
        } else {
            AGENT_RIGHT_PANE_MIN_PX
        };
        if avail_single >= min_inline {
            return AgentLayoutPlan {
                show_split: false,
                right_mode: AgentRightPaneMode::Inline {
                    width: preferred_right_w.clamp(min_inline, avail_single),
                },
            };
        }
    }
    let max_sheet = (viewport_w - RIGHT_DRAWER_GAP_PX).max(280.0);
    let width = preferred_right_w
        .clamp(RIGHT_DRAWER_MIN_PX, RIGHT_DRAWER_MAX_PX)
        .min(max_sheet);
    AgentLayoutPlan {
        show_split: false,
        right_mode: AgentRightPaneMode::OverlaySheet { width },
    }
}

pub(super) struct InitialLayout {
    pub window_mode: WorkbenchWindowMode,
    pub agent_sidebar_width: f32,
    pub editor_tool_rail_width: f32,
    pub editor_panel_height: f32,
    pub right_pane_open: bool,
    pub right_pane_expanded: bool,
    pub agent_right_pane_width: Option<f32>,
    pub agent_overview_percent: f32,
}

impl Drop for WorkbenchState {
    fn drop(&mut self) {
        persist::flush_for(&self.runtime.browser_profile_dir());
    }
}

impl WorkbenchState {
    pub(super) fn load_initial_layout(runtime: &crate::runtime::BackendRuntime) -> InitialLayout {
        persist::flush_for(&runtime.browser_profile_dir());
        let saved = runtime.settings().workbench_layout().ok().flatten();
        let layout = saved.unwrap_or(WorkbenchLayout {
            editor_tool_rail_width: EDITOR_TOOL_RAIL_BOUNDS.1.into(),
            window_mode: WorkbenchWindowMode::Surface,
            agent_sidebar_width: None,
            agent_pane_open: false,
            agent_pane_maximized: false,
            agent_pane_width: None,
            agent_overview_percent: None,
            editor_panel_height: None,
        });
        let layout = layout.normalized();
        let size = |size: Option<f64>, (_, default, _): (u16, u16, u16)| {
            size.map_or(f32::from(default), |size| size as f32)
        };
        InitialLayout {
            window_mode: layout.window_mode,
            agent_sidebar_width: size(layout.agent_sidebar_width, AGENT_SIDEBAR_BOUNDS),
            editor_tool_rail_width: layout.editor_tool_rail_width as f32,
            editor_panel_height: size(layout.editor_panel_height, EDITOR_PANEL_BOUNDS),
            right_pane_open: layout.agent_pane_open,
            right_pane_expanded: layout.agent_pane_maximized,
            agent_right_pane_width: layout.agent_pane_width.map(|width| width as f32),
            agent_overview_percent: size(layout.agent_overview_percent, AGENT_OVERVIEW_BOUNDS),
        }
    }

    /// Direct level switch (TitleBar toggle, Ctrl+1/2/3, Ctrl+Shift+E): clears any `editor_origin`
    /// so entering Editor directly never displays a stale Back-to-chat control (`F1`).
    pub fn set_window_mode(&mut self, mode: WorkbenchWindowMode, cx: &mut Context<Self>) {
        self.editor_origin = None;
        self.switch_window_mode_preserving_origin(mode, cx);
    }

    pub(super) fn switch_window_mode_preserving_origin(
        &mut self,
        mode: WorkbenchWindowMode,
        cx: &mut Context<Self>,
    ) {
        if self.window_mode == mode {
            return;
        }
        self.ensure_nav_history_seeded();
        self.window_mode = mode;
        self.overlay
            .take_if(|overlay| *overlay == ActiveOverlay::CustomizeLayout);
        self.sync_chats_with_level();
        self.record_current_nav_entry();
        self.persist_layout();
        self.sync_branch_pull_requests();
        let refresh = matches!(
            mode,
            WorkbenchWindowMode::Agent | WorkbenchWindowMode::Editor
        );
        if refresh && let Some(pid) = self.active_repo_project() {
            self.runtime
                .refresh_repo_state_if_changed(self.active_host_id(), &pid);
        }
        cx.notify();
    }

    pub fn set_agent_sidebar_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let clamped = clamp_bounds(width, AGENT_SIDEBAR_BOUNDS);
        if (self.agent_sidebar_width - clamped).abs() >= 0.5 {
            self.agent_sidebar_width = clamped;
            cx.notify();
        }
    }

    pub fn set_editor_tool_rail_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let clamped = clamp_bounds(width, EDITOR_TOOL_RAIL_BOUNDS);
        if (self.editor_tool_rail_width - clamped).abs() >= 0.5 {
            self.editor_tool_rail_width = clamped;
            cx.notify();
        }
    }

    pub fn set_agent_right_pane_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let clamped = clamp_bounds(width, AGENT_PANE_BOUNDS);
        if self
            .agent_right_pane_width
            .is_none_or(|prev| (prev - clamped).abs() >= 0.5)
        {
            self.agent_right_pane_width = Some(clamped);
            cx.notify();
        }
    }

    pub fn resolved_agent_right_pane_width(&self, viewport_w: f32) -> f32 {
        let base = self.agent_right_pane_width.unwrap_or_else(|| {
            (viewport_w * 0.32)
                .round()
                .clamp(AGENT_RIGHT_PANE_MIN_PX, AGENT_RIGHT_PANE_DEFAULT_CAP_PX)
        });
        base.clamp(AGENT_RIGHT_PANE_MIN_PX, AGENT_RIGHT_PANE_MAX_PX)
    }

    /// Single shared Agent layout calculation used by `AgentView`, `ChatPane`, and `ComposerView`
    /// (`U5`, `S-111`), returning `(effective_sidebar_w, AgentLayoutPlan)` with optional live drag
    /// overrides and consistent `< 960px` sidebar clamping.
    pub fn resolve_agent_layout_with_overrides(
        &self,
        viewport_w: f32,
        sidebar_override: Option<f32>,
        right_override: Option<f32>,
    ) -> (f32, AgentLayoutPlan) {
        let panel_w = sidebar_override.unwrap_or(self.agent_sidebar_width);
        let sidebar_w = if self.sidebar_collapsed {
            0.0
        } else if viewport_w <= 960.0 {
            panel_w.min(SIDEBAR_NARROW_CAP_PX)
        } else {
            panel_w
        };
        let right_w =
            right_override.unwrap_or_else(|| self.resolved_agent_right_pane_width(viewport_w));
        let plan = resolve_agent_layout(
            viewport_w,
            sidebar_w,
            crate::shell::splitter::SPLITTER_WIDTH_PX,
            self.right_pane_open,
            self.right_pane_covers_chat(),
            self.split_chats.is_some(),
            right_w,
        );
        (sidebar_w, plan)
    }

    pub(crate) fn right_pane_covers_chat(&self) -> bool {
        self.right_pane_open && self.right_pane_expanded
    }

    pub fn is_covered(&self) -> bool {
        self.overlay.is_some() || self.lightbox.is_some() || self.is_signing_in()
    }

    pub(super) fn message_box_is_covered(&self) -> bool {
        self.window_mode == WorkbenchWindowMode::Agent && self.right_pane_covers_chat()
    }

    pub fn set_split_percent(&mut self, percent: u8, cx: &mut Context<Self>) {
        let clamped = percent.clamp(MIN_SPLIT_PERCENT, MAX_SPLIT_PERCENT);
        if let Some(split) = &mut self.split_chats
            && split.split_percent != clamped
        {
            split.split_percent = clamped;
            cx.notify();
        }
    }

    pub fn set_right_pane(&mut self, open: bool, expanded: bool, cx: &mut Context<Self>) {
        let next_expanded = open && expanded;
        let opening = open && !self.right_pane_open;
        if self.right_pane_open == open && self.right_pane_expanded == next_expanded {
            return;
        }
        self.right_pane_open = open;
        self.right_pane_expanded = next_expanded;
        if opening && self.right_pane_tabs.is_empty() {
            self.right_pane_lens = super::RightPaneLens::NewTab;
        }
        self.persist_layout();
        cx.notify();
    }

    pub(super) fn prepare_right_pane_lens(
        &mut self,
        lens: super::RightPaneLens,
        cx: &mut Context<Self>,
    ) {
        if lens != super::RightPaneLens::NewTab && !self.right_pane_tabs.contains(&lens) {
            self.right_pane_tabs.push(lens);
        }
        self.right_pane_lens = lens;
        let active_browser_id = match lens {
            super::RightPaneLens::Browser(id) => Some(id),
            _ => None,
        };
        self.update_active_browser_tab_marker(active_browser_id, cx);
        self.set_right_pane(true, self.right_pane_expanded, cx);
        cx.notify();
    }

    pub fn close_right_pane_tab(&mut self, lens: super::RightPaneLens, cx: &mut Context<Self>) {
        self.right_pane_tabs.retain(|t| *t != lens);
        if let super::RightPaneLens::Subagent(id) = lens {
            self.right_pane_subagents.tabs.retain(|(tid, _)| *tid != id);
        }
        if let super::RightPaneLens::Browser(id) = lens {
            self.drop_browser_tabs(vec![id], cx);
        }
        if self.right_pane_tabs.is_empty() {
            self.right_pane_lens = super::RightPaneLens::NewTab;
            self.update_active_browser_tab_marker(None, cx);
            self.set_right_pane(false, false, cx);
        } else {
            if self.right_pane_lens == lens
                && let Some(&fallback) = self.right_pane_tabs.last()
            {
                self.right_pane_lens = fallback;
            }
            let active_browser_id = match self.right_pane_lens {
                super::RightPaneLens::Browser(id) => Some(id),
                _ => None,
            };
            self.update_active_browser_tab_marker(active_browser_id, cx);
            cx.notify();
        }
    }

    pub fn open_artifact_in_right_pane(
        &mut self,
        focus: Option<super::PendingArtifactFocus>,
        cx: &mut Context<Self>,
    ) {
        if let Some(super::PendingArtifactFocus::Id(id)) = &focus {
            let mut catalog = self.active_chat_artifact_catalog().into_iter();
            if let Some(ArtifactOrigin::WorkspaceFile { resource, .. }) =
                catalog.find(|art| art.id == *id).map(|art| art.origin)
            {
                self.open_file_in_editor(resource, cx);
                return;
            }
        }
        if focus.is_some() {
            self.pending_focus_artifact = focus;
        }
        self.open_right_pane_lens(super::RightPaneLens::Artifacts, cx);
    }

    /// Opens or focuses the terminal surface (`T4`): right-pane Terminal tab in Agent mode
    /// (entered from Surface, which has no terminal), bottom dock in Editor mode.
    pub fn open_terminal_surface(&mut self, cx: &mut Context<Self>) {
        if self.window_mode == WorkbenchWindowMode::Editor {
            self.show_editor_panel(cx);
        } else {
            self.set_window_mode(WorkbenchWindowMode::Agent, cx);
            self.open_right_pane_lens(super::RightPaneLens::Terminal, cx);
        }
    }

    /// Toggles the terminal surface (`Ctrl+J` / `Ctrl+\``): opens/focuses the right-pane Terminal
    /// tab in Agent mode (hiding the right pane if already showing Terminal), or toggles the
    /// bottom dock in Editor mode (`T4`).
    pub fn toggle_terminal(&mut self, cx: &mut Context<Self>) {
        match self.window_mode {
            WorkbenchWindowMode::Agent
                if self.right_pane_open
                    && self.right_pane_lens == super::RightPaneLens::Terminal =>
            {
                self.set_right_pane(false, false, cx);
            }
            WorkbenchWindowMode::Surface | WorkbenchWindowMode::Agent => {
                self.open_terminal_surface(cx);
            }
            WorkbenchWindowMode::Editor if !self.shows_editor_panel() => {
                self.show_editor_panel(cx);
            }
            WorkbenchWindowMode::Editor => {
                self.terminal_open = false;
                cx.notify();
            }
        }
    }

    pub fn persist_layout(&self) {
        let layout = WorkbenchLayout {
            editor_tool_rail_width: f64::from(self.editor_tool_rail_width),
            window_mode: self.window_mode,
            agent_sidebar_width: Some(f64::from(self.agent_sidebar_width)),
            agent_pane_open: self.right_pane_open,
            agent_pane_maximized: self.right_pane_covers_chat(),
            agent_pane_width: self.agent_right_pane_width.map(f64::from),
            agent_overview_percent: Some(f64::from(self.agent_overview_percent)),
            editor_panel_height: Some(f64::from(self.editor_panel_height)),
        };
        persist::enqueue_layout(self.runtime.clone(), layout);
    }

    pub fn flush_layout_persistence(&self) {
        persist::flush_for(&self.runtime.browser_profile_dir());
    }

    pub fn persist_split_percent(&self) {
        if let Some(split) = &self.split_chats
            && let Err(err) = self.runtime.settings().set_agent_chat_split(split.clone())
        {
            tracing::warn!(%err, "failed to persist split chat ratio");
        }
    }

    pub fn set_keep_in_tray(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.keep_in_tray = enabled;
        if let Err(err) = self.runtime.set_keep_in_tray(enabled) {
            self.push_toast(format!("Could not save system tray setting: {err}"), true);
        }
        cx.notify();
    }

    /// Ground-truth count of chats with an active non-terminal turn across all
    /// projects (including inactive ones) plus any unpersisted cold-start sends.
    pub fn active_turn_count(&self) -> usize {
        let mut active: std::collections::HashSet<String> =
            self.runtime.active_turn_chat_ids().into_iter().collect();
        for chat_id in self.pending_send_turns.keys() {
            active.insert(chat_id.clone());
        }
        active.len()
    }
}

fn clamp_bounds(width: f32, (min, default, max): (u16, u16, u16)) -> f32 {
    if width.is_finite() {
        width.round().clamp(f32::from(min), f32::from(max))
    } else {
        f32::from(default)
    }
}
