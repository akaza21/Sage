//! `LocalHostEngine` core state and pure accessor methods.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use sage_acp_core::DisplayVersionCache;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_service::{AcpService, BrowserTabQueryError};
use sage_browser::BrowserFailure;
use sage_db::database::Database;
use sage_harness_catalog::HarnessCatalog;
use sage_host_protocol::event::{HostEvent, SequencedHostEvent};
use sage_host_protocol::id::{HostInstanceId, RemoteServerKind};
use sage_host_protocol::rpc::{HostBrowserResult, HostRpcError, RemoteBrowserTabState};
use sage_repo_state::RepoStateService;
use sage_resource_monitor::{ResourceMonitor, ResourceSnapshot};
use sage_terminal::TerminalSessionPort;
use sage_workbench_store::SettingsStore;
use tokio::sync::{broadcast, oneshot};
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::engine_state_types::{
    ActiveSends, BoundedIntentLedger, BoundedPermissionLedger, HostRunMode, QuotaProbeQueue,
    RunningClones, TerminalStreamEvent,
};
use crate::event_sink::OpenRequestWatch;
use crate::local_engine_helpers::{BackgroundTokioRuntime, SentOriginals};
use crate::pty_manager::TerminalStreamManager;
use crate::read_changes::KeptReads;
use crate::staged_uploads::StagedUploadRegistry;

pub use crate::local_engine_helpers::{HostEngineError, Picture, map_app_error};

pub(crate) const MAX_IN_FLIGHT_BROWSER_CALLS: usize = 16;
const MAX_TURN_CLIENT_OWNERS: usize = 256;

pub(crate) type BrowserReplyOutcome =
    Result<(HostBrowserResult, Option<RemoteBrowserTabState>), BrowserFailure>;

pub(crate) struct PendingBrowserCall {
    pub(crate) owner_client_id: String,
    pub(crate) tx: oneshot::Sender<BrowserReplyOutcome>,
}

#[derive(Default)]
pub(crate) struct RemoteBrowserState {
    pub(crate) active_clients: Mutex<HashSet<String>>,
    pub(crate) last_active_client: Mutex<Option<String>>,
    pub(crate) turn_client_owners: Mutex<HashMap<(String, String), String>>,
    pub(crate) browser_tabs: Mutex<Vec<RemoteBrowserTabState>>,
    pub(crate) in_flight: Mutex<HashMap<u64, PendingBrowserCall>>,
    pub(crate) next_call_id: AtomicU64,
}

impl RemoteBrowserState {
    pub(crate) fn connect_client(&self, client_id: &str) {
        self.active_clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(client_id.to_owned());
        *self
            .last_active_client
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(client_id.to_owned());
    }

    pub(crate) fn disconnect_client(&self, client_id: &str) -> bool {
        let is_empty = {
            let mut active = self
                .active_clients
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            active.remove(client_id);
            let mut last = self
                .last_active_client
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if last.as_deref() == Some(client_id) {
                *last = active.iter().next().cloned();
            }
            active.is_empty()
        };
        let orphaned: Vec<_> = {
            let mut calls = self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let ids: Vec<u64> = calls
                .iter()
                .filter_map(|(&id, call)| (call.owner_client_id == client_id).then_some(id))
                .collect();
            ids.into_iter().filter_map(|id| calls.remove(&id)).collect()
        };
        for call in orphaned {
            let _ = call.tx.send(Err(BrowserFailure::OutcomeUnknown));
        }
        is_empty
    }

    pub(crate) fn note_client_activity(&self, client_id: &str, chat: Option<(&str, &str)>) {
        if !self
            .active_clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(client_id)
        {
            return;
        }
        *self
            .last_active_client
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(client_id.to_owned());
        if let Some((project_id, chat_id)) = chat {
            let mut owners = self
                .turn_client_owners
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if owners.len() >= MAX_TURN_CLIENT_OWNERS {
                owners.clear();
            }
            owners.insert(
                (project_id.to_owned(), chat_id.to_owned()),
                client_id.to_owned(),
            );
        }
    }

    pub(crate) fn resolve_owner_client(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        tab_id: u64,
    ) -> Result<String, BrowserFailure> {
        let active = self
            .active_clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if tab_id != 0 {
            let tabs = self
                .browser_tabs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(cid) = tabs.iter().find_map(|t| {
                (&t.project_id == project_id && &t.chat_id == chat_id && t.tab_id == tab_id)
                    .then_some(t.owner_client_id.as_deref())
                    .flatten()
            }) {
                return active
                    .contains(cid)
                    .then(|| cid.to_owned())
                    .ok_or(BrowserFailure::Unavailable);
            }
        }
        if let Some(cid) = self
            .turn_client_owners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(project_id.as_str().to_owned(), chat_id.as_str().to_owned()))
            .cloned()
        {
            return active
                .contains(&cid)
                .then_some(cid)
                .ok_or(BrowserFailure::Unavailable);
        }
        self.last_active_client
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|cid| active.contains(cid.as_str()))
            .cloned()
            .ok_or(BrowserFailure::Unavailable)
    }

    pub(crate) fn settled_tab(&self, label: &str) -> Result<(String, u64), BrowserTabQueryError> {
        self.browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|t| t.tab_label == label)
            .map(|t| (t.url.clone(), t.tab_revision))
            .ok_or(BrowserTabQueryError::TabUnavailable)
    }

    pub(crate) fn upsert_tab(&self, state: RemoteBrowserTabState) {
        let mut tabs = self
            .browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = tabs.iter_mut().find(|t| t.tab_label == state.tab_label) {
            *existing = state;
        } else {
            tabs.push(state);
        }
    }

    pub(crate) fn active_tabs_snapshot(&self) -> Vec<RemoteBrowserTabState> {
        self.browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn clear_all(&self) {
        let drained: Vec<_> = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, call)| call)
            .collect();
        for call in drained {
            let _ = call.tx.send(Err(BrowserFailure::OutcomeUnknown));
        }
    }
}

pub(crate) struct EngineInner {
    pub(crate) profile_dir: PathBuf,
    pub(crate) host_instance_id: HostInstanceId,
    pub(crate) mode: HostRunMode,
    pub(crate) started_at: Instant,
    pub(crate) tokio: tokio::runtime::Handle,
    pub(crate) _tokio_rt: BackgroundTokioRuntime,
    pub(crate) sent_originals: SentOriginals,
    pub(crate) database: Database,
    pub(crate) settings: SettingsStore,
    pub(crate) repo_state: RepoStateService,
    pub(crate) acp: Arc<AcpService>,
    pub(crate) harnesses: HarnessCatalog,
    pub(crate) harness_version_cache: DisplayVersionCache,
    pub(crate) installed_programs: Mutex<Option<HashSet<sage_acp_core::BinaryFileIdentity>>>,
    pub(crate) harness_refresh_in_flight: AtomicBool,
    pub(crate) startup_reconcile_done: AtomicBool,
    pub(crate) startup_reconcile_ready: tokio::sync::watch::Receiver<bool>,
    pub(crate) quota_probe_queue: Mutex<QuotaProbeQueue>,
    pub(crate) terminals: TerminalSessionPort,
    pub(crate) terminal_streams: TerminalStreamManager,
    pub(crate) resource_monitor: Mutex<ResourceMonitor>,
    pub(crate) last_acp_project_id: Arc<Mutex<Option<String>>>,
    pub(crate) layout_lock: Mutex<()>,
    pub(crate) saves_and_moves: Mutex<()>,
    pub(crate) is_quitting: AtomicBool,
    pub(crate) git_writers: Arc<()>,
    pub(crate) clones: RunningClones,
    pub(crate) chats_holding_sends: tokio::sync::watch::Sender<Vec<String>>,
    pub(crate) open_request_watch: Arc<OpenRequestWatch>,
    pub(crate) pending_active_chat: Arc<Mutex<Option<(String, String)>>>,
    pub(crate) active_chat_writer_busy: Arc<AtomicBool>,
    pub(crate) chat_page_load_delay_ms: AtomicU64,
    pub(crate) active_sends: Mutex<ActiveSends>,
    pub(crate) client_intents: Mutex<BoundedIntentLedger>,
    pub(crate) resolved_permissions: Mutex<BoundedPermissionLedger>,
    pub(crate) staged_uploads: Mutex<StagedUploadRegistry>,
    pub(crate) access_limits: Mutex<HashMap<String, SessionAccessMode>>,
    pub(crate) remote_browser: Arc<RemoteBrowserState>,
    pub(crate) kept_reads: KeptReads,
    pub(crate) event_log_id: Uuid,
    pub(crate) event_seq: Arc<AtomicU64>,
    pub(crate) events: broadcast::Sender<SequencedHostEvent>,
    pub(crate) emit: Arc<dyn Fn(HostEvent) + Send + Sync>,
    pub(crate) idle_release_abort: Mutex<Option<AbortHandle>>,
}

#[derive(Clone)]
pub struct LocalHostEngine {
    pub(crate) inner: Arc<EngineInner>,
}

impl LocalHostEngine {
    pub(crate) fn from_inner(inner: Arc<EngineInner>) -> Self {
        Self { inner }
    }

    pub fn host_instance_id(&self) -> HostInstanceId {
        self.inner.host_instance_id
    }

    pub fn host_name(&self) -> String {
        self.settings()
            .device_preferences()
            .map(|p| p.local_device_name)
            .unwrap_or_else(|_| sage_acp_core::detect_local_device_name())
    }

    pub fn server_kind(&self) -> RemoteServerKind {
        match self.inner.mode {
            HostRunMode::InProcess => RemoteServerKind::Daemon,
            HostRunMode::Daemon { server_kind, .. } => server_kind,
        }
    }

    pub fn idle_exit_secs(&self) -> u64 {
        match self.inner.mode {
            HostRunMode::InProcess => 0,
            HostRunMode::Daemon { idle_exit_secs, .. } => idle_exit_secs,
        }
    }

    pub fn daemon_owned_by_us(&self) -> bool {
        match self.inner.mode {
            HostRunMode::InProcess => true,
            HostRunMode::Daemon { started_by_us, .. } => started_by_us,
        }
    }

    pub fn event_log_id(&self) -> Uuid {
        self.inner.event_log_id
    }

    pub fn event_seq(&self) -> u64 {
        self.inner.event_seq.load(Ordering::Acquire)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SequencedHostEvent> {
        self.inner.events.subscribe()
    }

    pub fn emit(&self, event: HostEvent) {
        (self.inner.emit)(event);
    }

    pub fn profile_dir(&self) -> &Path {
        &self.inner.profile_dir
    }

    pub fn database(&self) -> &Database {
        &self.inner.database
    }

    pub fn settings(&self) -> &SettingsStore {
        &self.inner.settings
    }

    pub fn repo_state(&self) -> &RepoStateService {
        &self.inner.repo_state
    }

    pub fn acp(&self) -> &AcpService {
        &self.inner.acp
    }

    pub fn harnesses(&self) -> &HarnessCatalog {
        &self.inner.harnesses
    }

    pub fn terminals(&self) -> &TerminalSessionPort {
        &self.inner.terminals
    }

    pub fn tokio_handle(&self) -> tokio::runtime::Handle {
        self.inner.tokio.clone()
    }

    pub fn sample_resources(&self) -> ResourceSnapshot {
        self.inner
            .resource_monitor
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .sample()
    }

    pub fn active_turn_chat_ids(&self) -> Vec<String> {
        sage_workbench_store::active_turn_chat_ids(self.database()).unwrap_or_default()
    }

    pub fn active_turn_count(&self) -> u32 {
        u32::try_from(self.active_turn_chat_ids().len()).unwrap_or(u32::MAX)
    }

    pub fn active_pty_count(&self) -> u32 {
        self.inner
            .terminals
            .active_session_count()
            .map(|c| u32::try_from(c).unwrap_or(u32::MAX))
            .unwrap_or(0)
    }

    pub fn uptime_secs(&self) -> u64 {
        self.inner.started_at.elapsed().as_secs()
    }

    pub fn connect_client(&self, client_id: &str) {
        self.inner.remote_browser.connect_client(client_id);
        sage_acp_core::visibility::set_has_active_clients(true);
    }

    pub fn disconnect_client(&self, client_id: &str) {
        self.inner.kept_reads.forget_client(client_id);
        self.limit_access_of(client_id, None);
        sage_acp_core::visibility::remove_client_shown_chats(client_id);
        let empty = self.inner.remote_browser.disconnect_client(client_id);
        sage_acp_core::visibility::set_has_active_clients(!empty);
        if empty {
            self.repo_state().set_window_focused(false);
        }
    }

    pub fn subscribe_terminal(
        &self,
        handle: u64,
    ) -> Option<broadcast::Receiver<TerminalStreamEvent>> {
        self.inner.terminal_streams.subscribe(handle)
    }

    pub fn add_terminal_credit(&self, handle: u64, add_bytes: u32) -> Result<(), HostRpcError> {
        self.inner.terminal_streams.add_credit(handle, add_bytes)
    }

    pub(crate) fn terminal_streams(&self) -> &TerminalStreamManager {
        &self.inner.terminal_streams
    }

    pub(crate) fn open_request_watch(&self) -> &OpenRequestWatch {
        &self.inner.open_request_watch
    }

    pub(crate) fn active_browser_tabs_snapshot(&self) -> Vec<RemoteBrowserTabState> {
        self.inner.remote_browser.active_tabs_snapshot()
    }

    pub fn set_chat_page_load_delay(&self, delay: Option<std::time::Duration>) {
        let ms = delay.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        self.inner
            .chat_page_load_delay_ms
            .store(ms, Ordering::Relaxed);
    }

    pub fn chat_page_load_delay(&self) -> Option<std::time::Duration> {
        let ms = self.inner.chat_page_load_delay_ms.load(Ordering::Relaxed);
        (ms > 0).then(|| std::time::Duration::from_millis(ms))
    }

    pub(crate) fn limit_access_of(&self, client_id: &str, limit: Option<SessionAccessMode>) {
        let mut limits = lock_or_recover(&self.inner.access_limits);
        match limit {
            Some(limit) => limits.insert(client_id.to_owned(), limit),
            None => limits.remove(client_id),
        };
    }

    pub(crate) fn access_limit_of(&self, client_id: &str) -> Option<SessionAccessMode> {
        lock_or_recover(&self.inner.access_limits)
            .get(client_id)
            .copied()
    }

    pub fn set_staged_upload_ttl(&self, ttl: std::time::Duration) {
        lock_or_recover(&self.inner.staged_uploads).set_pending_ttl(ttl);
    }
}

fn lock_or_recover<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
