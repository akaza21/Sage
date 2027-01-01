//! `LocalHostEngine` core state and pure accessor methods.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sage_acp_core::DisplayVersionCache;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_service::{AcpResourceStats, AcpService};
use sage_db::database::Database;
use sage_harness_catalog::HarnessCatalog;
use sage_host_protocol::event::{HostEvent, ListeningPort, SequencedHostEvent};
use sage_host_protocol::frame::HostCapabilities;
use sage_host_protocol::id::{HostInstanceId, RemoteServerKind};
use sage_host_protocol::rpc::{HostRpcError, RemoteBrowserTabState};
use sage_repo_state::RepoStateService;
use sage_resource_monitor::{ResourceMonitor, ResourceSnapshot, SelfMemorySampler};
use sage_terminal::TerminalSessionPort;
use sage_workbench_store::SettingsStore;
use tokio::sync::broadcast;
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::dispatch_trace::{HostResourceStats, advertised_host_capabilities};
use crate::editor_open_cache::EditorOpenCache;
use crate::editor_transfer::EditorTransferStore;
use crate::engine_state_types::{
    ActiveSends, BoundedIntentLedger, BoundedPermissionLedger, HarnessInstallManager, HostRunMode,
    QuotaProbeQueue, RunningClones, RunningLogins, SessionImportManager, TerminalStreamEvent,
};
use crate::event_sink::OpenRequestWatch;
use crate::kept_reads::{KeptReads, KeptReadsStats};
use crate::local_engine_helpers::{BackgroundTokioRuntime, SentOriginals};
use crate::port_probe::DevPortProbeCache;
use crate::pty_manager::TerminalStreamManager;
use crate::staged_uploads::StagedUploadRegistry;

pub use crate::local_engine_helpers::{HostEngineError, Picture, map_app_error};
pub(crate) use crate::remote_browser_state::{PendingBrowserCall, RemoteBrowserState};

pub(crate) type ColdActivationLocks = HashMap<(String, String), Arc<tokio::sync::Mutex<()>>>;
pub(crate) type SaveRecoveryPending = Mutex<Option<HashSet<(String, String)>>>;
pub(crate) type SaveRecoveryLocks = Mutex<HashMap<(String, String), Arc<Mutex<()>>>>;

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
    pub(crate) harness_prewarm_in_flight: AtomicBool,
    pub(crate) preferred_harness_id: Mutex<Option<String>>,
    pub(crate) startup_reconcile_done: AtomicBool,
    pub(crate) startup_reconcile_ready: tokio::sync::watch::Receiver<bool>,
    pub(crate) deferred_maintenance_started: AtomicBool,
    pub(crate) deferred_maintenance_completed: AtomicBool,
    pub(crate) quota_probe_queue: Mutex<QuotaProbeQueue>,
    pub(crate) terminals: Arc<TerminalSessionPort>,
    pub(crate) terminal_streams: TerminalStreamManager,
    pub(crate) resource_monitor: Mutex<ResourceMonitor>,
    pub(crate) self_memory_sampler: Mutex<SelfMemorySampler>,
    pub(crate) dev_port_cache: DevPortProbeCache,
    pub(crate) editor_open_cache: EditorOpenCache,
    pub(crate) editor_transfers: EditorTransferStore,
    pub(crate) last_acp_project_id: Arc<Mutex<Option<String>>>,
    pub(crate) layout_lock: Mutex<()>,
    pub(crate) saves_and_moves: Mutex<()>,
    pub(crate) is_quitting: AtomicBool,
    pub(crate) git_writers: Arc<()>,
    pub(crate) clones: RunningClones,
    pub(crate) logins: Arc<RunningLogins>,
    pub(crate) import_jobs: Arc<SessionImportManager>,
    pub(crate) harness_installs: Arc<HarnessInstallManager>,
    pub(crate) chats_holding_sends: tokio::sync::watch::Sender<Vec<String>>,
    pub(crate) open_request_watch: Arc<OpenRequestWatch>,
    pub(crate) pending_active_chat: Arc<Mutex<Option<(String, String)>>>,
    pub(crate) active_chat_writer_busy: Arc<AtomicBool>,
    pub(crate) chat_page_load_delay_ms: AtomicU64,
    pub(crate) active_sends: Mutex<ActiveSends>,
    pub(crate) cold_activations: Mutex<ColdActivationLocks>,
    pub(crate) client_intents: Mutex<BoundedIntentLedger>,
    pub(crate) resolved_permissions: Mutex<BoundedPermissionLedger>,
    pub(crate) staged_uploads: Mutex<StagedUploadRegistry>,
    pub(crate) access_limits: Mutex<HashMap<String, SessionAccessMode>>,
    pub(crate) guest_projects: Mutex<HashMap<String, String>>,
    pub(crate) remote_browser: Arc<RemoteBrowserState>,
    pub(crate) kept_reads: KeptReads,
    pub(crate) bootstrap_fast_hits: AtomicU64,
    pub(crate) bootstrap_full_builds: AtomicU64,
    pub(crate) chat_refresh_reused_terminal_turns: AtomicU64,
    pub(crate) chat_refresh_reused_turn_json: AtomicU64,
    pub(crate) chat_refresh_reused_live_items: AtomicU64,
    pub(crate) event_log_id: Uuid,
    pub(crate) event_seq: Arc<AtomicU64>,
    pub(crate) events: broadcast::Sender<SequencedHostEvent>,
    pub(crate) emit: Arc<dyn Fn(HostEvent) + Send + Sync>,
    pub(crate) idle_release_abort: Mutex<Option<AbortHandle>>,
    pub(crate) under_memory_pressure: AtomicBool,
    pub(crate) save_recovery_done: AtomicBool,
    pub(crate) save_recovery_pending: SaveRecoveryPending,
    pub(crate) save_recovery_locks: SaveRecoveryLocks,
    pub(crate) last_persisted_harness_auth: Mutex<HashMap<String, String>>,
    pub(crate) search_catchup_in_flight: Mutex<HashSet<String>>,
}

#[derive(Clone)]
pub struct LocalHostEngine {
    pub(crate) inner: Arc<EngineInner>,
    pub(crate) guest: Option<Arc<str>>,
}

impl LocalHostEngine {
    pub(crate) fn from_inner(inner: Arc<EngineInner>) -> Self {
        Self { inner, guest: None }
    }

    pub fn host_instance_id(&self) -> HostInstanceId {
        self.inner.host_instance_id
    }

    pub fn capabilities(&self, tailscale_serve: bool) -> HostCapabilities {
        advertised_host_capabilities(tailscale_serve)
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

    pub fn acp_resource_stats(&self) -> AcpResourceStats {
        self.inner.acp.resource_stats()
    }

    pub fn host_resource_stats(&self) -> HostResourceStats {
        let kept = self.inner.kept_reads.stats();
        let (pending_staged_uploads, ready_staged_uploads) = self.staged_upload_counts();
        HostResourceStats {
            acp: self.inner.acp.resource_stats(),
            kept_reads_bytes: kept.total_bytes,
            kept_reads_entries: kept.entry_count,
            kept_reads_clients: kept.client_count,
            remote_terminal_streams: self.inner.terminal_streams.active_count(),
            remote_terminal_replay_bytes: self.inner.terminal_streams.total_replay_bytes(),
            pending_staged_uploads,
            ready_staged_uploads,
        }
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

    pub fn self_memory_refresh_count(&self) -> u64 {
        self.inner
            .self_memory_sampler
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .refresh_count()
    }

    pub fn set_self_memory_ttl(&self, ttl: Duration) {
        *self
            .inner
            .self_memory_sampler
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = SelfMemorySampler::with_ttl(ttl);
    }

    pub fn invalidate_self_memory_cache(&self) {
        self.inner
            .self_memory_sampler
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .invalidate();
    }

    pub async fn list_dev_ports(&self) -> Vec<ListeningPort> {
        self.inner.dev_port_cache.list(false).await
    }

    pub async fn list_dev_ports_fresh(&self) -> Vec<ListeningPort> {
        self.inner.dev_port_cache.list(true).await
    }

    pub fn set_dev_ports_cache_ttl(&self, ttl: Duration) {
        self.inner.dev_port_cache.set_ttl(ttl);
    }

    pub fn invalidate_dev_ports_cache(&self) {
        self.inner.dev_port_cache.invalidate();
    }

    pub fn dev_ports_probe_count(&self) -> u64 {
        self.inner.dev_port_cache.probe_count()
    }

    pub fn bootstrap_fast_path_hits(&self) -> u64 {
        self.inner.bootstrap_fast_hits.load(Ordering::Relaxed)
    }

    pub fn bootstrap_full_build_count(&self) -> u64 {
        self.inner.bootstrap_full_builds.load(Ordering::Relaxed)
    }

    pub fn chat_refresh_reuse_counts(&self) -> (u64, u64, u64) {
        (
            self.inner
                .chat_refresh_reused_terminal_turns
                .load(Ordering::Relaxed),
            self.inner
                .chat_refresh_reused_turn_json
                .load(Ordering::Relaxed),
            self.inner
                .chat_refresh_reused_live_items
                .load(Ordering::Relaxed),
        )
    }

    pub fn set_kept_reads_byte_caps(&self, per_client_bytes: usize, global_bytes: usize) {
        self.inner
            .kept_reads
            .set_byte_caps(per_client_bytes, global_bytes);
    }

    pub fn kept_reads_stats(&self) -> KeptReadsStats {
        self.inner.kept_reads.stats()
    }

    pub fn staged_upload_counts(&self) -> (usize, usize) {
        self.inner
            .staged_uploads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .counts()
    }

    pub fn deferred_startup_maintenance_completed(&self) -> bool {
        self.inner
            .deferred_maintenance_completed
            .load(Ordering::Acquire)
    }

    pub fn connect_client(&self, client_id: &str) {
        self.inner.remote_browser.connect_client(client_id);
        sage_acp_core::visibility::set_has_active_clients(true);
    }

    pub fn disconnect_client(&self, client_id: &str) {
        self.inner.kept_reads.forget_client(client_id);
        self.inner
            .staged_uploads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .forget_client(client_id);
        self.inner.editor_transfers.cancel_client(client_id);
        self.limit_access_of(client_id, None);
        self.forget_guest(client_id);
        sage_acp_core::visibility::remove_client_shown_chats(client_id);
        let empty = self.inner.remote_browser.disconnect_client(client_id);
        sage_acp_core::visibility::set_has_active_clients(!empty);
        if empty {
            self.follow_app_window();
        }
    }

    /// Without the window of an app, or with that window behind others, only clients count.
    pub(crate) fn follow_app_window(&self) {
        let is_in_front = sage_acp_core::visibility::is_app_in_front();
        self.repo_state().set_window_focused(is_in_front);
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

    pub fn set_staged_upload_ttl(&self, ttl: Duration) {
        self.inner
            .staged_uploads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_pending_ttl(ttl);
    }
}
