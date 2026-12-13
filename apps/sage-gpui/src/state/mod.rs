//! Central GPUI `WorkbenchState` entity enforcing all `AGENTS.md` product invariants
//! and owning bounded `sage-ui-refresh` workbench state.

mod changes;
pub mod composer;
mod dispatch;
mod editor_tabs;
mod layout;
mod models_cache;
mod navigation;
mod overview_ops;
mod steer;
mod types;
mod workbench_extras;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::chat::{AgentChatSplit, WorkbenchWindowMode};
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_domain::project::{ProjectListItem, ProjectSummary};
use sage_domain::repository::{FileChange, ProjectRepositoryStatus};
use sage_domain::resource::ResourceRef;
use sage_ui_model::{ChatViewModelCache, EditorReviewState};
use sage_workbench_store::{
    ChatPullRequest, DevicePreferences, EditorSettings, SidebarEnrichment, UiTheme,
};

use crate::runtime::{BackendEvent, BackendRuntime};
use crate::theme::DarkThemePreset;

pub use changes::chat_edited_files;
pub use composer::{
    DRAFT_CHAT_KEY, MAX_ATTACHMENTS, access_mode_label, access_mode_to_key,
    resolve_harness_access_mode,
};
pub use navigation::prompt_open_project_folder;
pub use types::*;
pub use workbench_extras::{
    DONE_TRAY_DEFAULT_HEIGHT, DONE_TRAY_MAX_HEIGHT, DONE_TRAY_MIN_HEIGHT, SubagentTranscriptRequest,
};

const RAIL_REFRESH_MIN_INTERVAL: Duration = Duration::from_millis(250);

/// Root reactive workbench state shared across all GPUI seams.
pub struct WorkbenchState {
    pub runtime: BackendRuntime,
    pub window_mode: WorkbenchWindowMode,
    pub theme: UiTheme,
    pub dark_preset: DarkThemePreset,
    pub provider_usage: Option<ProviderUsageSummaryDto>,
    pub device_prefs: DevicePreferences,
    pub sidebar_enrichment: SidebarEnrichment,
    pub done_tray_height: f32,
    pub chat_pull_requests: HashMap<String, Vec<ChatPullRequest>>,
    pub active_subagent: Option<SubagentTranscriptView>,
    pub lightbox: Option<ImageLightboxState>,
    pub return_thread: Option<ReferencedThreadReturn>,
    pub overview_terminals_chat_id: Option<String>,
    pub overview_terminals: Vec<sage_acp_core::BackgroundTerminal>,
    pub overview_dismissed_turn_id: Option<String>,
    pub overview_auto_sig: Option<(String, u64)>,
    pub draft_commands_rev: u64,
    pub composer_drafts: HashMap<String, String>,
    pub composer_plan_modes: HashMap<String, bool>,
    pub projects: Vec<ProjectListItem>,
    pub unscoped_chats: Vec<ProjectListItem>,
    pub active_project: Option<ProjectSummary>,
    pub active_chat_id: Option<String>,
    pub split_chats: Option<AgentChatSplit>,
    pub chat_pages: HashMap<String, LoadedChat>,
    pub harnesses: Vec<HarnessDefinition>,
    pub selected_harness_id: Option<String>,
    pub selected_model_id: Option<String>,
    pub selected_effort: Option<String>,
    pub selected_access_mode: Option<SessionAccessMode>,
    pub(super) harness_models_cache: Vec<(String, Vec<ModelOption>)>,
    pub(super) starred_models: HashSet<String>,
    pub(super) models_fetch_gen: u64,
    pub(super) models_fetch_task: Option<Task<()>>,
    pub repositories: ProjectRepositoryStatus,
    pub turn_changes: Vec<FileChange>,
    pub editor_tabs: Vec<EditorTab>,
    pub active_editor_tab_id: Option<String>,
    pub editor_rail_tab: EditorRailTab,
    pub editor_review: EditorReviewState,
    pub sidebar_collapsed: bool,
    pub agent_sidebar_width: f32,
    pub agent_right_pane_width: Option<f32>,
    pub editor_tool_rail_width: f32,
    pub sidebar_rail_tab: SidebarRailTab,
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
    pub right_pane_file: Option<ResourceRef>,
    pub pending_preview_url: Option<String>,
    pub chat_find_open: bool,
    pub queued_prompts: HashMap<String, Vec<QueuedPrompt>>,
    pub composer_context_chips: HashMap<String, Vec<ComposerContextChip>>,
    pub composer_attachments: HashMap<String, Vec<ComposerAttachment>>,
    /// Draft text restored after an async prompt dispatch failure so user drafts are never lost.
    pub restored_drafts: HashMap<String, String>,
    pub projection_revision: u64,
    pub rail_revision: u64,
    pub editor_settings: EditorSettings,
    pub editor_settings_revision: u64,
    pub show_editor_status_bar: bool,
    pub active_file_line_col: (usize, usize),
    pub nav_history: Vec<String>,
    pub nav_cursor: usize,
    pub terminal_open: bool,
    pub overlay: Option<ActiveOverlay>,
    pub toasts: Vec<ToastMessage>,
    pub(super) last_rail_refresh: Option<Instant>,
    pub(super) rail_refresh_task: Option<Task<()>>,
    pub(super) nav_project_id: Option<String>,
    pub(super) next_chip_id: u64,
    pub(super) next_queue_id: u64,
    next_toast_id: u64,
}

impl WorkbenchState {
    pub fn new(runtime: BackendRuntime) -> Self {
        let appearance = runtime.settings().ui_appearance().unwrap_or_default();
        let theme = appearance.theme;
        let dark_preset = DarkThemePreset::from_preset_str(&appearance.dark_theme.preset);
        let provider_usage = runtime.provider_usage();
        let device_prefs = runtime.device_preferences();
        let sidebar_enrichment = runtime.sidebar_enrichment();
        let done_tray_height = runtime.done_tray_height();
        let done_chat_ids = runtime.done_chat_ids();
        let layout = Self::load_initial_layout(&runtime);
        let editor_settings = runtime.settings().editor_settings().unwrap_or_default();

        let mut this = Self {
            runtime,
            window_mode: layout.window_mode,
            theme,
            dark_preset,
            provider_usage,
            device_prefs,
            sidebar_enrichment,
            done_tray_height,
            chat_pull_requests: HashMap::new(),
            active_subagent: None,
            lightbox: None,
            return_thread: None,
            overview_terminals_chat_id: None,
            overview_terminals: Vec::new(),
            overview_dismissed_turn_id: None,
            overview_auto_sig: None,
            draft_commands_rev: 0,
            composer_drafts: HashMap::new(),
            composer_plan_modes: HashMap::new(),
            projects: Vec::new(),
            unscoped_chats: Vec::new(),
            active_project: None,
            active_chat_id: None,
            split_chats: None,
            chat_pages: HashMap::new(),
            harnesses: Vec::new(),
            selected_harness_id: None,
            selected_model_id: None,
            selected_effort: None,
            selected_access_mode: None,
            harness_models_cache: Vec::new(),
            starred_models: HashSet::new(),
            models_fetch_gen: 0,
            models_fetch_task: None,
            repositories: ProjectRepositoryStatus {
                roots: Vec::new(),
                truncated: false,
                elapsed_ms: 0,
            },
            turn_changes: Vec::new(),
            editor_tabs: Vec::new(),
            active_editor_tab_id: None,
            editor_rail_tab: EditorRailTab::Explorer,
            editor_review: EditorReviewState::default(),
            sidebar_collapsed: false,
            agent_sidebar_width: layout.agent_sidebar_width,
            agent_right_pane_width: None,
            editor_tool_rail_width: layout.editor_tool_rail_width,
            sidebar_rail_tab: SidebarRailTab::Home,
            sidebar_group_by: SidebarGroupBy::Project,
            sidebar_sort_by: SidebarSortBy::LastUpdated,
            sidebar_show_subtitle: false,
            sidebar_show_timestamps: true,
            sidebar_show_badges: true,
            sidebar_auto_pin: false,
            done_chat_ids,
            undo_archive: None,
            right_pane_open: layout.right_pane_open,
            right_pane_expanded: layout.right_pane_expanded,
            right_pane_follow_latest: true,
            right_pane_lens: RightPaneLens::NewTab,
            right_pane_tabs: Vec::new(),
            right_pane_file: None,
            pending_preview_url: None,
            chat_find_open: false,
            queued_prompts: HashMap::new(),
            composer_context_chips: HashMap::new(),
            composer_attachments: HashMap::new(),
            restored_drafts: HashMap::new(),
            projection_revision: 0,
            rail_revision: 0,
            editor_settings,
            editor_settings_revision: 0,
            show_editor_status_bar: true,
            active_file_line_col: (1, 1),
            nav_history: Vec::new(),
            nav_cursor: 0,
            terminal_open: false,
            overlay: None,
            toasts: Vec::new(),
            last_rail_refresh: None,
            rail_refresh_task: None,
            nav_project_id: None,
            next_chip_id: 1,
            next_queue_id: 1,
            next_toast_id: 1,
        };
        this.reload_bootstrap();
        this
    }

    pub fn all_chat_containers(&self) -> impl Iterator<Item = &ProjectListItem> {
        self.projects.iter().chain(self.unscoped_chats.iter())
    }

    pub fn is_active_project_private(&self) -> bool {
        self.active_project
            .as_ref()
            .is_some_and(|p| self.unscoped_chats.iter().any(|u| u.id == p.id))
    }

    pub fn reload_bootstrap(&mut self) {
        if let Ok(snap) = self.runtime.bootstrap() {
            let prev_project = self.active_project.as_ref().map(|p| p.id.clone());
            self.projects = snap.projects;
            self.unscoped_chats = snap.unscoped_chats;
            self.active_project = snap.project;
            self.harnesses = self.runtime.harness_definitions();
            let defaults = self.runtime.settings().new_chat_defaults().ok();
            let preferred = snap
                .selected_harness_id
                .map(|h| (h, snap.selected_model_id))
                .or_else(|| defaults.and_then(|d| d.harness_id.map(|h| (h, d.model_id))));
            self.sync_selected_harness_and_model(preferred);
            let same_project = prev_project
                .as_deref()
                .zip(self.active_project.as_ref().map(|p| p.id.as_str()))
                .is_some_and(|(a, b)| a == b);
            if !same_project || !snap.repositories.roots.is_empty() {
                self.repositories = snap.repositories;
            }
            if !same_project || !snap.turn_changes.is_empty() {
                self.turn_changes = snap.turn_changes;
            }
            self.last_rail_refresh = Some(Instant::now());
            self.rail_revision = self.rail_revision.wrapping_add(1);
            self.projection_revision = self.projection_revision.wrapping_add(1);

            if let Some(project) = &self.active_project {
                if prev_project.as_deref() != Some(project.id.as_str()) {
                    self.nav_history.clear();
                    self.nav_cursor = 0;
                    self.nav_project_id = Some(project.id.clone());
                    self.active_chat_id = None;
                }
                self.split_chats = self
                    .runtime
                    .settings()
                    .agent_chat_split(&project.id)
                    .ok()
                    .flatten();
                if self.active_chat_id.is_none() {
                    self.active_chat_id = self
                        .projects
                        .iter()
                        .chain(self.unscoped_chats.iter())
                        .find(|p| p.id == project.id)
                        .and_then(|p| p.rail_chats.first())
                        .map(|c| c.id.clone());
                }
                if self.nav_history.is_empty()
                    && let Some(cid) = self.active_chat_id.clone()
                {
                    self.nav_history.push(cid);
                    self.nav_cursor = 0;
                }
            }
            self.reload_visible_chats();
            self.refresh_chat_pull_requests_cache();
        }
    }

    pub(crate) fn visible_chat_ids(&self) -> Vec<String> {
        let mut ids = Vec::with_capacity(2);
        if let Some(split) = &self.split_chats {
            ids.push(split.primary_chat_id.clone());
            ids.push(split.secondary_chat_id.clone());
        } else if let Some(active) = &self.active_chat_id {
            ids.push(active.clone());
        }
        ids
    }

    pub fn reload_visible_chats(&mut self) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            self.chat_pages.clear();
            return;
        };
        let visible = self.visible_chat_ids();
        self.chat_pages.retain(|id, _| visible.contains(id));
        for chat_id in visible {
            self.reload_chat_page(&project_id, &chat_id);
        }
    }

    pub fn reload_chat_page(&mut self, project_id: &str, chat_id: &str) {
        let Ok(page) = self.runtime.load_chat_page(project_id, chat_id) else {
            return;
        };
        self.scan_chat_pull_requests(chat_id, &page);
        if let Some(entry) = self.chat_pages.get_mut(chat_id) {
            entry.view = entry.cache.apply_page(&page).clone();
            entry.page = page;
        } else {
            let mut cache = ChatViewModelCache::new();
            let view = cache.apply_page(&page).clone();
            self.chat_pages
                .insert(chat_id.to_owned(), LoadedChat { page, cache, view });
        }
    }

    pub fn handle_backend_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::ProjectionChanged {
                project_id,
                chat_id,
            } => {
                self.projection_revision = self.projection_revision.wrapping_add(1);
                let active_matches = self
                    .active_project
                    .as_ref()
                    .is_some_and(|p| p.id == project_id);
                if active_matches && self.visible_chat_ids().iter().any(|id| id == &chat_id) {
                    let was_running = self
                        .chat_pages
                        .get(&chat_id)
                        .is_some_and(|l| l.view.cancellable_turn_id.is_some());
                    self.reload_chat_page(&project_id, &chat_id);
                    if self.active_chat_id.as_deref() == Some(chat_id.as_str()) {
                        self.maybe_auto_open_overview(&chat_id);
                    }
                    if was_running {
                        self.drain_queued_prompt_if_idle(&chat_id, cx);
                    }
                }
                self.schedule_rail_refresh(cx);
            }
            BackendEvent::HarnessesUpdated => {
                self.harnesses = self.runtime.harness_definitions();
                self.harness_models_cache.clear();
                self.sync_selected_harness_and_model(None);
                if let Some(hid) = self.selected_harness_id.clone() {
                    self.request_harness_models_async(hid, cx);
                }
            }
            BackendEvent::QuotaUpdated(summary) => {
                self.provider_usage = Some(summary);
            }
            BackendEvent::SteerAccepted { chat_id, queue_id } => {
                self.remove_queued_prompt(&chat_id, queue_id, cx);
            }
            BackendEvent::SteerFallback { chat_id, queue_id } => {
                if let Some(list) = self.queued_prompts.get_mut(&chat_id)
                    && let Some(item) = list.iter_mut().find(|q| q.id == queue_id)
                {
                    item.steering = false;
                }
                self.drain_queued_prompt_if_idle(&chat_id, cx);
            }
            BackendEvent::SendFailed {
                chat_id,
                prompt,
                error,
            } => self.record_failed_send_draft(chat_id, prompt, error),
            BackendEvent::Toast { message, is_error } => {
                self.push_toast(message, is_error);
            }
            BackendEvent::Resync => {
                self.reload_bootstrap();
            }
        }
        cx.notify();
    }
}
