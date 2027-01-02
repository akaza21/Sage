//! Remote host transport state, session caches, and wire conversion helpers.

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::ListedThread;
use sage_core::error::AppError;
pub(crate) use sage_core::sync::lock;
use sage_host_protocol::frame::CONNECTION_LOST;
use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind, RemotePath};
use sage_host_protocol::route::{HostConnectionState, RouteKind};
use sage_host_protocol::rpc::{HostRpcError, HostStatusResponse};
use sage_remote_transport::host_manager::HostManager;
use sage_remote_transport::host_manager::{ConnectPhaseTimings, SharedConnectGate};
use sage_remote_transport::session_mux::RemoteHostSession;
use sage_remote_transport::session_terminals::OpenTerminals;
use sage_remote_transport::socks_proxy::LocalSocks5Proxy;
use sage_workbench_store::{RemoteHostArch, RemoteHostOsKind, RemoteHostRoute, SettingsStore};
use tokio::sync::broadcast;
use tokio::task::AbortHandle;
use uuid::Uuid;

use super::connection_try::ConnectedRemoteHost;
pub(crate) use super::connector::{
    RemoteConnector, SshTunnelDialer, register_transport_notice_sink,
};
use super::dev_ports::RemoteDevPortsCache;
use super::sign_in::SignInDesk;
use crate::runtime::RuntimeEvent;
use crate::runtime::unsaved_copies::RemoteCopies;

#[derive(Debug, Clone)]
pub struct HostTestOutcome {
    pub host_id: HostInstanceId,
    pub host_name: String,
    pub os: RemoteOsKind,
    pub arch: RemoteArch,
    pub route: RouteKind,
    pub rtt_ms: u32,
    pub status: HostStatusResponse,
}

pub(crate) struct ActiveRemoteSession {
    pub(crate) instance_id: HostInstanceId,
    pub(crate) generation: u64,
    pub(crate) connect_started_at: Instant,
    pub(crate) session: Arc<RemoteHostSession>,
    pub(crate) socks_proxy: tokio::sync::Mutex<Option<Arc<LocalSocks5Proxy>>>,
    pub(crate) dev_ports: RemoteDevPortsCache,
    pub(crate) event_bridge: Mutex<Option<AbortHandle>>,
}

impl Drop for ActiveRemoteSession {
    fn drop(&mut self) {
        self.dev_ports.clear();
        if let Some(abort) = lock(&self.event_bridge).take() {
            abort.abort();
        }
    }
}

pub(crate) type RemoteRootPathsCache = HashMap<(HostInstanceId, String), Vec<(String, RemotePath)>>;
pub(crate) type RemoteRepoSnapshotsCache =
    HashMap<(HostInstanceId, String), Arc<sage_repo_state::ProjectRepoSnapshot>>;

#[derive(Clone)]
pub(crate) struct RemoteChatAccess {
    pub(crate) mode: Option<SessionAccessMode>,
    pub(crate) binding_id: Option<String>,
}

pub(crate) struct RemoteHostClientState {
    pub(crate) client_id: String,
    pub(crate) sessions: Mutex<HashMap<String, Arc<ActiveRemoteSession>>>,
    pub(crate) by_instance: Mutex<HashMap<HostInstanceId, Arc<ActiveRemoteSession>>>,
    pub(crate) transient: Mutex<HashMap<String, HostConnectionState>>,
    pub(crate) connect_gate: Arc<SharedConnectGate<ConnectedRemoteHost>>,
    pub(crate) last_connect_timings: Mutex<HashMap<String, ConnectPhaseTimings>>,
    pub(crate) session_changed: tokio::sync::Notify,
    pub(crate) next_session_gen: AtomicU64,
    pub(crate) root_paths_cache: Mutex<RemoteRootPathsCache>,
    pub(crate) repo_snapshots: Mutex<RemoteRepoSnapshotsCache>,
    pub(crate) repo_generation: AtomicU64,
    pub(crate) project_hosts: Mutex<HashMap<String, HostInstanceId>>,
    /// Coalesced in-flight remote git refresh state (`None` = running, `Some(force)` = follow-up pending, `#1432`).
    pub(crate) refreshing_repos: Mutex<HashMap<(HostInstanceId, String), Option<bool>>>,
    pub(crate) sign_in: Arc<SignInDesk>,
    pub(crate) chat_access: Mutex<HashMap<String, RemoteChatAccess>>,
    pub(crate) threads_to_keep: Mutex<HashMap<HostInstanceId, Vec<ListedThread>>>,
    pub(crate) threads_kept_at: Mutex<HashMap<HostInstanceId, Instant>>,
    pub(crate) unsaved_copies: RemoteCopies,
    pub(crate) open_terminals: Mutex<HashMap<HostInstanceId, OpenTerminals>>,
    pub(crate) closed_while_away: Mutex<HashMap<HostInstanceId, Vec<u64>>>,
}

impl RemoteHostClientState {
    pub(crate) fn new(events: broadcast::Sender<RuntimeEvent>) -> Self {
        Self {
            client_id: format!("gpui-{}", Uuid::new_v4()),
            sessions: Mutex::new(HashMap::new()),
            by_instance: Mutex::new(HashMap::new()),
            transient: Mutex::new(HashMap::new()),
            connect_gate: Arc::new(SharedConnectGate::new()),
            last_connect_timings: Mutex::new(HashMap::new()),
            session_changed: tokio::sync::Notify::new(),
            next_session_gen: AtomicU64::new(1),
            root_paths_cache: Mutex::new(HashMap::new()),
            repo_snapshots: Mutex::new(HashMap::new()),
            repo_generation: AtomicU64::new(1),
            project_hosts: Mutex::new(HashMap::new()),
            refreshing_repos: Mutex::new(HashMap::new()),
            sign_in: SignInDesk::new(events),
            chat_access: Mutex::new(HashMap::new()),
            threads_to_keep: Mutex::new(HashMap::new()),
            threads_kept_at: Mutex::default(),
            unsaved_copies: RemoteCopies::default(),
            open_terminals: Mutex::default(),
            closed_while_away: Mutex::default(),
        }
    }

    pub(crate) fn shutdown_all(&self) {
        let entries: Vec<_> = lock(&self.sessions).drain().map(|(_, e)| e).collect();
        lock(&self.by_instance).clear();
        lock(&self.root_paths_cache).clear();
        lock(&self.repo_snapshots).clear();
        lock(&self.project_hosts).clear();
        lock(&self.refreshing_repos).clear();
        for entry in entries {
            entry.dev_ports.clear();
            entry.session.shutdown();
        }
    }
}

pub fn friendly_connect_error(host_name: &str, raw_err: &str) -> String {
    let lower = raw_err.to_ascii_lowercase();
    if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("connection refused")
        || lower.contains("unreachable")
        || lower.contains("no route to host")
        || lower.contains("could not resolve")
        || lower.contains("name or service not known")
        || lower.contains("temporary failure in name resolution")
        || lower.contains("connection closed")
        || lower.contains("connection reset")
        || lower.contains("kex_exchange_identification")
        || lower.contains("transport closed")
    {
        return format!(
            "Could not reach {host_name}. Check that the host is on and reachable, then try again."
        );
    }
    if lower.contains("permission denied")
        || lower.contains("publickey")
        || lower.contains("authentication failed")
        || lower.contains("auth failed")
        || lower.contains("auth expired")
    {
        return format!(
            "Could not sign in to {host_name}. Check your SSH key or pairing credentials, then try again."
        );
    }
    let cleaned = raw_err
        .trim()
        .strip_prefix("transport error: ")
        .or_else(|| raw_err.trim().strip_prefix("connect error: "))
        .unwrap_or(raw_err.trim());
    if cleaned.is_empty() {
        format!("Could not connect to {host_name}. Try again.")
    } else {
        format!("Could not connect to {host_name}: {cleaned}")
    }
}

pub fn to_wire_route(route: &RemoteHostRoute) -> sage_core::error::AppResult<RouteKind> {
    let wire: RouteKind = serde_json::to_value(route)
        .and_then(serde_json::from_value)
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    wire.validate()
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    Ok(wire)
}

pub fn to_store_os(os: RemoteOsKind) -> RemoteHostOsKind {
    match os {
        RemoteOsKind::Linux => RemoteHostOsKind::Linux,
        RemoteOsKind::MacOs => RemoteHostOsKind::MacOs,
        RemoteOsKind::Windows => RemoteHostOsKind::Windows,
    }
}

pub fn to_store_arch(arch: RemoteArch) -> RemoteHostArch {
    match arch {
        RemoteArch::X86_64 => RemoteHostArch::X86_64,
        RemoteArch::Aarch64 => RemoteHostArch::Aarch64,
    }
}

pub(super) fn from_store_os(os: RemoteHostOsKind) -> RemoteOsKind {
    match os {
        RemoteHostOsKind::Linux => RemoteOsKind::Linux,
        RemoteHostOsKind::MacOs => RemoteOsKind::MacOs,
        RemoteHostOsKind::Windows => RemoteOsKind::Windows,
    }
}

pub(super) fn from_store_arch(arch: RemoteHostArch) -> RemoteArch {
    match arch {
        RemoteHostArch::X86_64 => RemoteArch::X86_64,
        RemoteHostArch::Aarch64 => RemoteArch::Aarch64,
    }
}

pub(crate) const NOT_CONNECTED: &str =
    "The remote host is not connected. Connect it, then try again.";

pub(crate) fn map_rpc_err(err: HostRpcError) -> AppError {
    AppError::ComputerDidNotAnswer(match err {
        HostRpcError::Disconnected { message } if message == CONNECTION_LOST => {
            "The connection was cut before the remote host answered. Check if it did what you asked, then try again."
                .into()
        }
        HostRpcError::Disconnected { .. } => NOT_CONNECTED.into(),
        HostRpcError::Timeout { .. } => {
            "The remote host did not answer in time. Check if it did what you asked, then try again."
                .into()
        }
        HostRpcError::HostBusy { .. } => {
            "The remote host is busy. Try again in a moment.".into()
        }
        HostRpcError::VersionMismatch { .. } => {
            "The remote host runs a different version of Sage. Update Sage on both, then try again."
                .into()
        }
        HostRpcError::InvalidRequest { message } | HostRpcError::CapacityExceeded { message } => {
            return AppError::InvalidRequest(message);
        }
        other => return AppError::InvalidRequest(other.to_string()),
    })
}

pub(crate) fn read_error(err: AppError) -> String {
    match err {
        AppError::InvalidRequest(message) => message,
        other => other.to_string(),
    }
}

pub(crate) fn hydrate_host_manager(settings: &SettingsStore, hm: &HostManager) {
    for rec in settings.list_remote_hosts().unwrap_or_default() {
        if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
            for wr in rec.routes.iter().filter_map(|r| to_wire_route(r).ok()) {
                let _ = hm.register_host_route(iid, &rec.display_name, wr);
            }
        }
    }
}
