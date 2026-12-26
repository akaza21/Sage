//! Per-host registry state and isolated `HostWorkspaceMap` scoping `WorkbenchState` by `HostId`.

use std::collections::HashMap;
use std::sync::Arc;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::chat::AgentChatSplit;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_domain::project::{BootstrapSnapshot, ProjectListItem, ProjectSummary};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_host_protocol::event::ListeningPort;
use sage_host_protocol::id::{HostId, HostInstanceId, RemoteOsKind};
use sage_host_protocol::route::HostConnectionState;
use sage_workbench_store::{RemoteHostOsKind, RemoteHostRecord, RemoteHostSummaryCache};

use super::repo_state_ops::empty_repo_status;
use super::{
    BrowserTabMeta, EditorTab, LoadedChat, OpenRequests, RightPaneLens, ThreadList, ThreadRow,
    WorkbenchState,
};
use crate::runtime::{BackendRuntime, listed_threads_from_bootstrap};

pub struct HostWorkspaceSnapshot {
    pub projects: Vec<ProjectListItem>,
    pub bootstrap_loaded: bool,
    pub bootstrap_error: Option<String>,
    pub unscoped_chats: Vec<ProjectListItem>,
    pub active_project: Option<ProjectSummary>,
    pub active_chat_id: Option<String>,
    pub split_chats: Option<AgentChatSplit>,
    pub harnesses: Vec<HarnessDefinition>,
    pub selected_harness_id: Option<String>,
    pub selected_model_id: Option<String>,
    pub selected_effort: Option<String>,
    pub selected_access_mode: Option<SessionAccessMode>,
    pub harness_models_cache: Vec<(String, Vec<ModelOption>)>,
    pub chat_pages: HashMap<String, LoadedChat>,
    pub chat_load_errors: HashMap<String, String>,
    pub repositories: ProjectRepositoryStatus,
    pub open_requests: OpenRequests,
    pub thread_list: ThreadList,
    pub editor_tabs: Vec<EditorTab>,
    pub active_editor_tab_id: Option<String>,
    pub browser_tabs: Vec<BrowserTabMeta>,
    pub right_pane_tabs_by_chat: Vec<(String, Vec<RightPaneLens>, Option<RightPaneLens>)>,
}

impl Default for HostWorkspaceSnapshot {
    fn default() -> Self {
        Self {
            projects: Vec::new(),
            bootstrap_loaded: false,
            bootstrap_error: None,
            unscoped_chats: Vec::new(),
            active_project: None,
            active_chat_id: None,
            split_chats: None,
            harnesses: Vec::new(),
            selected_harness_id: None,
            selected_model_id: None,
            selected_effort: None,
            selected_access_mode: None,
            harness_models_cache: Vec::new(),
            chat_pages: HashMap::new(),
            chat_load_errors: HashMap::new(),
            repositories: empty_repo_status(),
            open_requests: OpenRequests::default(),
            thread_list: ThreadList::default(),
            editor_tabs: Vec::new(),
            active_editor_tab_id: None,
            browser_tabs: Vec::new(),
            right_pane_tabs_by_chat: Vec::new(),
        }
    }
}

#[derive(Default)]
pub struct HostWorkspaceMap {
    entries: HashMap<HostId, HostWorkspaceSnapshot>,
}

impl HostWorkspaceMap {
    pub fn get(&self, host_id: &HostId) -> Option<&HostWorkspaceSnapshot> {
        self.entries.get(host_id)
    }

    pub fn entry_mut(&mut self, host_id: HostId) -> &mut HostWorkspaceSnapshot {
        self.entries.entry(host_id).or_default()
    }

    pub fn take(&mut self, host_id: &HostId) -> Option<HostWorkspaceSnapshot> {
        self.entries.remove(host_id)
    }

    pub fn insert(&mut self, host_id: HostId, snap: HostWorkspaceSnapshot) {
        self.entries.insert(host_id, snap);
    }

    pub fn iter(&self) -> impl Iterator<Item = (&HostId, &HostWorkspaceSnapshot)> {
        self.entries.iter()
    }
}

pub(super) struct InitialPrefs {
    pub dark_preset: crate::theme::DarkThemePreset,
    pub appearance: sage_workbench_store::UiAppearance,
    pub provider_usage: Option<sage_acp_service::ProviderUsageSummaryDto>,
    pub device_prefs: sage_workbench_store::DevicePreferences,
    pub sidebar_enrichment: sage_workbench_store::SidebarEnrichment,
    pub done_chat_ids: std::collections::HashSet<String>,
    pub composer_plan_modes: HashMap<String, bool>,
    pub layout: super::layout::InitialLayout,
    pub sidebar_show_branches: bool,
    pub rail_view: sage_workbench_store::AgentRailView,
    pub keep_in_tray: bool,
    pub starred_models: std::collections::HashSet<String>,
    pub harness_models_cache: Vec<(String, Vec<sage_domain::harness::ModelOption>)>,
    pub browser_prefs: sage_workbench_store::BrowserPreferences,
    pub agent_panel_prefs: sage_workbench_store::AgentPanelPreferences,
    pub surface_prefs: sage_workbench_store::SurfacePreferences,
    pub transcript_display: sage_workbench_store::TranscriptDisplayPrefs,
    pub editor_settings: sage_workbench_store::EditorSettings,
    pub onboarding_completed: bool,
}

impl InitialPrefs {
    pub(super) fn load(runtime: &BackendRuntime) -> Self {
        let settings = runtime.settings();
        let appearance = settings.ui_appearance().unwrap_or_default();
        let dark_preset =
            crate::theme::DarkThemePreset::from_preset_str(&appearance.dark_theme.preset);
        let planning = settings.planning_chat_ids().unwrap_or_default();
        let (.., sidebar_show_branches) = settings
            .sidebar_inbox_prefs()
            .unwrap_or(sage_workbench_store::SidebarEnrichment::DEFAULT_INBOX_PREFS);
        let (starred_models, harness_models_cache) = WorkbenchState::load_persisted_models(runtime);
        let browser_prefs = settings.browser_preferences().unwrap_or_default();
        crate::browser::sync_download_preferences(&browser_prefs);
        Self {
            dark_preset,
            provider_usage: runtime.provider_usage(),
            device_prefs: runtime.device_preferences(),
            sidebar_enrichment: runtime.sidebar_enrichment(),
            done_chat_ids: runtime.done_chat_ids(),
            composer_plan_modes: planning.into_iter().map(|c| (c, true)).collect(),
            layout: WorkbenchState::load_initial_layout(runtime),
            sidebar_show_branches,
            rail_view: settings.agent_rail_view().unwrap_or_default(),
            keep_in_tray: runtime.keep_in_tray(),
            starred_models,
            harness_models_cache,
            browser_prefs,
            agent_panel_prefs: settings.agent_panel_preferences().unwrap_or_default(),
            surface_prefs: settings.surface_preferences().unwrap_or_default(),
            transcript_display: settings.transcript_display_prefs().unwrap_or_default(),
            editor_settings: settings.editor_settings().unwrap_or_default(),
            onboarding_completed: settings.onboarding_completed().unwrap_or(false),
            appearance,
        }
    }
}

#[derive(Default)]
pub struct HostRegistryState {
    pub active_host_id: HostId,
    pub records: Vec<RemoteHostRecord>,
    pub statuses: HashMap<HostInstanceId, HostConnectionState>,
    pub cached_summaries: HashMap<HostInstanceId, RemoteHostSummaryCache>,
    pub dev_ports: HashMap<HostInstanceId, Vec<ListeningPort>>,
    pub cached_threads: HashMap<HostInstanceId, Vec<Arc<ThreadRow>>>,
    pub open_add_host_form: bool,
    pub auto_connect_started: bool,
    pub workspaces: HostWorkspaceMap,
}

impl HostRegistryState {
    pub fn load(runtime: &BackendRuntime) -> Self {
        let records = runtime.list_remote_hosts().unwrap_or_default();
        let mut cached_summaries = HashMap::new();
        let mut statuses = HashMap::new();
        let raw_states = runtime.host_connection_states();
        for rec in &records {
            if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
                if let Some(summary) = &rec.cached_summary {
                    cached_summaries.insert(iid, summary.clone());
                }
                if let Some(st) = raw_states.get(&rec.host_id) {
                    statuses.insert(iid, st.clone());
                }
            }
        }
        Self {
            active_host_id: HostId::Local,
            records,
            statuses,
            cached_summaries,
            dev_ports: HashMap::new(),
            cached_threads: HashMap::new(),
            open_add_host_form: false,
            auto_connect_started: false,
            workspaces: HostWorkspaceMap::default(),
        }
    }

    pub fn record_for(&self, host_id: HostInstanceId) -> Option<&RemoteHostRecord> {
        let target = host_id.to_string();
        self.records.iter().find(|r| r.host_id == target)
    }

    pub fn cache_bootstrap_threads(&mut self, iid: HostInstanceId, snap: &BootstrapSnapshot) {
        let rows: Vec<Arc<ThreadRow>> = listed_threads_from_bootstrap(snap, None)
            .into_iter()
            .map(|thread| Arc::new(ThreadRow::unloaded_for_host(HostId::Remote(iid), thread)))
            .collect();
        self.cached_threads.insert(iid, rows);
        let thread_count = snap
            .projects
            .iter()
            .chain(&snap.unscoped_chats)
            .map(|p| p.rail_chats.len() as u32)
            .sum();
        self.cached_summaries.insert(
            iid,
            RemoteHostSummaryCache {
                project_count: snap.projects.len() as u32,
                thread_count,
                active_turns: 0,
                open_requests: 0,
                host_name: self.record_for(iid).map(|r| r.display_name.clone()),
            },
        );
    }
}

impl WorkbenchState {
    pub fn refresh_host_registry(&mut self) {
        let prev_len = self.hosts.records.len();
        self.hosts.records = self.runtime.list_remote_hosts().unwrap_or_default();
        if self.hosts.records.len() != prev_len {
            self.async_refresh.threads.all_changed();
        }
        let raw_states = self.runtime.host_connection_states();
        for rec in &self.hosts.records {
            if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
                if let Some(st) = raw_states.get(&rec.host_id) {
                    self.hosts.statuses.insert(iid, st.clone());
                } else {
                    self.hosts
                        .statuses
                        .entry(iid)
                        .or_insert(HostConnectionState::Disconnected);
                }
                if let Some(summary) = &rec.cached_summary {
                    self.hosts
                        .cached_summaries
                        .entry(iid)
                        .or_insert_with(|| summary.clone());
                }
            }
        }
    }

    pub fn cache_remote_bootstrap(&mut self, iid: HostInstanceId, snap: &BootstrapSnapshot) {
        self.hosts.cache_bootstrap_threads(iid, snap);
        self.async_refresh.threads.all_changed();
    }

    pub fn all_known_hosts(&self) -> Vec<HostId> {
        let mut out = vec![HostId::Local];
        for rec in &self.hosts.records {
            if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
                out.push(HostId::Remote(iid));
            }
        }
        out
    }

    pub fn host_display_name(&self, host_id: &HostId) -> String {
        match host_id {
            HostId::Local => self.local_device_name().to_owned(),
            HostId::Remote(iid) => self
                .hosts
                .record_for(*iid)
                .map(|r| r.display_name.clone())
                .or_else(|| {
                    self.hosts
                        .cached_summaries
                        .get(iid)
                        .and_then(|s| s.host_name.clone())
                })
                .unwrap_or_else(|| iid.short_fingerprint()),
        }
    }

    pub fn host_os_kind(&self, host_id: &HostId) -> RemoteOsKind {
        match host_id {
            HostId::Local => sage_host_runtime::current_os_kind(),
            HostId::Remote(iid) => self.hosts.record_for(*iid).and_then(|r| r.os_kind).map_or(
                RemoteOsKind::Linux,
                |os| match os {
                    RemoteHostOsKind::Linux => RemoteOsKind::Linux,
                    RemoteHostOsKind::MacOs => RemoteOsKind::MacOs,
                    RemoteHostOsKind::Windows => RemoteOsKind::Windows,
                },
            ),
        }
    }

    pub fn host_connection_state(&self, host_id: &HostId) -> Option<&HostConnectionState> {
        match host_id {
            HostId::Local => None,
            HostId::Remote(iid) => self.hosts.statuses.get(iid),
        }
    }

    pub fn is_host_connected(&self, host_id: &HostId) -> bool {
        match host_id {
            HostId::Local => true,
            HostId::Remote(iid) => {
                self.runtime.is_remote_host_connected(*iid)
                    || matches!(
                        self.hosts.statuses.get(iid),
                        Some(HostConnectionState::Connected { .. })
                    )
            }
        }
    }

    pub fn host_rtt_ms(&self, host_id: &HostId) -> Option<u32> {
        match self.host_connection_state(host_id) {
            Some(HostConnectionState::Connected { rtt_ms, .. }) => *rtt_ms,
            _ => None,
        }
    }

    pub fn host_id_for_thread(&self, thread_id: &str) -> HostId {
        self.thread_of_chat(thread_id)
            .map_or_else(|| self.active_host_id(), |row| row.host_id)
    }

    pub fn host_id_for_chat(&self, chat_id: &str) -> HostId {
        self.thread_of_chat(chat_id)
            .map_or_else(|| self.active_host_id(), |row| row.host_id)
    }
}
