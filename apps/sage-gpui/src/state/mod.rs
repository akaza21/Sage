//! Central GPUI `WorkbenchState` entity enforcing all `AGENTS.md` product invariants
//! and owning bounded `sage-ui-refresh` workbench state.

mod agent_panels;
mod async_refresh;
mod browser_tab_writer;
mod browser_tabs;
mod changes;
mod chat_loads;
mod citation_format;
pub mod clipboard;
pub mod composer;
mod composer_chips;
mod dispatch;
mod draft_ops;
mod editor_resource_ops;
mod editor_tabs;
mod events;
mod fork_rewind;
mod held_answers;
mod layout;
mod models_cache;
mod nav_history;
mod navigation;
mod new_thread;
mod open_requests;
mod overview_ops;
mod pending_send;
mod repo_state_ops;
pub mod scroll_memory;
mod selection;
mod selection_access;
mod split_ops;
mod steer;
mod subagent_ops;
mod threads;
mod types;
mod voice_ops;
mod workbench_extras;

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use gpui::Task;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::chat::{AgentChatSplit, WorkbenchWindowMode};
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_domain::project::{ProjectListItem, ProjectSummary};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_domain::resource::ResourceRef;
use sage_ui_model::EditorReviewState;
use sage_workbench_store::{
    AgentPanelPreferences, AgentRailOrdering, AgentRailOrganize, DevicePreferences, EditorSettings,
    EditorValue, PullRequestRecord, SidebarEnrichment, TranscriptDisplayPrefs, UiTheme,
};

use self::new_thread::NewThreadDraft;
use self::types::OverviewArtifactsState;
use crate::runtime::BackendRuntime;
use crate::theme::DarkThemePreset;

pub use changes::{
    ChatEditedFile, ChatTurnFilter, GitStatusTone, chat_edited_files, chat_edited_files_for_filter,
    chat_edited_files_with_turns, git_status_badge, git_status_badge_for_field,
    git_status_is_staged, git_status_is_unstaged,
};
pub use citation_format::{compose_prompt, format_citation_payload};
pub use clipboard::{ClipboardPastePayload, classify_clipboard_paste};
pub use composer::{
    DRAFT_CHAT_KEY, HarnessAccessSwitchOutcome, MAX_ATTACHMENTS, NEW_THREAD_KEY, access_mode_label,
    access_mode_to_key, is_unsent_key, resolve_harness_access_mode, resolve_harness_id_for_binding,
    resolve_harness_switch_access_mode,
};
pub use draft_ops::{
    eligible_default_harnesses, is_default_harness_eligible, is_reusable_empty_rail_draft,
    resolve_default_agent_harness, resolve_default_model_for_harness,
};
pub use held_answers::{ANSWER_HOLD, HeldAnswer};
pub use layout::{
    AGENT_RIGHT_PANE_MIN_PX, AGENT_SPLIT_CENTER_MIN_PX, AGENT_SPLIT_CHAT_MIN_PX, AgentLayoutPlan,
    AgentRightPaneMode, ICON_RAIL_PX, resolve_agent_layout, resolve_agent_right_pane_mode,
};
pub use navigation::prompt_open_project_folder;
pub use new_thread::UnsentPrompt;
pub use open_requests::{OpenRequests, PermissionTarget, open_request_attention};
pub use pending_send::{
    MAX_PENDING_SENDS, PendingSendImagePreview, PendingSendTurn, pending_turn_reconciled,
};
pub use repo_state_ops::extract_github_pr_urls;
pub use scroll_memory::{ChatScrollMemory, SavedChatScroll};
pub use subagent_ops::SubagentTranscriptRequest;
pub use threads::{MAX_THREADS, ThreadResult, ThreadSummary};
pub use types::*;
pub use voice_ops::{
    AnnotationVoiceSnapshot, AnnotationVoiceState, PendingVoiceStop, VoiceLiveMetrics, VoiceTarget,
    append_voice_transcript,
};
pub use workbench_extras::{DONE_TRAY_DEFAULT_HEIGHT, DONE_TRAY_MAX_HEIGHT, DONE_TRAY_MIN_HEIGHT};

/// Root reactive workbench state shared across all GPUI seams.
pub struct WorkbenchState {
    pub runtime: BackendRuntime,
    pub window_mode: WorkbenchWindowMode,
    pub theme: UiTheme,
    pub dark_preset: DarkThemePreset,
    pub provider_usage: Option<ProviderUsageSummaryDto>,
    pub device_prefs: DevicePreferences,
    pub sidebar_enrichment: SidebarEnrichment,
    pub transcript_display: TranscriptDisplayPrefs,
    pub disabled_harnesses: Vec<String>,
    pub done_tray_height: f32,
    pub chat_pull_requests: HashMap<String, Vec<PullRequestRecord>>,
    /// Bumped whenever pull-request records or forge status change.
    pub pr_revision: u64,
    pub subagent_stack: Vec<SubagentTranscriptView>,
    pub right_pane_subagents: RightPaneSubagents,
    pub overview_open: bool,
    pub overview_dock: OverviewDock,
    pub agent_panel_prefs: AgentPanelPreferences,
    pub editor_origin: Option<EditorOriginChat>,
    pub lightbox: Option<ImageLightboxState>,
    pub return_thread: Option<ReferencedThreadReturn>,
    pub overview_terminals_chat_id: Option<String>,
    pub overview_terminals: Vec<sage_acp_core::BackgroundTerminal>,
    pub draft_commands_rev: u64,
    pub pinned_apps_rev: u64,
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
    pub(super) starred_models: HashSet<String>,
    pub(super) models_fetch_tasks: HashMap<String, Task<()>>,
    pub(super) models_auto_attempted: HashSet<String>,
    pub repositories: ProjectRepositoryStatus,
    pub editor_tabs: Vec<EditorTab>,
    pub active_editor_tab_id: Option<String>,
    pub editor_rail_tab: EditorRailTab,
    pub editor_review: EditorReviewState,
    pub sidebar_collapsed: bool,
    pub agent_sidebar_width: f32,
    pub agent_right_pane_width: Option<f32>,
    pub editor_tool_rail_width: f32,
    pub sidebar_rail_tab: SidebarRailTab,
    pub surface_page: SurfacePage,
    pub surface_rail_open: bool,
    pub sidebar_group_by: SidebarGroupBy,
    pub sidebar_sort_by: SidebarSortBy,
    pub sidebar_show_subtitle: bool,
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
    pub(super) right_pane_tabs_by_chat: Vec<(String, Vec<RightPaneLens>, Option<RightPaneLens>)>,
    pub browser_tabs: Vec<BrowserTabMeta>,
    pub next_browser_tab_id: u64,
    pub editor_pending_line: Option<(ResourceRef, usize)>,
    pub pending_focus_artifact: Option<PendingArtifactFocus>,
    pub pending_scroll_to_turn: Option<PendingChatJump>,
    pub(crate) overview_artifacts: OverviewArtifactsState,
    pub html_thumb_cache: crate::mermaid::viewers::html_thumb_cache::HtmlThumbCache,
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
    pub editor_save_revision: u64,
    pub editor_settings: EditorSettings,
    pub browser_prefs: sage_workbench_store::BrowserPreferences,
    pub editor_settings_revision: u64,
    pub show_editor_status_bar: bool,
    pub active_file_line_col: (usize, usize),
    pub nav_history: Vec<NavHistoryEntry>,
    pub nav_cursor: usize,
    pub(super) nav_replaying: bool,
    pub terminal_open: bool,
    pub pending_terminal_command: Option<PendingTerminalCommand>,
    pub overlay: Option<ActiveOverlay>,
    pub confirm_quit_active_turns: usize,
    pub keep_in_tray: bool,
    pub requested_settings_section: Option<SettingsSection>,
    pub requested_browser_target: Option<BrowserSettingsTarget>,
    pub settings_section_rev: u64,
    pub onboarding_completed: bool,
    pub voice_state: VoiceUiState,
    pub voice_dictation_insert: Option<(String, String)>,
    pub voice_started_at: Option<Instant>,
    pub(super) voice_last_partial: Option<(String, String)>,
    pub(super) voice_flush_on_stop: bool,
    pub(super) voice_pending_stop: Option<PendingVoiceStop>,
    pub(super) voice_stop_timeout_task: Option<Task<()>>,
    pub annotation_voice: AnnotationVoiceState,
    pub toasts: Vec<ToastMessage>,
    async_refresh: AsyncRefreshState,
    pub(crate) harness_signed_in_at: HashMap<String, i64>,
    pub(crate) composer_focus_seq: u64,
    pub(crate) focused_composer_handle: Option<(&'static str, gpui::FocusHandle)>,
    /// Chats with an active fork/rewind operation in flight so double-clicks never duplicate (`P3-2`).
    pub(crate) fork_rewind_in_flight: HashSet<String>,
    pub open_requests: OpenRequests,
    new_thread: NewThreadDraft,
    /// Active progress toast IDs completed by `HarnessesUpdated` / `QuotaUpdated` (`C10`, `D4`).
    pub(crate) harness_refresh_toast_id: Option<u64>,
    pub(crate) quota_refresh_toast_id: Option<u64>,
    pub(crate) root_focus_handle: Option<gpui::FocusHandle>,
    pub(super) next_chip_id: u64,
    pub(super) next_attach_id: u64,
    pub(super) next_queue_id: u64,
    next_toast_id: u64,
}

impl WorkbenchState {
    pub fn new(runtime: BackendRuntime) -> Self {
        let settings = runtime.settings();
        let appearance = settings.ui_appearance().unwrap_or_default();
        let dark_preset = DarkThemePreset::from_preset_str(&appearance.dark_theme.preset);
        let transcript_display = settings.transcript_display_prefs().unwrap_or_default();
        let provider_usage = runtime.provider_usage();
        let device_prefs = runtime.device_preferences();
        let sidebar_enrichment = runtime.sidebar_enrichment();
        let done_tray_height = runtime.done_tray_height();
        let done_chat_ids = runtime.done_chat_ids();
        let layout = Self::load_initial_layout(&runtime);
        let editor_settings = settings.editor_settings().unwrap_or_default();
        let show_editor_status_bar = !matches!(
            editor_settings.get("editor.statusBar"),
            Some(EditorValue::Bool(false))
        );
        let rail_view = settings.agent_rail_view().unwrap_or_default();
        let onboarding_completed = settings.onboarding_completed().unwrap_or(false);
        let keep_in_tray = runtime.keep_in_tray();
        let (starred_models, harness_models_cache) = Self::load_persisted_models(&runtime);
        let browser_prefs = settings.browser_preferences().unwrap_or_default();
        let agent_panel_prefs = settings.agent_panel_preferences().unwrap_or_default();
        crate::browser::sync_download_preferences(&browser_prefs);
        let (theme, disabled_harnesses) = (appearance.theme, appearance.disabled_harnesses);
        let mut this = Self {
            runtime,
            window_mode: layout.window_mode,
            theme,
            dark_preset,
            provider_usage,
            device_prefs,
            sidebar_enrichment,
            transcript_display,
            disabled_harnesses,
            done_tray_height,
            chat_pull_requests: HashMap::new(),
            pr_revision: 0,
            subagent_stack: Vec::new(),
            right_pane_subagents: RightPaneSubagents::default(),
            overview_open: agent_panel_prefs.overview_default_open,
            overview_dock: OverviewDock::default(),
            agent_panel_prefs,
            editor_origin: None,
            lightbox: None,
            return_thread: None,
            overview_terminals_chat_id: None,
            overview_terminals: Vec::new(),
            draft_commands_rev: 0,
            pinned_apps_rev: 0,
            hovered_rail_pinned_app: None,
            composer_drafts: HashMap::new(),
            composer_plan_modes: HashMap::new(),
            projects: Vec::new(),
            bootstrap_loaded: false,
            bootstrap_error: None,
            unscoped_chats: Vec::new(),
            active_project: None,
            active_chat_id: None,
            split_chats: None,
            chat_pages: HashMap::new(),
            chat_load_errors: HashMap::new(),
            harnesses: Vec::new(),
            selected_harness_id: None,
            selected_model_id: None,
            selected_effort: None,
            selected_access_mode: None,
            chat_selections: HashMap::new(),
            pending_sends: HashMap::new(),
            pending_send_turns: HashMap::new(),
            harness_models_cache,
            starred_models,
            models_fetch_tasks: HashMap::new(),
            models_auto_attempted: HashSet::new(),
            repositories: repo_state_ops::empty_repo_status(),
            editor_tabs: Vec::new(),
            active_editor_tab_id: None,
            editor_rail_tab: EditorRailTab::Explorer,
            editor_review: EditorReviewState::default(),
            sidebar_collapsed: false,
            agent_sidebar_width: layout.agent_sidebar_width,
            agent_right_pane_width: None,
            editor_tool_rail_width: layout.editor_tool_rail_width,
            sidebar_rail_tab: SidebarRailTab::Home,
            surface_page: SurfacePage::Now,
            surface_rail_open: false,
            sidebar_group_by: match rail_view.organize {
                AgentRailOrganize::Project => SidebarGroupBy::Project,
                AgentRailOrganize::Status => SidebarGroupBy::Status,
                AgentRailOrganize::List => SidebarGroupBy::None,
            },
            sidebar_sort_by: match rail_view.ordering {
                AgentRailOrdering::Recency => SidebarSortBy::LastUpdated,
                AgentRailOrdering::Manual => SidebarSortBy::Manual,
            },
            sidebar_show_subtitle: rail_view.show_subtitle,
            sidebar_show_timestamps: rail_view.show_timestamps,
            sidebar_show_badges: rail_view.show_status_badges,
            sidebar_auto_pin: rail_view.auto_pin,
            done_chat_ids,
            undo_archive: None,
            right_pane_open: layout.right_pane_open,
            right_pane_expanded: layout.right_pane_expanded,
            right_pane_follow_latest: true,
            right_pane_lens: RightPaneLens::NewTab,
            right_pane_tabs: Vec::new(),
            right_pane_tabs_by_chat: Vec::new(),
            browser_tabs: Vec::new(),
            next_browser_tab_id: 1,
            editor_pending_line: None,
            pending_focus_artifact: None,
            pending_scroll_to_turn: None,
            overview_artifacts: OverviewArtifactsState::default(),
            html_thumb_cache: Default::default(),
            pending_browser_navs: Vec::new(),
            pending_right_pane_folder: None,
            pending_right_pane_diff: None,
            pending_right_pane_prefer_turn: false,
            right_pane_diff_turn_id: None,
            chat_find_open: false,
            queued_prompts: HashMap::new(),
            composer_context_chips: HashMap::new(),
            composer_attachments: HashMap::new(),
            restored_drafts: HashMap::new(),
            last_send_errors: HashMap::new(),
            projection_revision: 0,
            artifacts_revision: 0,
            rail_revision: 0,
            git_revision: 0,
            editor_save_revision: 0,
            editor_settings,
            browser_prefs,
            editor_settings_revision: 0,
            show_editor_status_bar,
            active_file_line_col: (1, 1),
            nav_history: Vec::new(),
            nav_cursor: 0,
            nav_replaying: false,
            terminal_open: false,
            pending_terminal_command: None,
            overlay: None,
            confirm_quit_active_turns: 0,
            keep_in_tray,
            requested_settings_section: None,
            requested_browser_target: None,
            settings_section_rev: 0,
            onboarding_completed,
            voice_state: VoiceUiState::default(),
            voice_dictation_insert: None,
            voice_started_at: None,
            voice_last_partial: None,
            voice_flush_on_stop: true,
            voice_pending_stop: None,
            voice_stop_timeout_task: None,
            annotation_voice: AnnotationVoiceState::default(),
            toasts: Vec::new(),
            async_refresh: AsyncRefreshState::default(),
            harness_signed_in_at: HashMap::new(),
            composer_focus_seq: 0,
            focused_composer_handle: None,
            fork_rewind_in_flight: HashSet::new(),
            open_requests: OpenRequests::default(),
            new_thread: NewThreadDraft::default(),
            harness_refresh_toast_id: None,
            quota_refresh_toast_id: None,
            root_focus_handle: None,
            next_chip_id: 1,
            next_attach_id: 1,
            next_queue_id: 1,
            next_toast_id: 1,
        };
        this.load_persisted_browser_tabs();
        this.reload_bootstrap();
        this
    }
}
