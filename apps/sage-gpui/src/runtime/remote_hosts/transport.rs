//! Remote host transport state, `RemoteConnector`, and multiplexed loopback tunnel dialer.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::ListedThread;
use sage_core::error::AppError;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::{HostId, HostInstanceId, RemoteArch, RemoteOsKind, RemotePath};
use sage_host_protocol::route::{BootstrapStage, HostConnectError, HostConnectionState, RouteKind};
use sage_host_protocol::rpc::{HostRpcError, HostStatusResponse};
use sage_remote_transport::TransportError;
use sage_remote_transport::bootstrap::{
    MAX_HOST_BINARY_BYTES, arch_slug, ensure_remote_binary_with_provider, os_slug, sha256_hex,
};
use sage_remote_transport::host_manager::HostManager;
use sage_remote_transport::route_manager::RouteSelector;
use sage_remote_transport::session_mux::RemoteHostSession;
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

pub(crate) struct RemoteHostClientState {
    pub(crate) client_id: String,
    pub(crate) sessions: Mutex<HashMap<String, Arc<ActiveRemoteSession>>>,
    pub(crate) by_instance: Mutex<HashMap<HostInstanceId, Arc<ActiveRemoteSession>>>,
    pub(crate) transient: Mutex<HashMap<String, HostConnectionState>>,
    pub(crate) root_paths_cache: Mutex<RemoteRootPathsCache>,
    pub(crate) repo_snapshots: Mutex<RemoteRepoSnapshotsCache>,
    pub(crate) project_hosts: Mutex<HashMap<String, HostInstanceId>>,
    pub(crate) refreshing_repos: Mutex<HashSet<(HostInstanceId, String)>>,
    pub(crate) sign_in: Arc<SignInDesk>,
    pub(crate) access_modes: Mutex<HashMap<String, SessionAccessMode>>,
    pub(crate) threads_to_keep: Mutex<HashMap<HostInstanceId, Vec<ListedThread>>>,
    pub(crate) keeping_threads: Mutex<()>,
    pub(crate) unsaved_copies: RemoteCopies,
}

impl RemoteHostClientState {
    pub(crate) fn new(events: broadcast::Sender<RuntimeEvent>) -> Self {
        Self {
            client_id: format!("gpui-{}", Uuid::new_v4()),
            sessions: Mutex::new(HashMap::new()),
            by_instance: Mutex::new(HashMap::new()),
            transient: Mutex::new(HashMap::new()),
            root_paths_cache: Mutex::new(HashMap::new()),
            repo_snapshots: Mutex::new(HashMap::new()),
            project_hosts: Mutex::new(HashMap::new()),
            refreshing_repos: Mutex::new(HashSet::new()),
            sign_in: SignInDesk::new(events),
            access_modes: Mutex::new(HashMap::new()),
            threads_to_keep: Mutex::new(HashMap::new()),
            keeping_threads: Mutex::new(()),
            unsaved_copies: RemoteCopies::default(),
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

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

static TRANSPORT_NOTICES: Mutex<Option<broadcast::Sender<RuntimeEvent>>> = Mutex::new(None);

pub(crate) fn register_transport_notice_sink(tx: broadcast::Sender<RuntimeEvent>) {
    *lock(&TRANSPORT_NOTICES) = Some(tx);
}

fn find_local_host_binary(
    profile_dir: &std::path::Path,
    current_exe: Option<&std::path::Path>,
    os: RemoteOsKind,
    arch: RemoteArch,
) -> Result<Option<(Vec<u8>, String)>, String> {
    let tag = format!("{}-{}", os_slug(os), arch_slug(arch));
    let mut candidates = Vec::new();
    if let Ok(explicit) = std::env::var(format!(
        "SAGE_HOST_BIN_{}_{}",
        os_slug(os).to_ascii_uppercase(),
        arch_slug(arch).to_ascii_uppercase()
    )) {
        candidates.push(PathBuf::from(explicit));
    }
    candidates.push(
        profile_dir
            .join("remote-bins")
            .join(format!("sage-host-{tag}")),
    );
    if let Some(dir) = current_exe.and_then(|p| p.parent()) {
        candidates.push(dir.join(format!("sage-host-{tag}")));
        let same_target =
            os == sage_host_runtime::current_os_kind() && arch == sage_host_runtime::current_arch();
        if same_target {
            let local_name = if cfg!(windows) {
                "sage-host.exe"
            } else {
                "sage-host"
            };
            candidates.push(dir.join(local_name));
        }
    }
    let mut oversized_note: Option<String> = None;
    for path in candidates {
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        if meta.len() as usize > MAX_HOST_BINARY_BYTES {
            let size_mb = (meta.len() as f64) / (1024.0 * 1024.0);
            let limit_mb = MAX_HOST_BINARY_BYTES / (1024 * 1024);
            oversized_note = Some(format!(
                "Found sage-host binary at {}, but it is {:.1} MB (exceeds the {limit_mb} MB upload limit). Build a release binary or install it on the remote computer manually.",
                path.display(),
                size_mb
            ));
            continue;
        }
        if let Ok(bytes) = std::fs::read(&path) {
            let hex = sha256_hex(&bytes);
            return Ok(Some((bytes, hex)));
        }
    }
    if let Some(err) = oversized_note {
        return Err(err);
    }
    Ok(None)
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
    fn dial_loopback(
        &self,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedTunnelStream, TransportError>> + Send + '_>> {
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
    pub(crate) on_stage: Arc<dyn Fn(BootstrapStage) + Send + Sync>,
}

async fn dial_route(
    c: &RemoteConnector,
    route: RouteKind,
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
            let master = Arc::new(
                SshControlMaster::connect(
                    target.clone(),
                    opts,
                    Some(c.sign_in.prompts_for(target, &c.computer)),
                    current_exe.as_deref(),
                    Some(notice_tx),
                )
                .await?,
            );
            let profile_dir = c.profile.clone();
            let exe_ref = current_exe.clone();
            let bin = ensure_remote_binary_with_provider(
                master.as_ref(),
                env!("CARGO_PKG_VERSION"),
                None,
                move |os, arch| find_local_host_binary(&profile_dir, exe_ref.as_deref(), os, arch),
                &mut |stage| (c.on_stage)(stage),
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
            })
        }
    }
}

impl TransportConnector for RemoteConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        Box::pin(async move {
            let ordered = RouteSelector
                .order_routes(&self.routes, None)
                .map_err(TransportError::Connect)?;
            let mut last_err = None;
            for route in ordered {
                match dial_route(self, route).await {
                    Ok(s) => return Ok(s),
                    Err(TransportError::Connect(e)) if e.needs_a_person() => {
                        return Err(TransportError::Connect(e));
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            Err(last_err.unwrap_or(TransportError::Closed))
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
        || lower.contains("transport closed")
    {
        return format!(
            "Could not reach {host_name}. Check that the computer is on and reachable, then try again."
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

pub fn to_wire_route(route: &RemoteHostRoute) -> Result<RouteKind, String> {
    let json = serde_json::to_value(route).map_err(|e| e.to_string())?;
    let wire: RouteKind = serde_json::from_value(json).map_err(|e| e.to_string())?;
    wire.validate().map_err(|e| e.to_string())?;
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
    "The remote computer is not connected. Connect it, then try again.";

pub(crate) fn map_rpc_err(err: HostRpcError) -> AppError {
    AppError::InvalidRequest(match err {
        HostRpcError::Disconnected { .. } => NOT_CONNECTED.into(),
        HostRpcError::Timeout { .. } => {
            "The remote computer did not answer in time. Check if it did what you asked, then try again."
                .into()
        }
        HostRpcError::HostBusy { .. } => {
            "The remote computer is busy. Try again in a moment.".into()
        }
        HostRpcError::VersionMismatch { .. } => {
            "The remote computer runs a different version of Sage. Update Sage on both, then try again."
                .into()
        }
        HostRpcError::InvalidRequest { message } => message,
        other => other.to_string(),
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
            for r in &rec.routes {
                if let Ok(wr) = to_wire_route(r) {
                    let _ = hm.register_host_route(iid, &rec.display_name, wr);
                }
            }
        }
    }
}
