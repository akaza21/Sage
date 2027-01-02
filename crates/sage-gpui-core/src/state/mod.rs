//! Central GPUI `WorkbenchState` entity enforcing all `AGENTS.md` product invariants
//! and owning bounded `sage-ui-refresh` workbench state.

mod agent_panels;
mod async_refresh;
mod browser_tab_writer;
mod browser_tabs;
mod changes;
mod chat_loads;
pub mod citation_format;
pub mod clipboard;
pub mod composer;
mod composer_chips;
pub mod deleted_chats;
mod dispatch;
mod draft_ops;
mod earlier_edits;
pub mod editor_chat;
mod editor_folders;
mod editor_options;
mod editor_resource_ops;
mod editor_tabs;
mod events;
mod fork_rewind;
pub use fork_rewind::{PLAN_MESSAGE_START, SentPrompt};
mod host_events;
mod host_switching;
mod hosts;
mod layout;
mod marked_done;
mod messages;
mod models_cache;
mod nav_history;
mod navigation;
mod new_chat_defaults;
mod new_thread;
mod open_requests;
mod overview_ops;
mod pending_send;
mod pinned_request;
pub(crate) mod remote_browser_mcp;
mod repo_state_ops;
pub mod scroll_memory;
mod selection;
pub mod selection_access;
mod split_ops;
mod steer;
mod subagent_ops;
mod threads;
mod types;
mod unsaved_artifacts;
mod unsent_work;
mod voice_ops;
mod workbench_extras;

use std::collections::{HashMap, HashSet};

use gpui::Task;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_db::provider_usage::ProviderUsageSummary;
use sage_domain::{
    chat::{AgentChatSplit, WorkbenchWindowMode},
    harness::{HarnessDefinition, ModelOption},
    project::{ProjectListItem, ProjectSummary},
    repository::ProjectRepositoryStatus,
    resource::ResourceRef,
};
use sage_ui_model::EditorReviewState;
use sage_workbench_store::{
    AgentPanelPreferences, DevicePreferences, EditorSettings, PullRequestRecord, SidebarEnrichment,
    TranscriptDisplayPrefs, UiTheme,
};

use crate::{runtime::BackendRuntime, theme::DarkThemePreset};

pub use self::editor_resource_ops::{committed_tab_id, editor_tab_id, short_oid};
pub(crate) use changes::chat_edited_files_for_filter;
pub use changes::{
    ChatTurnFilter, GitStatusTone, chat_edited_files, git_status_badge, git_status_badge_for_field,
    git_status_is_staged, git_status_is_unstaged,
};
pub use citation_format::{LINE_COMMENT_LABEL, compose_prompt, format_citation_payload};
pub use clipboard::{ClipboardPastePayload, classify_clipboard_paste};
pub use composer::{
    DRAFT_CHAT_KEY, HarnessAccessSwitchOutcome, MAX_ATTACHMENTS, NEW_THREAD_KEY, is_unsent_key,
    resolve_harness_access_mode, resolve_harness_id_for_binding,
    resolve_harness_switch_access_mode,
};
pub use draft_ops::*;
pub use editor_folders::*;
pub use hosts::*;
pub use layout::*;
pub use messages::{MessageAction, MessageList, ToastMessage};
pub use navigation::{prompt_add_project_root, prompt_clone_folder, prompt_open_project_folder};
pub use new_thread::*;
pub use open_requests::*;
pub use pending_send::*;
pub use remote_browser_mcp::{BrowserPaneRegistry, validate_desktop_external_url};
pub use repo_state_ops::extract_github_pr_urls;
pub use scroll_memory::{ChatScrollMemory, SavedChatScroll};
pub use subagent_ops::SubagentTranscriptRequest;
pub use threads::*;
pub use types::*;
pub use voice_ops::*;

/// Root reactive workbench state shared across all GPUI seams.
pub struct WorkbenchState {
    pub runtime: BackendRuntime,
    pub hosts: HostRegistryState,
    pub window_mode: WorkbenchWindowMode,
    pub theme: UiTheme,
    pub dark_preset: DarkThemePreset,
    pub provider_usage: Option<ProviderUsageSummary>,
    pub device_prefs: DevicePreferences,
    pub sidebar_enrichment: SidebarEnrichment,
    pub transcript_display: TranscriptDisplayPrefs,
    pub disabled_harnesses: Vec<String>,
    pub chat_pull_requests: HashMap<String, Vec<PullRequestRecord>>,
    /// Bumped whenever pull-request records or forge status change.
    pub pr_revision: u64,
    pub subagent_stack: Vec<SubagentTranscriptView>,
    pub right_pane_subagents: RightPaneSubagents,
    pub overview_open: bool,
    pub agent_panel_prefs: AgentPanelPreferences,
    pub editor_origin: Option<EditorOriginChat>,
    pub lightbox: Option<ImageLightboxState>,
    pub return_thread: Option<ReferencedThreadReturn>,
    pub overview_terminals_chat_id: Option<String>,
    pub overview_terminals: Vec<sage_acp_core::BackgroundTerminal>,
    pub draft_commands_rev: u64,
    pub pinned_apps_rev: u64,
    pub(crate) pinned_apps_unreadable: bool,
    pub hovered_rail_pinned_app: Option<HoveredRailPinnedApp>,
    pub composer_drafts: HashMap<String, String>,
    pub composer_plan_modes: HashMap<String, bool>,
    pub projects: Vec<ProjectListItem>,
    pub bootstrap_loaded: bool,
    pub bootstrap_error: Option<String>,
    pub unscoped_chats: Vec<ProjectListItem>,
    pub active_project: Option<ProjectSummary>,
    pub active_chat_id: Option<String>,
    pub split_chats: Option<AgentChatSplit>,
    pub chat_pages: HashMap<String, LoadedChat>,
    pub chat_load_errors: HashMap<String, String>,
    pub harnesses: Vec<HarnessDefinition>,
    pub selected_harness_id: Option<String>,
    pub selected_model_id: Option<String>,
    pub selected_effort: Option<String>,
    pub selected_access_mode: Option<SessionAccessMode>,
    pub chat_selections: HashMap<String, ChatComposerSelection>,
    pub pending_sends: HashMap<String, PendingSendSnapshot>,
    pub pending_send_turns: HashMap<String, PendingSendTurn>,
    pub(super) harness_models_cache: Vec<(String, Vec<ModelOption>)>,
    pub starred_models: HashSet<String>,
    pub(super) models_fetch_tasks: HashMap<(sage_host_protocol::id::HostId, String), Task<()>>,
    pub(super) models_auto_attempted: HashSet<(sage_host_protocol::id::HostId, String)>,
    pub repositories: ProjectRepositoryStatus,
    pub editor_tabs: Vec<EditorTab>,
    pub active_editor_tab_id: Option<String>,
    editor_folders: editor_folders::EditorFolders,
    pub editor_rail_tab: EditorRailTab,
    pub editor_review: EditorReviewState,
    editor_chat_place: editor_chat::EditorChatPlace,
    pub sidebar_collapsed: bool,
    pub surface_sidebar_width: f32,
    pub agent_sidebar_width: f32,
    pub agent_right_pane_width: Option<f32>,
    pub agent_overview_percent: f32,
    pub editor_tool_rail_width: f32,
    pub editor_panel_height: f32,
    pub surface_page: SurfacePage,
    pub surface_prefs: sage_workbench_store::SurfacePreferences,
    pub sidebar_show_branches: bool,
    pub sidebar_show_timestamps: bool,
    pub sidebar_show_badges: bool,
    pub sidebar_auto_pin: bool,
    pub done_chat_ids: HashSet<String>,
    pub undo_archive: Option<ArchivedUndo>,
    pub right_pane_open: bool,
    pub right_pane_expanded: bool,
    pub right_pane_follow_latest: bool,
    pub right_pane_lens: RightPaneLens,
    pub right_pane_tabs: Vec<RightPaneLens>,
    pub(super) chat_right_pane_tabs: browser_tabs::ChatRightPaneTabs,
    kept_right_pane_tabs: HashMap<String, sage_workbench_store::RightPaneTabs>,
    pub browser_tabs: Vec<BrowserTabMeta>,
    pub next_browser_tab_id: u64,
    pub browser_panes: remote_browser_mcp::BrowserPaneRegistry,
    remote_browser_leases: HashMap<u64, remote_browser_mcp::RemoteBrowserLease>,
    pub(super) pruned_project_tabs_hosts: HashSet<sage_host_protocol::id::HostId>,
    pub editor_pending_line: Option<(ResourceRef, Option<lsp_types::Position>)>,
    pub pending_focus_artifact: Option<PendingArtifactFocus>,
    pub pending_scroll_to_turn: Option<PendingChatJump>,
    pub overview_artifacts: OverviewArtifactsState,
    pub html_thumb_cache: crate::html_thumb_cache::HtmlThumbCache,
    pub pending_browser_navs: Vec<(u64, String)>,
    pub pending_right_pane_folder: Option<(String, String)>,
    pub pending_right_pane_diff: Option<ResourceRef>,
    /// True when `pending_right_pane_diff` came from a turn card row so `ThisTurn` is checked first.
    pub pending_right_pane_prefer_turn: bool,
    /// Optional `(chat_id, turn_id)` pinned only when viewing an older turn in right-pane `ThisTurn`.
    pub right_pane_diff_turn_id: Option<(String, String)>,
    pub chat_find_open: bool,
    pub queued_prompts: HashMap<String, Vec<QueuedPrompt>>,
    pub composer_context_chips: HashMap<String, Vec<ComposerContextChip>>,
    pub composer_attachments: HashMap<String, Vec<ComposerAttachment>>,
    /// Draft text restored after an async prompt dispatch failure so user drafts are never lost.
    pub restored_drafts: HashMap<String, String>,
    /// Last visible send failure per chat so failed sends never vanish silently (`FF1`).
    pub last_send_errors: HashMap<String, String>,
    pub projection_revision: u64,
    pub artifacts_revision: u64,
    pub rail_revision: u64,
    pub git_revision: u64,
    pub explorer_revision: u64,
    pub editor_save_revision: u64,
    pub editor_settings: EditorSettings,
    pub browser_prefs: sage_workbench_store::BrowserPreferences,
    pub editor_settings_revision: u64,
    pub editor_setting_layers: editor_options::EditorSettingLayers,
    pub(super) project_switch_gen: u64,
    pub active_file_line_col: (usize, usize),
    pub nav_history: Vec<NavHistoryEntry>,
    pub nav_cursor: usize,
    pub(super) nav_replaying: bool,
    settings_origin: Option<nav_history::ReturnOrigin>,
    pub terminal_open: bool,
    pub editor_panel_fills_center: bool,
    pub pending_terminal_command: Option<PendingTerminalCommand>,
    pub overlay: Option<ActiveOverlay>,
    pub confirm_quit_running: usize,
    pub keep_in_tray: bool,
    pub requested_settings_section: Option<SettingsSection>,
    pub requested_browser_target: Option<BrowserSettingsTarget>,
    pub settings_section_rev: u64,
    pub onboarding_completed: bool,
    pub voice_state: VoiceUiState,
    pub voice_dictation_insert: Option<(String, String)>,
    pub voice_started_at: Option<std::time::Instant>,
    pub(super) voice_last_partial: Option<(String, String)>,
    pub(super) voice_pending_stop: Option<PendingVoiceStop>,
    pub(super) voice_stop_timeout_task: Option<Task<()>>,
    pub annotation_voice: AnnotationVoiceState,
    pub toasts: Vec<ToastMessage>,
    pub message_list: MessageList,
    async_refresh: async_refresh::AsyncRefreshState,
    pub(crate) harness_signed_in_at: HashMap<String, i64>,
    pub composer_focus_seq: u64,
    pub focused_composer_handle: Option<(&'static str, gpui::FocusHandle)>,
    /// Chats with an active fork/rewind operation in flight so double-clicks never duplicate (`P3-2`).
    pub fork_rewind_in_flight: HashSet<String>,
    pub open_requests: OpenRequests,
    new_thread: NewThreadDraft,
    pinned_requests: HashMap<String, pinned_request::PinnedRequest>,
    /// Active progress toast IDs completed by `HarnessesUpdated` / `QuotaUpdated` (`C10`, `D4`).
    pub root_focus_handle: Option<gpui::FocusHandle>,
    pub(super) next_chip_id: u64,
    pub(super) next_attach_id: u64,
    pub(super) next_queue_id: u64,
    next_toast_id: u64,
    access_memory: selection_access::AccessMemory,
}

impl WorkbenchState {
    pub fn new(runtime: BackendRuntime) -> Self {
        let prefs = hosts::InitialPrefs::load(&runtime);
        Self::from_initial_prefs(runtime, prefs)
    }
}
