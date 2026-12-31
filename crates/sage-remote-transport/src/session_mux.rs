//! Multiplexed `RemoteHostSession` implementing `HostBackend`.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

use sage_core::perf_trace::ActionId;
use sage_core::sync::lock;
use sage_host_protocol::event::SequencedHostEvent;
use sage_host_protocol::frame::{CONNECTION_LOST, HostCapabilities, WireFrame};
use sage_host_protocol::id::{HostId, HostInstanceId, RemoteArch, RemoteOsKind, RemoteServerKind};
use sage_host_protocol::route::HostConnectionState;
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError};
use sage_host_runtime::backend::{HostBackend, HostBackendFuture, TerminalStreamEvent};
use tokio::sync::{broadcast, watch};

use crate::TransportError;
use crate::host_manager::HandshakeHostInfo;
use crate::lane_queue::LaneQueueStats;
use crate::session_driver::{activate_connection_channels, perform_handshake, run_session_loop};
use crate::session_reads::KeptAnswersStats;
use crate::session_replay::{ReconnectReplayStatus, ReplayStats};
use crate::session_rpc::execute_call;
use crate::session_tunnel::attach_loopback_tunnel;
use crate::session_tunnel_entry::FlowControlSnapshot;
use crate::session_wire::{MuxInner, TERMINAL_BROADCAST_CAP, TransportConnector};
use crate::socks_proxy::BoxedTunnelStream;
use crate::wire_metrics::WireMetricsSnapshot;

pub use crate::session_rpc::scope_action;
pub use crate::session_tunnel_entry::TUNNEL_CREDIT_WINDOW;
pub use crate::session_wire::{SessionConfig, SessionOptions};

/// What this session sent and received, before SSH packs it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionTraffic {
    pub sent_bytes: u64,
    pub received_bytes: u64,
}

pub struct RemoteHostSession {
    pub(crate) inner: Arc<MuxInner>,
    pub(crate) tokio_handle: tokio::runtime::Handle,
    driver_handle: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl RemoteHostSession {
    pub async fn connect_once(
        connector: Arc<dyn TransportConnector>,
        config: SessionConfig,
    ) -> Result<Arc<Self>, TransportError> {
        Self::connect_once_with_options(connector, config, SessionOptions::default()).await
    }

    pub async fn connect_once_with_options(
        connector: Arc<dyn TransportConnector>,
        config: SessionConfig,
        options: SessionOptions,
    ) -> Result<Arc<Self>, TransportError> {
        let stream = connector.connect().await?;
        let inner = MuxInner::new(
            config.expected_host_id,
            HostConnectionState::Authenticating,
            options,
        );
        let first_conn = perform_handshake(&inner, &config, stream).await?;
        let first_channels = activate_connection_channels(&inner, &first_conn);
        let session = Arc::new(Self {
            inner: Arc::clone(&inner),
            tokio_handle: tokio::runtime::Handle::current(),
            driver_handle: Mutex::new(None),
        });
        let task = tokio::spawn(run_session_loop(
            Arc::clone(&inner),
            connector,
            config,
            Some((first_conn, first_channels)),
        ));
        *session
            .driver_handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(task);
        Ok(session)
    }

    pub fn start_reconnecting(
        connector: Arc<dyn TransportConnector>,
        config: SessionConfig,
    ) -> Arc<Self> {
        Self::start_reconnecting_with_options(connector, config, SessionOptions::default())
    }

    pub fn start_reconnecting_with_options(
        connector: Arc<dyn TransportConnector>,
        config: SessionConfig,
        options: SessionOptions,
    ) -> Arc<Self> {
        let inner = MuxInner::new(
            config.expected_host_id,
            HostConnectionState::Disconnected,
            options,
        );
        let session = Arc::new(Self {
            inner: Arc::clone(&inner),
            tokio_handle: tokio::runtime::Handle::current(),
            driver_handle: Mutex::new(None),
        });
        let task = tokio::spawn(run_session_loop(
            Arc::clone(&inner),
            connector,
            config,
            None,
        ));
        *session
            .driver_handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(task);
        session
    }

    pub fn connection_state(&self) -> HostConnectionState {
        let mut state = self.inner.state.borrow().clone();
        if let HostConnectionState::Connected { rtt_ms, .. } = &mut state {
            *rtt_ms = lock(&self.inner.round_trip).map(|time| time.as_millis().max(1) as u32);
        }
        state
    }

    pub fn traffic(&self) -> SessionTraffic {
        SessionTraffic {
            sent_bytes: self.inner.sent_bytes.load(Ordering::Relaxed),
            received_bytes: self.inner.received_bytes.load(Ordering::Relaxed),
        }
    }

    pub fn watch_connection(&self) -> watch::Receiver<HostConnectionState> {
        self.inner.state.subscribe()
    }

    pub fn capabilities(&self) -> HostCapabilities {
        *self
            .inner
            .capabilities
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn host_name(&self) -> Option<String> {
        self.inner
            .daemon_host_name
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn os(&self) -> Option<RemoteOsKind> {
        lock(&self.inner.hello_meta).os
    }

    pub fn arch(&self) -> Option<RemoteArch> {
        lock(&self.inner.hello_meta).arch
    }

    pub fn host_version(&self) -> Option<String> {
        lock(&self.inner.hello_meta).host_version.clone()
    }

    pub fn remote_server_kind(&self) -> Option<RemoteServerKind> {
        lock(&self.inner.hello_meta).remote_server_kind
    }

    pub fn always_on(&self) -> bool {
        lock(&self.inner.hello_meta).always_on
    }

    pub fn daemon_pid(&self) -> Option<u32> {
        lock(&self.inner.hello_meta).daemon_pid
    }

    pub fn hello_rtt_ms(&self) -> Option<u64> {
        lock(&self.inner.hello_meta).hello_rtt_ms
    }

    /// Builds `HandshakeHostInfo` directly from the completed `HelloAck` without issuing a
    /// redundant post-Hello `HostStatus` RPC round-trip (`#1413`).
    pub fn handshake_host_info(
        &self,
        display_name: impl Into<String>,
        pending_key: Option<String>,
        expected_host_id: Option<HostInstanceId>,
    ) -> Option<HandshakeHostInfo> {
        let meta = lock(&self.inner.hello_meta).clone();
        let active_route = self.connection_state().active_route().cloned()?;
        Some(HandshakeHostInfo {
            pending_key,
            expected_host_id,
            ack_host_id: self.host_instance_id(),
            display_name: display_name.into(),
            active_route,
            os: meta.os?,
            arch: meta.arch?,
            always_on: meta.always_on,
        })
    }

    pub fn daemon_owned_by_us(&self) -> bool {
        self.inner.daemon_owned_by_us.load(Ordering::Acquire)
    }

    pub fn last_reconnect_status(&self) -> ReconnectReplayStatus {
        *self.inner.reconnect_status.borrow()
    }

    /// Returns `true` if GPUI needs a full resync after the latest connection, or `false`
    /// after a clean contiguous replay (`#1414`).
    pub fn needs_resync_after_connect(&self) -> bool {
        self.last_reconnect_status().needs_resync()
    }

    pub fn watch_reconnect_status(&self) -> watch::Receiver<ReconnectReplayStatus> {
        self.inner.reconnect_status.subscribe()
    }

    pub fn replay_stats(&self) -> ReplayStats {
        lock(&self.inner.replay).stats()
    }

    pub fn kept_answers_stats(&self) -> KeptAnswersStats {
        self.inner.kept_answers.stats()
    }

    pub fn lane_queue_stats(&self) -> LaneQueueStats {
        let senders = lock(&self.inner.senders);
        let Some(s) = senders.as_ref() else {
            return LaneQueueStats::default();
        };
        LaneQueueStats {
            control_queued_bytes: s.control_tx.queued_bytes(),
            reply_queued_bytes: s.reply_tx.queued_bytes(),
            data_queued_bytes: s.data_rpc_tx.queued_bytes(),
            tunnel_queued_bytes: s.tunnel_data_tx.queued_bytes(),
            outstanding_permits: s.control_tx.outstanding_permits()
                + s.reply_tx.outstanding_permits()
                + s.data_rpc_tx.outstanding_permits()
                + s.tunnel_data_tx.outstanding_permits(),
        }
    }

    pub fn wire_metrics_snapshot(&self) -> Option<WireMetricsSnapshot> {
        self.inner.wire_metrics.as_ref().map(|m| m.snapshot())
    }

    pub fn terminal_flow_stats(&self) -> FlowControlSnapshot {
        let active = lock(&self.inner.terminals).len();
        self.inner.terminal_flow.snapshot(0, active)
    }

    pub fn tunnel_flow_stats(&self) -> FlowControlSnapshot {
        let (queued, active) = {
            let map = lock(&self.inner.tunnels);
            let bytes = map.values().map(|e| e.buffered_bytes()).sum();
            (bytes, map.len())
        };
        self.inner.tunnel_flow.snapshot(queued, active)
    }

    pub fn check_connection(&self) {
        self.inner.check_now.notify_one();
        self.inner.reconnect_now.notify_waiters();
    }

    pub async fn call_with_action(
        &self,
        _client_id: &str,
        req: HostRequest,
        action_id: Option<ActionId>,
    ) -> Result<HostResponse, HostRpcError> {
        execute_call(&self.inner, &self.tokio_handle, req, action_id).await
    }

    pub async fn open_loopback_tunnel(
        &self,
        client_id: &str,
        target_port: u16,
    ) -> Result<BoxedTunnelStream, TransportError> {
        if target_port == 0 {
            return Err(TransportError::Connect(
                sage_host_protocol::route::HostConnectError::LoopbackRefused,
            ));
        }
        let req = HostRequest::OpenTunnel {
            target_host: "127.0.0.1".to_owned(),
            target_port,
        };
        let HostResponse::TunnelOpened { tunnel_id } = self
            .call(client_id, req)
            .await
            .map_err(TransportError::Rpc)?
        else {
            return Err(TransportError::Connect(
                sage_host_protocol::route::HostConnectError::Transport(
                    "unexpected OpenTunnel response".into(),
                ),
            ));
        };
        attach_loopback_tunnel(&self.inner, tunnel_id)
    }

    pub fn shutdown(&self) {
        self.inner.closed.store(true, Ordering::Release);
        self.inner.reconnect_now.notify_waiters();
        if let Some(h) = self
            .driver_handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            h.abort();
        }
        self.inner
            .disconnect_and_fail_in_flight(&HostRpcError::Disconnected {
                message: CONNECTION_LOST.into(),
            });
    }
}

impl Drop for RemoteHostSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl HostBackend for RemoteHostSession {
    fn host_id(&self) -> HostId {
        HostId::Remote(self.host_instance_id())
    }

    fn host_instance_id(&self) -> HostInstanceId {
        *self
            .inner
            .host_instance_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn subscribe(&self) -> broadcast::Receiver<SequencedHostEvent> {
        self.inner.events.subscribe()
    }

    fn call<'a>(
        &'a self,
        _client_id: &'a str,
        req: HostRequest,
    ) -> HostBackendFuture<'a, Result<HostResponse, HostRpcError>> {
        Box::pin(async move { execute_call(&self.inner, &self.tokio_handle, req, None).await })
    }

    fn disconnect_client<'a>(&'a self, _client_id: &'a str) -> HostBackendFuture<'a, ()> {
        Box::pin(async move {
            self.shutdown();
        })
    }

    fn subscribe_terminal(&self, handle: u64) -> Option<broadcast::Receiver<TerminalStreamEvent>> {
        let mut map = self
            .inner
            .terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let tx = map
            .entry(handle)
            .or_insert_with(|| broadcast::channel(TERMINAL_BROADCAST_CAP).0);
        Some(tx.subscribe())
    }

    fn add_terminal_credit(&self, handle: u64, add_bytes: u32) -> Result<(), HostRpcError> {
        if add_bytes == 0 {
            return Ok(());
        }
        let tx = self
            .inner
            .senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|s| s.control_tx.clone())
            .ok_or_else(|| HostRpcError::Disconnected {
                message: "remote host not connected".into(),
            })?;
        tx.try_send(WireFrame::TerminalCredit { handle, add_bytes })
            .map_err(|_| HostRpcError::HostBusy {
                message: "control queue full".into(),
            })?;
        self.inner.terminal_flow.record_credit_sent(add_bytes);
        Ok(())
    }
}
