//! Per-host registry state and isolated `HostWorkspaceMap` scoping `WorkbenchState` by `HostId`.

#[path = "agent_sign_in.rs"]
mod agent_sign_in;
#[path = "host_workspace.rs"]
mod host_workspace;
#[path = "initial_prefs.rs"]
mod initial_prefs;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub use self::agent_sign_in::{AgentSignIn, AgentSignInStep};
pub use self::host_workspace::*;
pub(super) use self::initial_prefs::InitialPrefs;

use gpui::{Context, Task};
use sage_acp_store::ListedThread;
use sage_domain::harness::HarnessDefinition;
use sage_domain::project::{BootstrapSnapshot, ProjectListItem};
use sage_host_protocol::event::ListeningPort;
use sage_host_protocol::id::{HostId, HostInstanceId, RemoteOsKind};
use sage_host_protocol::route::{HostConnectError, HostConnectionState};
use sage_workbench_store::{RemoteHostOsKind, RemoteHostRecord, RemoteHostSummaryCache};

use super::{ThreadRow, WorkbenchState, is_unsent_key};
use crate::runtime::{
    BackendRuntime, NOT_CONNECTED, SignInQuestion, listed_threads_from_bootstrap,
    split_side_threads,
};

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
    pub agent_sign_in: Option<AgentSignIn>,
    pub first_connection: Option<(String, HostConnectionState)>,
    pub(in crate::state) chosen_when_ready: Option<String>,
    pub(crate) load_warnings: HashMap<HostInstanceId, &'static str>,
    pub(in crate::state) load_warning_said_at: HashMap<HostInstanceId, std::time::Instant>,
    pub(in crate::state) connect_retries: HashMap<String, Task<()>>,
    pub(in crate::state) asked_to_connect: HashSet<String>,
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
                let threads = runtime.kept_remote_threads(iid);
                cached_threads.insert(iid, thread_rows(iid, threads, &HashMap::new()));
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
            load_warnings: HashMap::new(),
            load_warning_said_at: HashMap::new(),
            cached_threads,
            thread_reads: HashMap::new(),
            open_add_host_form: false,
            auto_connect_started: false,
            sign_in_question: runtime.sign_in_question(),
            agent_sign_in: None,
            first_connection: None,
            chosen_when_ready: None,
            connect_retries: HashMap::new(),
            asked_to_connect: HashSet::new(),
            remote_folder_picker: None,
            remote_clone_toasts: HashMap::new(),
            workspaces: HostWorkspaceMap::default(),
        }
    }

    pub(crate) fn keeps_trying(&self, host_id: &str) -> bool {
        self.connect_retries.contains_key(host_id)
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
        let rows = thread_rows(iid, listed_threads_from_bootstrap(snap), &prev_by_thread);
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
        let listed = |row: &Arc<ThreadRow>| {
            let side_chats = row.side_chats.iter();
            let titles = side_chats.map(|side| (side.chat_id.clone(), side.title.clone()));
            (row.thread.clone(), titles.collect::<Vec<_>>())
        };
        let known = self.cached_threads.get(&iid).into_iter().flatten();
        let changed = !rows.iter().map(listed).eq(known.map(listed));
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
        let runtime = &self.runtime;
        self.hosts
            .load_warnings
            .retain(|iid, _| runtime.is_remote_host_connected(*iid));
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
        let first_connection = self.hosts.records.iter().find_map(|rec| {
            let state = raw_states.get(&rec.host_id)?;
            let is_first = HostInstanceId::parse(&rec.host_id).is_err() && state.is_connecting();
            is_first.then(|| (rec.display_name.clone(), state.clone()))
        });
        let mut status_changed = self.hosts.first_connection != first_connection;
        self.hosts.first_connection = first_connection;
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

    pub(super) fn forget_connection_errors(&mut self) {
        let mut errors = std::mem::take(&mut self.last_send_errors);
        errors.retain(|chat_id, error| {
            let host_id = self.host_id_for_chat(chat_id);
            host_id.is_local()
                || !self.is_host_connected(&host_id)
                || !error.contains(NOT_CONNECTED)
        });
        self.last_send_errors = errors;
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
            self.hosts.load_warning_said_at.remove(&iid);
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
            self.runtime
                .keep_remote_threads(iid, listed_threads_from_bootstrap(snap));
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

    pub(crate) fn not_connected_words(&self, host_id: &HostId) -> String {
        let computer = self.host_display_name(host_id);
        match self.host_connection_state(host_id) {
            Some(HostConnectionState::Failed {
                error: HostConnectError::SignInCancelled | HostConnectError::AuthExpired,
            }) => format!("You are not signed in to {computer}."),
            _ => format!("{computer} is not connected."),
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

    pub(super) fn projects_on_mut(&mut self, host_id: HostId) -> &mut [ProjectListItem] {
        if host_id == self.active_host_id() {
            return &mut self.projects;
        }
        &mut self.hosts.workspaces.entry_mut(host_id).projects
    }

    pub(crate) fn chat_containers_on(
        &self,
        host_id: HostId,
    ) -> impl Iterator<Item = &ProjectListItem> {
        let without_project = if host_id == self.active_host_id() {
            &self.unscoped_chats[..]
        } else {
            let workspace = self.hosts.workspaces.get(&host_id);
            workspace.map_or(&[][..], |workspace| &workspace.unscoped_chats)
        };
        self.projects_on(host_id).iter().chain(without_project)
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

fn thread_rows(
    iid: HostInstanceId,
    listed: Vec<ListedThread>,
    before: &HashMap<String, Arc<ThreadRow>>,
) -> Vec<Arc<ThreadRow>> {
    let (threads, mut side_threads) = split_side_threads(listed);
    let threads = threads
        .into_iter()
        .map(|thread| match before.get(&thread.thread_id) {
            Some(row) => row.relisted(thread),
            None => ThreadRow::unloaded_for_host(HostId::Remote(iid), thread),
        });
    let mut rows: Vec<_> = threads.collect();
    side_threads.sort_by_key(|side| side.created_at);
    for side in side_threads {
        let parent = side.parent_chat_id.as_ref();
        let mut holding = rows.iter_mut();
        let row = holding.find(|row| parent.is_some_and(|id| row.chat_ids.contains(id)));
        if let Some(row) = row {
            row.add_side_chat(side.thread_id, side.title);
        }
    }
    rows.into_iter().map(Arc::new).collect()
}
