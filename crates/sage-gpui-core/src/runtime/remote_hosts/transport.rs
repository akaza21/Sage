//! Remote host transport state, `RemoteConnector`, and multiplexed loopback tunnel dialer.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::ListedThread;
use sage_core::error::AppError;
pub(crate) use sage_core::sync::lock;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::frame::CONNECTION_LOST;
use sage_host_protocol::id::{HostId, HostInstanceId, RemoteArch, RemoteOsKind, RemotePath};
use sage_host_protocol::route::{BootstrapStage, HostConnectError, HostConnectionState, RouteKind};
use sage_host_protocol::rpc::{HostRpcError, HostStatusResponse};
use sage_remote_transport::TransportError;
use sage_remote_transport::bootstrap::ensure_remote_binary;
use sage_remote_transport::host_manager::HostManager;
use sage_remote_transport::route_manager::RouteSelector;
use sage_remote_transport::session_mux::RemoteHostSession;
use sage_remote_transport::session_terminals::OpenTerminals;
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_remote_transport::socks_proxy::{
    BoxedTunnelStream, LocalSocks5Proxy, LoopbackTunnelDialer,
};
use sage_remote_transport::ssh_argv::ControlMasterOptions;
use sage_remote_transport::ssh_transport::SshControlMaster;
use sage_remote_transport::tailscale_transport::{
    CredentialStore, TailscaleWssTransport, TlsClientOptions, cred_store_dir,
};
use sage_workbench_store::{RemoteHostArch, RemoteHostOsKind, RemoteHostRoute, SettingsStore};
use tokio::sync::broadcast;
use tokio::task::AbortHandle;
use uuid::Uuid;

use super::connection_try::ConnectionTry;
use super::local_helper::find_local_helper;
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
    pub(crate) session: Arc<RemoteHostSession>,
    pub(crate) socks_proxy: tokio::sync::Mutex<Option<Arc<LocalSocks5Proxy>>>,
    pub(crate) event_bridge: Mutex<Option<AbortHandle>>,
}

impl Drop for ActiveRemoteSession {
    fn drop(&mut self) {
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
    pub(crate) connecting: Mutex<HashMap<String, ConnectionTry>>,
    pub(crate) root_paths_cache: Mutex<RemoteRootPathsCache>,
    pub(crate) repo_snapshots: Mutex<RemoteRepoSnapshotsCache>,
    pub(crate) repo_generation: AtomicU64,
    pub(crate) project_hosts: Mutex<HashMap<String, HostInstanceId>>,
    pub(crate) refreshing_repos: Mutex<HashSet<(HostInstanceId, String)>>,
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
            connecting: Mutex::default(),
            root_paths_cache: Mutex::new(HashMap::new()),
            repo_snapshots: Mutex::new(HashMap::new()),
            repo_generation: AtomicU64::new(1),
            project_hosts: Mutex::new(HashMap::new()),
            refreshing_repos: Mutex::new(HashSet::new()),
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
            entry.session.shutdown();
        }
    }
}

static TRANSPORT_NOTICES: Mutex<Option<broadcast::Sender<RuntimeEvent>>> = Mutex::new(None);

pub(crate) fn register_transport_notice_sink(tx: broadcast::Sender<RuntimeEvent>) {
    *lock(&TRANSPORT_NOTICES) = Some(tx);
}

fn emit_transport_notice(host_id: HostId, notice: String) {
    let Some(tx) = lock(&TRANSPORT_NOTICES).clone() else {
        return;
    };
    let _ = tx.send(RuntimeEvent::Host(HostEventEnvelope {
        host_id,
        event: HostEvent::Toast {
            message: notice,
            is_error: false,
        },
    }));
}

pub(crate) struct SshTunnelDialer {
    pub(crate) client_id: String,
    pub(crate) session: Arc<RemoteHostSession>,
}

impl LoopbackTunnelDialer for SshTunnelDialer {
    fn dial_loopback(&self, port: u16) -> BoxFuture<'_, Result<BoxedTunnelStream, TransportError>> {
        Box::pin(async move {
            self.session
                .open_loopback_tunnel(&self.client_id, port)
                .await
        })
    }
}

pub(crate) struct RemoteConnector {
    pub(crate) routes: Vec<RouteKind>,
    pub(crate) expected: Option<HostInstanceId>,
    pub(crate) timeout: u16,
    pub(crate) profile: PathBuf,
    pub(crate) idle_exit_secs: Option<u64>,
    pub(crate) pinned_tailnet: Option<String>,
    pub(crate) computer: String,
    pub(crate) sign_in: Arc<SignInDesk>,
    pub(crate) may_ask_person: AtomicBool,
    pub(crate) on_stage: Arc<dyn Fn(BootstrapStage) + Send + Sync>,
    pub(crate) last_route: Mutex<Option<RouteKind>>,
}

async fn dial_route(
    c: &RemoteConnector,
    route: RouteKind,
    signs_in: bool,
) -> Result<WireTransportStream, TransportError> {
    match &route {
        RouteKind::TailscaleServeWss { url } => {
            let id = c
                .expected
                .ok_or(TransportError::Connect(HostConnectError::AuthExpired))?;
            let cred = CredentialStore::in_dir(cred_store_dir(&c.profile))
                .load(id)?
                .ok_or(TransportError::Connect(HostConnectError::AuthExpired))?;
            let pinned = c.pinned_tailnet.as_deref().or(cred.tailnet_name.as_deref());
            let (reader, writer) = TailscaleWssTransport::connect_pinned(
                url,
                &cred.token,
                pinned,
                &TlsClientOptions::default(),
            )
            .await?;
            Ok(WireTransportStream {
                reader,
                writer,
                route,
                guard: None,
                sign_in: None,
            })
        }
        RouteKind::TailscaleSsh { target } | RouteKind::DirectSsh { target } => {
            let current_exe = std::env::current_exe().ok();
            let (notice_tx, mut notice_rx) = tokio::sync::mpsc::channel::<String>(8);
            let notice_host = c.expected.map_or(HostId::Local, HostId::Remote);
            let computer = c.computer.clone();
            tokio::spawn(async move {
                while let Some(url) = notice_rx.recv().await {
                    let notice = format!("Open {url} to sign in to {computer}.");
                    emit_transport_notice(notice_host, notice);
                }
            });
            let opts = ControlMasterOptions {
                connect_timeout_secs: c.timeout,
                use_askpass: false,
            };
            let may_ask = signs_in && c.may_ask_person.load(Ordering::Acquire);
            let prompts = signs_in.then(|| c.sign_in.prompts_for(target, &c.computer, may_ask));
            let master = Arc::new(
                SshControlMaster::connect(
                    target.clone(),
                    opts,
                    prompts.clone(),
                    current_exe.as_deref(),
                    may_ask.then_some(notice_tx),
                )
                .await?,
            );
            let profile_dir = c.profile.clone();
            let exe_ref = current_exe.clone();
            let bin = ensure_remote_binary(
                master.as_ref(),
                env!("CARGO_PKG_VERSION"),
                None,
                move |os, arch| find_local_helper(&profile_dir, exe_ref.as_deref(), os, arch),
                &mut |stage| {
                    if signs_in {
                        (c.on_stage)(stage);
                    }
                },
            )
            .await?;
            let (stdout, stdin, guard) = master
                .spawn_stdio_proxy(&bin.remote_path, None, c.idle_exit_secs)
                .await?
                .split();
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(stdout)),
                writer: Box::new(LengthPrefixedWriter(stdin)),
                route,
                guard: Some(Box::new((master, guard))),
                sign_in: prompts,
            })
        }
    }
}

impl TransportConnector for RemoteConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        Box::pin(async move {
            let last_route = lock(&self.last_route).clone();
            let ordered = RouteSelector
                .order_routes(&self.routes, last_route.as_ref())
                .map_err(TransportError::Connect)?;
            let (mut last_err, mut expired) = (None, None);
            for route in ordered {
                match dial_route(self, route, true).await {
                    Ok(s) => {
                        self.may_ask_person.store(true, Ordering::Release);
                        *lock(&self.last_route) = Some(s.route.clone());
                        return Ok(s);
                    }
                    Err(e @ TransportError::Connect(HostConnectError::AuthExpired)) => {
                        expired = Some(e);
                    }
                    Err(TransportError::Connect(e)) if e.needs_a_person() => {
                        return Err(TransportError::Connect(e));
                    }
                    Err(e @ TransportError::HelperInTheWay(_)) => {
                        self.may_ask_person.store(false, Ordering::Release);
                        return Err(e);
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            let error = if last_route.is_some() {
                last_err.or(expired)
            } else {
                expired.or(last_err)
            };
            Err(error.unwrap_or(TransportError::Closed))
        })
    }

    fn connect_better<'a>(
        &'a self,
        current: &'a RouteKind,
    ) -> BoxFuture<'a, Option<WireTransportStream>> {
        Box::pin(async move {
            let ordered = RouteSelector.order_routes(&self.routes, None).ok()?;
            let is_better = |route: &RouteKind| route.priority_rank() > current.priority_rank();
            for route in ordered.into_iter().filter(is_better) {
                if let Ok(stream) = dial_route(self, route, false).await {
                    *lock(&self.last_route) = Some(stream.route.clone());
                    return Some(stream);
                }
            }
            None
        })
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
