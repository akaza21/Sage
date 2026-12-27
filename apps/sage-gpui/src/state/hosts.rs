//! Per-host registry state and isolated `HostWorkspaceMap` scoping `WorkbenchState` by `HostId`.

#[path = "initial_prefs.rs"]
mod initial_prefs;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) use self::initial_prefs::InitialPrefs;

use gpui::{Context, Task};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::chat::AgentChatSplit;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_domain::project::{BootstrapSnapshot, ProjectListItem, ProjectSummary};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_host_protocol::event::ListeningPort;
use sage_host_protocol::id::{HostId, HostInstanceId, RemoteOsKind};
use sage_host_protocol::route::HostConnectionState;
use sage_workbench_store::{RemoteHostOsKind, RemoteHostRecord, RemoteHostSummaryCache};

use super::browser_tabs::ChatRightPaneTabs;
use super::editor_folders::EditorFolders;
use super::new_thread::HostNewThread;
use super::repo_state_ops::empty_repo_status;
use super::{
    BrowserTabMeta, EditorTab, LoadedChat, OpenRequests, ThreadRow, WorkbenchState, is_unsent_key,
};
use crate::runtime::{BackendRuntime, SignInQuestion, listed_threads_from_bootstrap};

pub struct HostWorkspaceSnapshot {
    pub projects: Vec<ProjectListItem>,
    pub bootstrap_loaded: bool,
    pub bootstrap_error: Option<String>,
    pub unscoped_chats: Vec<ProjectListItem>,
    pub active_project: Option<ProjectSummary>,
    pub active_chat_id: Option<String>,
    pub split_chats: Option<AgentChatSplit>,
    pub harnesses: Vec<HarnessDefinition>,
    pub(in crate::state) new_thread: HostNewThread,
    pub selected_harness_id: Option<String>,
    pub selected_model_id: Option<String>,
    pub selected_effort: Option<String>,
    pub selected_access_mode: Option<SessionAccessMode>,
    pub harness_models_cache: Vec<(String, Vec<ModelOption>)>,
    pub chat_pages: HashMap<String, LoadedChat>,
    pub chat_load_errors: HashMap<String, String>,
    pub repositories: ProjectRepositoryStatus,
    pub open_requests: OpenRequests,
    pub editor_tabs: Vec<EditorTab>,
    pub active_editor_tab_id: Option<String>,
    pub(in crate::state) editor_folders: EditorFolders,
    pub browser_tabs: Vec<BrowserTabMeta>,
    pub(crate) chat_right_pane_tabs: ChatRightPaneTabs,
    pub dirty_chat_pages: HashSet<String>,
    pub rail_dirty: bool,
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
            new_thread: HostNewThread::default(),
            selected_harness_id: None,
            selected_model_id: None,
            selected_effort: None,
            selected_access_mode: None,
            harness_models_cache: Vec::new(),
            chat_pages: HashMap::new(),
            chat_load_errors: HashMap::new(),
            repositories: empty_repo_status(),
            open_requests: OpenRequests::default(),
            editor_tabs: Vec::new(),
            active_editor_tab_id: None,
            editor_folders: EditorFolders::default(),
            browser_tabs: Vec::new(),
            chat_right_pane_tabs: ChatRightPaneTabs::default(),
            dirty_chat_pages: HashSet::new(),
            rail_dirty: false,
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

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&HostId, &mut HostWorkspaceSnapshot)> {
        self.entries.iter_mut()
    }
}

#[derive(Default)]
pub struct HostRegistryState {
    pub active_host_id: HostId,
    pub records: Vec<RemoteHostRecord>,
    pub hosts_revision: u64,
    pub open_requests_revision: u64,
    pub statuses: HashMap<HostInstanceId, HostConnectionState>,
    pub cached_summaries: HashMap<HostInstanceId, RemoteHostSummaryCache>,
    pub dev_ports: HashMap<HostInstanceId, Vec<ListeningPort>>,
    pub cached_threads: HashMap<HostInstanceId, Vec<Arc<ThreadRow>>>,
    pub(in crate::state) thread_reads: HashMap<HostInstanceId, Task<()>>,
    pub open_add_host_form: bool,
    pub auto_connect_started: bool,
    pub sign_in_question: Option<SignInQuestion>,
    pub(in crate::state) connect_retries: HashMap<String, Task<()>>,
    pub remote_folder_picker: Option<super::RemoteFolderPickerRequest>,
    pub remote_clone_toasts: HashMap<String, (u64, String)>,
    pub workspaces: HostWorkspaceMap,
}

impl HostRegistryState {
    pub fn load(runtime: &BackendRuntime) -> Self {
        let records = runtime.list_remote_hosts().unwrap_or_default();
        let mut cached_summaries = HashMap::new();
        let mut cached_threads = HashMap::new();
        let mut statuses = HashMap::new();
        let raw_states = runtime.host_connection_states();
        for rec in &records {
            if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
                if let Some(summary) = &rec.cached_summary {
                    cached_summaries.insert(iid, summary.clone());
                }
                let threads = runtime.kept_remote_threads(iid).into_iter();
                let unloaded =
                    |thread| Arc::new(ThreadRow::unloaded_for_host(HostId::Remote(iid), thread));
                cached_threads.insert(iid, threads.map(unloaded).collect());
                if let Some(st) = raw_states.get(&rec.host_id) {
                    statuses.insert(iid, st.clone());
                }
            }
        }
        Self {
            active_host_id: HostId::Local,
            records,
            hosts_revision: 0,
            open_requests_revision: 0,
            statuses,
            cached_summaries,
            dev_ports: HashMap::new(),
            cached_threads,
            thread_reads: HashMap::new(),
            open_add_host_form: false,
            auto_connect_started: false,
            sign_in_question: runtime.sign_in_question(),
            connect_retries: HashMap::new(),
            remote_folder_picker: None,
            remote_clone_toasts: HashMap::new(),
            workspaces: HostWorkspaceMap::default(),
        }
    }

    pub fn record_for(&self, host_id: HostInstanceId) -> Option<&RemoteHostRecord> {
        let target = host_id.to_string();
        self.records.iter().find(|r| r.host_id == target)
    }

    pub fn cache_bootstrap_threads(
        &mut self,
        iid: HostInstanceId,
        snap: &BootstrapSnapshot,
    ) -> bool {
        let prev_by_thread: HashMap<String, Arc<ThreadRow>> = self
            .cached_threads
            .get(&iid)
            .into_iter()
            .flatten()
            .map(|row| (row.thread.thread_id.clone(), Arc::clone(row)))
            .collect();
        let rows: Vec<Arc<ThreadRow>> = listed_threads_from_bootstrap(snap, None)
            .into_iter()
            .map(|thread| {
                if let Some(prev) = prev_by_thread.get(&thread.thread_id) {
                    Arc::new(prev.relisted(thread))
                } else {
                    Arc::new(ThreadRow::unloaded_for_host(HostId::Remote(iid), thread))
                }
            })
            .collect();
        let has_loaded_state = rows.iter().any(|r| r.rail.is_some()) || rows.is_empty();
        let active_turns = if has_loaded_state {
            rows.iter()
                .filter(|r| {
                    r.rail
                        .as_ref()
                        .is_some_and(|m| m.status == sage_ui_model::RailSessionStatus::Working)
                })
                .count() as u32
        } else {
            self.cached_summaries
                .get(&iid)
                .map_or(0, |s| s.active_turns)
        };
        let open_requests = self
            .workspaces
            .get(&HostId::Remote(iid))
            .map(|ws| ws.open_requests.list.len() as u32)
            .or_else(|| self.cached_summaries.get(&iid).map(|s| s.open_requests))
            .unwrap_or(0);
        let threads = rows.iter().map(|row| &row.thread);
        let known = self.cached_threads.get(&iid).into_iter().flatten();
        let changed = !threads.eq(known.map(|row| &row.thread));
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
                active_turns,
                open_requests,
                host_name: self.record_for(iid).map(|r| r.display_name.clone()),
            },
        );
        changed
    }
}

impl WorkbenchState {
    pub fn refresh_host_registry(&mut self) {
        let next_records = self.runtime.list_remote_hosts().unwrap_or_default();
        let records_changed = self.hosts.records != next_records;
        self.hosts.records = next_records;
        let known_ids: HashSet<HostInstanceId> = self
            .hosts
            .records
            .iter()
            .filter_map(|r| HostInstanceId::parse(&r.host_id).ok())
            .collect();
        self.hosts.statuses.retain(|iid, _| known_ids.contains(iid));
        self.hosts
            .cached_summaries
            .retain(|iid, _| known_ids.contains(iid));
        self.hosts
            .cached_threads
            .retain(|iid, _| known_ids.contains(iid));
        self.hosts
            .dev_ports
            .retain(|iid, _| known_ids.contains(iid));
        let stale_ws: Vec<HostId> = self
            .hosts
            .workspaces
            .iter()
            .filter_map(|(hid, _)| match hid {
                HostId::Remote(iid) if !known_ids.contains(iid) => Some(*hid),
                _ => None,
            })
            .collect();
        for hid in stale_ws {
            self.hosts.workspaces.take(&hid);
        }
        let raw_states = self.runtime.host_connection_states();
        self.hosts.connect_retries.retain(|host_id, _| {
            matches!(
                raw_states.get(host_id),
                Some(HostConnectionState::Failed { .. })
            )
        });
        let mut status_changed = false;
        for rec in &self.hosts.records {
            if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
                let next_status = raw_states
                    .get(&rec.host_id)
                    .cloned()
                    .unwrap_or(HostConnectionState::Disconnected);
                if self.hosts.statuses.get(&iid) != Some(&next_status) {
                    self.hosts.statuses.insert(iid, next_status);
                    status_changed = true;
                }
                if let Some(summary) = self.hosts.cached_summaries.get_mut(&iid) {
                    summary.host_name = Some(rec.display_name.clone());
                } else if let Some(summary) = &rec.cached_summary {
                    let mut s = summary.clone();
                    s.host_name = Some(rec.display_name.clone());
                    self.hosts.cached_summaries.insert(iid, s);
                }
            }
        }
        if records_changed || status_changed {
            self.hosts.hosts_revision = self.hosts.hosts_revision.wrapping_add(1);
            self.async_refresh.threads.all_changed();
        }
    }

    pub fn remove_deleted_host_state(&mut self, host_id: &str, cx: &mut Context<Self>) {
        if let Ok(iid) = HostInstanceId::parse(host_id) {
            let target = HostId::Remote(iid);
            if self.hosts.active_host_id == target {
                self.switch_host(HostId::Local, cx);
            }
            self.hosts.statuses.remove(&iid);
            self.hosts.cached_summaries.remove(&iid);
            self.hosts.cached_threads.remove(&iid);
            self.hosts.dev_ports.remove(&iid);
            self.hosts.workspaces.take(&target);
            self.remote_browser_leases
                .retain(|_, lease| lease.host_id != target);
            crate::browser::clear_remote_host_proxy_ports(iid);
        }
        self.refresh_host_registry();
        self.hosts.hosts_revision = self.hosts.hosts_revision.wrapping_add(1);
        self.hosts.open_requests_revision = self.hosts.open_requests_revision.wrapping_add(1);
        self.async_refresh.threads.all_changed();
    }

    pub fn cache_remote_bootstrap(&mut self, iid: HostInstanceId, snap: &BootstrapSnapshot) {
        self.runtime.register_remote_projects(iid, snap);
        if self.hosts.cache_bootstrap_threads(iid, snap) {
            let rows = self.hosts.cached_threads[&iid].iter();
            let threads = rows.map(|row| row.thread.clone()).collect();
            self.runtime.keep_remote_threads(iid, threads);
        }
        let host_id = HostId::Remote(iid);
        self.async_refresh.threads.host_changed(host_id);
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
            HostId::Remote(iid) => self.runtime.is_remote_host_connected(*iid),
        }
    }

    pub fn host_rtt_ms(&self, host_id: &HostId) -> Option<u32> {
        match self.host_connection_state(host_id) {
            Some(HostConnectionState::Connected { rtt_ms, .. }) => *rtt_ms,
            _ => None,
        }
    }

    pub(crate) fn projects_on(&self, host_id: HostId) -> &[ProjectListItem] {
        if host_id == self.active_host_id() {
            return &self.projects;
        }
        let workspace = self.hosts.workspaces.get(&host_id);
        workspace.map_or(&[], |workspace| &workspace.projects)
    }

    pub(crate) fn harnesses_on(&self, host_id: HostId) -> &[HarnessDefinition] {
        if host_id == self.active_host_id() {
            return &self.harnesses;
        }
        let workspace = self.hosts.workspaces.get(&host_id);
        workspace.map_or(&[], |workspace| &workspace.harnesses)
    }

    pub fn host_id_for_thread(&self, thread_id: &str) -> HostId {
        self.host_id_for_chat(thread_id)
    }

    pub fn host_id_for_chat(&self, chat_id: &str) -> HostId {
        if is_unsent_key(chat_id) {
            return self.active_host_id();
        }
        self.thread_of_chat(chat_id)
            .map_or_else(|| self.active_host_id(), |row| row.host_id)
    }
}
