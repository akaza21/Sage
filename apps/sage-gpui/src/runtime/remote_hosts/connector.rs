//! `RemoteConnector`, `SshTunnelDialer`, and helper-cached route dialing (`#1413`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::{HostId, HostInstanceId, RemoteArch, RemoteOsKind};
use sage_host_protocol::route::{BootstrapStage, HostConnectError, RouteKind};
use sage_remote_transport::TransportError;
use sage_remote_transport::bootstrap::{
    CachedBootstrapTarget, ensure_remote_binary_cached_measured,
};
use sage_remote_transport::helper_cache::global_helper_cache;
use sage_remote_transport::host_manager::ConnectPhaseTimings;
use sage_remote_transport::route_manager::RouteSelector;
use sage_remote_transport::session_mux::RemoteHostSession;
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_remote_transport::socks_proxy::{BoxedTunnelStream, LoopbackTunnelDialer};
use sage_remote_transport::ssh_argv::ControlMasterOptions;
use sage_remote_transport::ssh_transport::SshControlMaster;
use sage_remote_transport::tailscale_discovery::probe_tailscale_peers;
use sage_remote_transport::tailscale_transport::{
    CredentialStore, TailscaleWssTransport, TlsClientOptions, cred_store_dir,
};
use tokio::sync::broadcast;

use super::local_helper::{find_local_helper, hint_local_helper_sha256};
use super::sign_in::SignInDesk;
use super::transport::lock;
use crate::runtime::RuntimeEvent;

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

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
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
    pub(crate) may_ask_person: Arc<AtomicBool>,
    pub(crate) on_stage: Arc<dyn Fn(BootstrapStage) + Send + Sync>,
    pub(crate) last_route: Mutex<Option<RouteKind>>,
    pub(crate) known_target: Mutex<Option<(RemoteOsKind, RemoteArch)>>,
    pub(crate) phase_timings: Mutex<ConnectPhaseTimings>,
}

impl RemoteConnector {
    pub(crate) fn invalidate_helper_cache_on_error(&self, err: &TransportError) {
        if let Some(route) = lock(&self.last_route).clone() {
            global_helper_cache().invalidate_on_error(
                &ssh_route_cache_key(&route),
                self.expected,
                err,
            );
        } else {
            for route in &self.routes {
                global_helper_cache().invalidate_on_error(
                    &ssh_route_cache_key(route),
                    self.expected,
                    err,
                );
            }
        }
    }
}

pub(crate) fn ssh_route_cache_key(route: &RouteKind) -> String {
    match route {
        RouteKind::TailscaleServeWss { url } => format!("wss:{url}"),
        RouteKind::TailscaleSsh { target } => format!(
            "tssh:{}@{}:{}",
            target.user.as_deref().unwrap_or(""),
            target.host,
            target.port.unwrap_or(22)
        ),
        RouteKind::DirectSsh { target } => format!(
            "ssh:{}@{}:{}",
            target.user.as_deref().unwrap_or(""),
            target.host,
            target.port.unwrap_or(22)
        ),
    }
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
            let (reader, writer) = if let Some(expected_tailnet) = pinned {
                let disc_started = Instant::now();
                let status = probe_tailscale_peers().await;
                {
                    let mut t = lock(&c.phase_timings);
                    t.discovery_ms = t.discovery_ms.saturating_add(elapsed_ms(disc_started));
                }
                let status = status?;
                let auth_started = Instant::now();
                let res = TailscaleWssTransport::connect_with_verified_status(
                    url,
                    &cred.token,
                    &status,
                    Some(expected_tailnet),
                    &TlsClientOptions::default(),
                )
                .await;
                {
                    let mut t = lock(&c.phase_timings);
                    t.auth_ms = t.auth_ms.saturating_add(elapsed_ms(auth_started));
                }
                res?
            } else {
                let auth_started = Instant::now();
                let res = TailscaleWssTransport::connect_pinned(
                    url,
                    &cred.token,
                    None,
                    &TlsClientOptions::default(),
                )
                .await;
                {
                    let mut t = lock(&c.phase_timings);
                    t.auth_ms = t.auth_ms.saturating_add(elapsed_ms(auth_started));
                }
                res?
            };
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
            let auth_started = Instant::now();
            let master_res = SshControlMaster::connect(
                target.clone(),
                opts,
                prompts.clone(),
                current_exe.as_deref(),
                may_ask.then_some(notice_tx),
            )
            .await;
            {
                let mut t = lock(&c.phase_timings);
                t.auth_ms = t.auth_ms.saturating_add(elapsed_ms(auth_started));
                t.subprocess_count = t.subprocess_count.saturating_add(1);
            }
            let master = Arc::new(master_res?);
            let route_key = ssh_route_cache_key(&route);
            let profile_dir = c.profile.clone();
            let exe_ref = current_exe.clone();
            let known_target = *lock(&c.known_target);
            let local_sha_hint = hint_local_helper_sha256(
                &profile_dir,
                exe_ref.as_deref(),
                known_target,
                global_helper_cache(),
            );
            let (bin, report) = ensure_remote_binary_cached_measured(
                master.as_ref(),
                CachedBootstrapTarget {
                    version: env!("CARGO_PKG_VERSION"),
                    route_key: &route_key,
                    expected_host_id: c.expected,
                    local_sha256_hint: local_sha_hint.as_deref(),
                    checksum: None,
                },
                global_helper_cache(),
                move |os, arch| find_local_helper(&profile_dir, exe_ref.as_deref(), os, arch),
                &mut |stage| {
                    if signs_in {
                        (c.on_stage)(stage);
                    }
                },
            )
            .await?;
            *lock(&c.known_target) = Some((bin.os, bin.arch));
            {
                let mut t = lock(&c.phase_timings);
                t.helper_check_ms = t.helper_check_ms.saturating_add(report.helper_check_ms);
                t.helper_transfer_ms = t
                    .helper_transfer_ms
                    .saturating_add(report.helper_transfer_ms);
                t.subprocess_count = t.subprocess_count.saturating_add(report.subprocess_count);
                t.reused_cached_helper = report.reused_cached_helper;
            }
            let proxy_started = Instant::now();
            let proxy = master
                .spawn_stdio_proxy(&bin.remote_path, None, c.idle_exit_secs)
                .await;
            {
                let mut t = lock(&c.phase_timings);
                t.proxy_startup_ms = t.proxy_startup_ms.saturating_add(elapsed_ms(proxy_started));
                t.subprocess_count = t.subprocess_count.saturating_add(1);
            }
            let (stdout, stdin, guard) = match proxy {
                Ok(p) => p.split(),
                Err(err) => {
                    global_helper_cache().invalidate_on_error(&route_key, c.expected, &err);
                    return Err(err);
                }
            };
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
