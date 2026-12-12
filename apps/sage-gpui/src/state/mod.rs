//! Central GPUI `WorkbenchState` entity enforcing all `AGENTS.md` product invariants
//! and owning bounded `sage-ui-refresh` workbench state.

mod changes;
pub mod composer;
mod dispatch;
mod editor_tabs;
mod layout;
mod models_cache;
mod navigation;
mod types;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::chat::{AgentChatSplit, WorkbenchWindowMode};
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_domain::project::{ProjectListItem, ProjectSummary};
use sage_domain::repository::{FileChange, ProjectRepositoryStatus};
use sage_domain::resource::ResourceRef;
use sage_ui_model::{ChatViewModelCache, EditorReviewState};
use sage_workbench_store::{EditorSettings, UiTheme};

use crate::runtime::{BackendEvent, BackendRuntime};

pub use changes::chat_edited_files;
pub use composer::{
    DRAFT_CHAT_KEY, MAX_ATTACHMENTS, access_mode_label, access_mode_to_key,
    resolve_harness_access_mode,
};
pub use navigation::prompt_open_project_folder;
pub use types::*;

const RAIL_REFRESH_MIN_INTERVAL: Duration = Duration::from_millis(250);

/// Root reactive workbench state shared across all GPUI seams.
pub struct WorkbenchState {
    pub runtime: BackendRuntime,
    pub window_mode: WorkbenchWindowMode,
    pub theme: UiTheme,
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
        let theme = runtime
            .settings()
            .ui_appearance()
            .map(|a| a.theme)
            .unwrap_or(UiTheme::Dark);
        let layout = Self::load_initial_layout(&runtime);
        let editor_settings = runtime.settings().editor_settings().unwrap_or_default();

        let mut this = Self {
            runtime,
            window_mode: layout.window_mode,
            theme,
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
            done_chat_ids: HashSet::new(),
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
            BackendEvent::Toast { message, is_error } => {
                self.push_toast(message, is_error);
            }
            BackendEvent::Resync => {
                self.reload_bootstrap();
            }
        }
        cx.notify();
    }

    fn schedule_rail_refresh(&mut self, cx: &mut Context<Self>) {
        let elapsed = self
            .last_rail_refresh
            .map(|t| t.elapsed())
            .unwrap_or(RAIL_REFRESH_MIN_INTERVAL);
        if elapsed >= RAIL_REFRESH_MIN_INTERVAL {
            self.rail_refresh_task = None;
            self.refresh_rail_snapshot();
        } else if self.rail_refresh_task.is_none() {
            let wait = RAIL_REFRESH_MIN_INTERVAL.saturating_sub(elapsed);
            self.rail_refresh_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |state, cx| {
                    state.rail_refresh_task = None;
                    state.refresh_rail_snapshot();
                    cx.notify();
                });
            }));
        }
    }

    fn refresh_rail_snapshot(&mut self) {
        if let Ok(snap) = self.runtime.bootstrap() {
            self.projects = snap.projects;
            self.unscoped_chats = snap.unscoped_chats;
            if !snap.turn_changes.is_empty() {
                self.turn_changes = snap.turn_changes;
            }
            self.last_rail_refresh = Some(Instant::now());
            self.rail_revision = self.rail_revision.wrapping_add(1);
        }
    }

    pub fn set_window_mode(&mut self, mode: WorkbenchWindowMode, cx: &mut Context<Self>) {
        if self.window_mode == mode {
            return;
        }
        self.window_mode = mode;
        if mode != WorkbenchWindowMode::Agent && self.overlay == Some(ActiveOverlay::Overview) {
            self.overlay = None;
        }
        self.persist_layout();
        if mode == WorkbenchWindowMode::Editor
            && let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone())
            && let Ok(status) = self.runtime.git_status(&project_id)
        {
            self.repositories = status;
        }
        cx.notify();
    }

    pub fn push_toast(&mut self, message: impl Into<String>, is_error: bool) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        if self.toasts.len() >= MAX_TOASTS {
            self.toasts.remove(0);
        }
        self.toasts.push(ToastMessage {
            id,
            message: message.into(),
            is_error,
        });
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|t| t.id != id);
        cx.notify();
    }
}
