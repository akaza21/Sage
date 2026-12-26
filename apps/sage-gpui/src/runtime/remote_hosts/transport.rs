//! Remote host transport state, `RemoteConnector`, and SOCKS5 SSH loopback dialer.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context as TaskContext, Poll};

use sage_core::error::AppError;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::{HostId, HostInstanceId, RemoteArch, RemoteOsKind};
use sage_host_protocol::route::{HostConnectError, HostConnectionState, RouteKind};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError, HostStatusResponse};
use sage_host_runtime::backend::HostBackend as _;
use sage_remote_transport::TransportError;
use sage_remote_transport::askpass::{AskpassBroker, AskpassPromptHandler};
use sage_remote_transport::bootstrap::ensure_remote_binary;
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
use sage_remote_transport::ssh_transport::{PortForwardLease, SshControlMaster};
use sage_remote_transport::tailscale_transport::{
    CredentialStore, TailscaleWssTransport, TlsClientOptions, cred_store_dir,
};
use sage_workbench_store::{RemoteHostArch, RemoteHostOsKind, RemoteHostRoute, SettingsStore};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::runtime::RuntimeEvent;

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
    pub(crate) ssh_master: Arc<Mutex<Option<Arc<SshControlMaster>>>>,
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

pub(crate) struct RemoteHostClientState {
    pub(crate) client_id: String,
    pub(crate) sessions: Mutex<HashMap<String, Arc<ActiveRemoteSession>>>,
    pub(crate) by_instance: Mutex<HashMap<HostInstanceId, Arc<ActiveRemoteSession>>>,
    pub(crate) transient: Mutex<HashMap<String, HostConnectionState>>,
}

impl RemoteHostClientState {
    pub(crate) fn new() -> Self {
        Self {
            client_id: format!("gpui-{}", Uuid::new_v4()),
            sessions: Mutex::new(HashMap::new()),
            by_instance: Mutex::new(HashMap::new()),
            transient: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn shutdown_all(&self) {
        let entries: Vec<_> = lock(&self.sessions).drain().map(|(_, e)| e).collect();
        lock(&self.by_instance).clear();
        for entry in entries {
            entry.session.shutdown();
        }
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct ForwardedTcpStream {
    stream: TcpStream,
    _lease: PortForwardLease,
}

impl AsyncRead for ForwardedTcpStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for ForwardedTcpStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

type TunnelSessionMap = HashMap<usize, (String, Weak<RemoteHostSession>)>;

static TUNNEL_SESSIONS: Mutex<Option<TunnelSessionMap>> = Mutex::new(None);
static TRANSPORT_NOTICES: Mutex<Option<broadcast::Sender<RuntimeEvent>>> = Mutex::new(None);
static ASKPASS_HANDLER: Mutex<Option<AskpassPromptHandler>> = Mutex::new(None);

pub(crate) fn register_tunnel_session(
    ssh_master: &Arc<Mutex<Option<Arc<SshControlMaster>>>>,
    client_id: String,
    session: &Arc<RemoteHostSession>,
) {
    let mut guard = lock(&TUNNEL_SESSIONS);
    let map = guard.get_or_insert_with(HashMap::new);
    map.retain(|_, (_, s)| s.strong_count() > 0);
    map.insert(
        Arc::as_ptr(ssh_master) as usize,
        (client_id, Arc::downgrade(session)),
    );
}

pub(crate) fn register_transport_notice_sink(tx: broadcast::Sender<RuntimeEvent>) {
    *lock(&TRANSPORT_NOTICES) = Some(tx);
}

#[expect(dead_code, reason = "registered by desktop SSH askpass UI hook")]
pub(crate) fn register_askpass_handler(handler: Option<AskpassPromptHandler>) {
    *lock(&ASKPASS_HANDLER) = handler;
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
    pub(crate) ssh_master: Arc<Mutex<Option<Arc<SshControlMaster>>>>,
}

impl LoopbackTunnelDialer for SshTunnelDialer {
    fn dial_loopback(
        &self,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedTunnelStream, TransportError>> + Send + '_>> {
        Box::pin(async move {
            let master = lock(&self.ssh_master).clone();
            if let Some(master) = master {
                let lease = master.open_port_forward(port).await?;
                let stream = TcpStream::connect(lease.local_addr()).await?;
                return Ok(Box::new(ForwardedTcpStream {
                    stream,
                    _lease: lease,
                }) as BoxedTunnelStream);
            }
            let key = Arc::as_ptr(&self.ssh_master) as usize;
            let found = lock(&TUNNEL_SESSIONS)
                .as_ref()
                .and_then(|map| map.get(&key))
                .and_then(|(cid, weak)| weak.upgrade().map(|s| (cid.clone(), s)));
            let Some((client_id, session)) = found else {
                return Err(TransportError::Connect(HostConnectError::Transport(
                    "SSH or active remote session required for loopback tunnel".into(),
                )));
            };
            match session
                .call(
                    &client_id,
                    HostRequest::OpenTunnel {
                        target_host: "127.0.0.1".to_owned(),
                        target_port: port,
                    },
                )
                .await
                .map_err(TransportError::Rpc)?
            {
                HostResponse::TunnelOpened { tunnel_id } => {
                    let _ = session
                        .call(&client_id, HostRequest::CloseTunnel { tunnel_id })
                        .await;
                    Err(TransportError::Connect(HostConnectError::Transport(
                        "Tailscale Serve WSS tunnel streaming requires RemoteHostSession tunnel frames"
                            .into(),
                    )))
                }
                _ => Err(TransportError::Connect(HostConnectError::Transport(
                    "unexpected OpenTunnel response".into(),
                ))),
            }
        })
    }
}

pub(crate) struct RemoteConnector {
    pub(crate) routes: Vec<RouteKind>,
    pub(crate) expected: Option<HostInstanceId>,
    pub(crate) timeout: u16,
    pub(crate) profile: PathBuf,
    pub(crate) ssh_master: Arc<Mutex<Option<Arc<SshControlMaster>>>>,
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
            let (r, w) =
                TailscaleWssTransport::connect(url, &cred.token, &TlsClientOptions::default())
                    .await?;
            Ok(WireTransportStream {
                reader: Box::new(r),
                writer: Box::new(w),
                route,
                guard: None,
            })
        }
        RouteKind::TailscaleSsh { target } | RouteKind::DirectSsh { target } => {
            let current_exe = std::env::current_exe().ok();
            let (notice_tx, mut notice_rx) = tokio::sync::mpsc::channel::<String>(8);
            let notice_host = c.expected.map_or(HostId::Local, HostId::Remote);
            tokio::spawn(async move {
                while let Some(msg) = notice_rx.recv().await {
                    emit_transport_notice(notice_host, msg);
                }
            });
            let askpass_handler = lock(&ASKPASS_HANDLER).clone();
            let (askpass, use_askpass) = if let Some(handler) = askpass_handler {
                (Some(AskpassBroker::bind(handler).await?), true)
            } else {
                (None, false)
            };
            let opts = ControlMasterOptions {
                connect_timeout_secs: c.timeout,
                use_askpass,
            };
            let master = Arc::new(
                SshControlMaster::connect(
                    target.clone(),
                    opts,
                    askpass,
                    current_exe.as_deref(),
                    Some(notice_tx),
                )
                .await?,
            );
            let bin = ensure_remote_binary(
                master.as_ref(),
                env!("CARGO_PKG_VERSION"),
                None,
                None,
                &mut |_| {},
            )
            .await?;
            let (stdout, stdin, guard) = master
                .spawn_stdio_proxy(&bin.remote_path, None)
                .await?
                .split();
            *lock(&c.ssh_master) = Some(Arc::clone(&master));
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
                    Err(
                        e @ TransportError::Connect(
                            HostConnectError::AuthFailed
                            | HostConnectError::AuthExpired
                            | HostConnectError::HostIdentityMismatch,
                        ),
                    ) => return Err(e),
                    Err(e) => last_err = Some(e),
                }
            }
            Err(last_err.unwrap_or(TransportError::Closed))
        })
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

pub(crate) fn map_rpc_err(err: HostRpcError) -> AppError {
    AppError::InvalidRequest(err.to_string())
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
