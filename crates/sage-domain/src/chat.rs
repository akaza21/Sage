use serde::{Deserialize, Serialize};

use crate::{repository::RepositoryRef, resource::ResourceRef};
use sage_acp_protocol::file_diff::DiffRef;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchTab {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub position: i64,
    pub pinned: bool,
    pub dirty: bool,
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    /// When the chat's latest Turn finished, in Unix milliseconds. Read marks
    /// compare against it: parking a session or other runtime bookkeeping
    /// moves `updated_at` but not this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    pub resource: Option<ResourceRef>,
    #[serde(default)]
    pub repository: Option<RepositoryRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_ref: Option<DiffRef>,
    /// Last admitted HTTP(S) URL for a persisted browser tab so it restores
    /// lazily after restart/update without spawning a WebView at startup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_url: Option<String>,
    /// Originating Chat ID for a thread-scoped browser tab so switching chats
    /// keeps normal browser tabs scoped to their thread across restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_chat_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLayoutRequest {
    pub project_id: String,
    pub tabs: Vec<WorkbenchTab>,
    pub active_tab_id: Option<String>,
    pub selected_root_id: Option<String>,
    pub selected_resource: Option<ResourceRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameChatRequest {
    pub project_id: String,
    pub chat_id: String,
    pub title: String,
    pub current_layout: ProjectLayoutRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatLifecycleRequest {
    pub project_id: String,
    pub chat_id: String,
    pub current_layout: ProjectLayoutRequest,
}

/// Permanently deletes an archived Chat; no attached layout changes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatDeleteRequest {
    pub project_id: String,
    pub chat_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinChatRequest {
    pub project_id: String,
    pub chat_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveChatRequest {
    pub project_id: String,
    pub chat_id: String,
    pub target_project_id: String,
    pub current_layout: ProjectLayoutRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedChatSummary {
    pub id: String,
    pub title: String,
    pub other_chats: usize,
    #[serde(default)]
    pub updated_at: Option<i64>,
}

pub const MIN_SPLIT_PERCENT: u8 = 30;
pub const MAX_SPLIT_PERCENT: u8 = 70;
pub const DEFAULT_SPLIT_PERCENT: u8 = 50;

/// Bounded side-by-side persistent chat pair (max 2 visible chats in Agent mode).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentChatSplit {
    pub project_id: String,
    pub primary_chat_id: String,
    pub secondary_chat_id: String,
    pub split_percent: u8,
}

/// Top-level Surface / Agent / Editor switch owned by the title bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchWindowMode {
    Surface,
    #[default]
    Agent,
    Editor,
}

pub const SURFACE_SIDEBAR_BOUNDS: (u16, u16, u16) = (180, 240, 360);
pub const EDITOR_TOOL_RAIL_BOUNDS: (u16, u16, u16) = (200, 300, 420);
pub const AGENT_SIDEBAR_BOUNDS: (u16, u16, u16) = (256, 256, 456);
pub const AGENT_PANE_BOUNDS: (u16, u16, u16) = (280, 280, 1200);
pub const AGENT_OVERVIEW_BOUNDS: (u16, u16, u16) = (20, 50, 80);
pub const EDITOR_PANEL_BOUNDS: (u16, u16, u16) = (77, 264, 3000);

fn clamp_size(value: f64, (min, default, max): (u16, u16, u16)) -> f64 {
    if value.is_finite() {
        value.round().clamp(min.into(), max.into())
    } else {
        default.into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkbenchLayout {
    pub editor_tool_rail_width: f64,
    pub window_mode: WorkbenchWindowMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_sidebar_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_sidebar_width: Option<f64>,
    #[serde(default)]
    pub agent_pane_open: bool,
    #[serde(default)]
    pub agent_pane_maximized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pane_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_overview_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_panel_height: Option<f64>,
}

impl WorkbenchLayout {
    pub fn normalized(self) -> Self {
        let clamped = |size: Option<f64>, bounds| size.map(|size| clamp_size(size, bounds));
        Self {
            editor_tool_rail_width: clamp_size(
                self.editor_tool_rail_width,
                EDITOR_TOOL_RAIL_BOUNDS,
            ),
            surface_sidebar_width: clamped(self.surface_sidebar_width, SURFACE_SIDEBAR_BOUNDS),
            agent_sidebar_width: clamped(self.agent_sidebar_width, AGENT_SIDEBAR_BOUNDS),
            agent_pane_maximized: self.agent_pane_open && self.agent_pane_maximized,
            agent_pane_width: clamped(self.agent_pane_width, AGENT_PANE_BOUNDS),
            agent_overview_percent: clamped(self.agent_overview_percent, AGENT_OVERVIEW_BOUNDS),
            editor_panel_height: clamped(self.editor_panel_height, EDITOR_PANEL_BOUNDS),
            ..self
        }
    }
}

/// The title of a chat as the user sees it, without the stored `Chat:` prefix.
pub fn display_chat_title(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("Chat:")
        .or_else(|| trimmed.strip_prefix("chat:"))
        .map_or(trimmed, str::trim);
    if stripped.is_empty() || stripped.eq_ignore_ascii_case("Chat") {
        "New chat".to_owned()
    } else {
        stripped.to_owned()
    }
}
