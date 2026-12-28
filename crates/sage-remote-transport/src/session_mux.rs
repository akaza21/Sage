//! Multiplexed `RemoteHostSession` implementing `HostBackend`.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sage_core::sync::lock;
use sage_host_protocol::event::SequencedHostEvent;
use sage_host_protocol::frame::{
    CONNECTION_LOST, HostCapabilities, MAX_IN_FLIGHT_RPCS, RpcLane, WireFrame,
};
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::HostConnectionState;
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError};
use sage_host_runtime::backend::{HostBackend, HostBackendFuture, TerminalStreamEvent};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::TransportError;
use crate::session_driver::{activate_connection_channels, perform_handshake, run_session_loop};
use crate::session_reads::full_answer;
use crate::session_tunnel::attach_loopback_tunnel;
use crate::session_wire::{MuxInner, TERMINAL_BROADCAST_CAP, TransportConnector, lane_for_request};
use crate::socks_proxy::BoxedTunnelStream;

pub use crate::session_reattach::OpenTerminals;
pub use crate::session_tunnel_entry::TUNNEL_CREDIT_WINDOW;
pub use crate::session_wire::SessionConfig;

const CONTROL_RPC_DEADLINE: Duration = Duration::from_secs(30);
const REPLY_RPC_DEADLINE: Duration = Duration::from_secs(30);
const DATA_RPC_DEADLINE: Duration = Duration::from_secs(60);
const LONG_RPC_DEADLINE: Duration = Duration::from_secs(600);

fn rpc_deadline(lane: RpcLane, req: &HostRequest) -> Duration {
    use sage_host_protocol::rpc::{GitOpRequest, SessionOpRequest};
    if matches!(
        req,
        HostRequest::GitOp(
            GitOpRequest::Clone { .. }
                | GitOpRequest::Fetch { .. }
                | GitOpRequest::Pull { .. }
                | GitOpRequest::Push { .. }
                | GitOpRequest::Sync { .. }
                | GitOpRequest::Commit { .. }
        ) | HostRequest::SessionOp(
            SessionOpRequest::StartHarnessSignIn { .. }
                | SessionOpRequest::StartHarnessLogin { .. }
                | SessionOpRequest::FinishHarnessLogin { .. },
        ) | HostRequest::RemoveProject { .. }
    ) {
        return LONG_RPC_DEADLINE;
    }
    if let HostRequest::GitOp(GitOpRequest::Repository { action, .. }) = req
        && action.changes_repository()
    {
        return LONG_RPC_DEADLINE;
    }
    match lane {
        RpcLane::Control => CONTROL_RPC_DEADLINE,
        RpcLane::Reply => REPLY_RPC_DEADLINE,
        RpcLane::Data => DATA_RPC_DEADLINE,
    }
}

struct InFlightGuard {
    inner: Arc<MuxInner>,
    req_id: u64,
    control_tx: mpsc::Sender<WireFrame>,
    sent: bool,
    armed: bool,
}

impl InFlightGuard {
    fn mark_sent(&mut self) {
        self.sent = true;
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.armed {
            self.inner
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&self.req_id);
            if self.sent {
                let _ = self.control_tx.try_send(WireFrame::RpcCancel {
                    req_id: self.req_id,
                });
            }
        }
    }
}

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
        let stream = connector.connect().await?;
        let inner = MuxInner::new(config.expected_host_id, HostConnectionState::Authenticating);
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
        let inner = MuxInner::new(config.expected_host_id, HostConnectionState::Disconnected);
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

    pub fn daemon_owned_by_us(&self) -> bool {
        self.inner.daemon_owned_by_us.load(Ordering::Acquire)
    }

    pub fn check_connection(&self) {
        self.inner.check_now.notify_one();
        self.inner.reconnect_now.notify_waiters();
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

    async fn request(&self, req: HostRequest) -> Result<HostResponse, HostRpcError> {
        if let HostRequest::SetMaxAccessMode { max_access_mode } = &req {
            *lock(&self.inner.access_limit) = max_access_mode.is_some().then(|| req.clone());
        }
        let senders = self
            .inner
            .senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|s| {
                (
                    s.conn_gen,
                    s.control_tx.clone(),
                    s.reply_tx.clone(),
                    s.data_tx.clone(),
                )
            });
        let Some((conn_gen, control_tx, reply_tx, data_tx)) = senders else {
            return Err(HostRpcError::Disconnected {
                message: "remote host not connected".into(),
            });
        };
        let req_id = self.inner.next_req_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self
                .inner
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if map.len() >= MAX_IN_FLIGHT_RPCS {
                return Err(HostRpcError::HostBusy {
                    message: format!("max {MAX_IN_FLIGHT_RPCS} in-flight RPCs exceeded"),
                });
            }
            map.insert(req_id, tx);
        }
        let mut guard = InFlightGuard {
            inner: Arc::clone(&self.inner),
            req_id,
            control_tx: control_tx.clone(),
            sent: false,
            armed: true,
        };
        if self.inner.connection_gen.load(Ordering::SeqCst) != conn_gen {
            return Err(HostRpcError::Disconnected {
                message: "remote host disconnected during RPC registration".into(),
            });
        }
        let lane = lane_for_request(&req);
        let deadline = rpc_deadline(lane, &req);
        let frame = WireFrame::RpcRequest {
            req_id,
            lane,
            payload: req,
        };
        let target = match lane {
            RpcLane::Control => &control_tx,
            RpcLane::Reply => &reply_tx,
            RpcLane::Data => &data_tx,
        };
        if target.send(frame).await.is_err() {
            return Err(HostRpcError::Disconnected {
                message: "transport outbound queue closed".into(),
            });
        }
        guard.mark_sent();
        self.inner.request_sent.notify_one();
        let wait_res = if tokio::runtime::Handle::try_current().is_ok() {
            tokio::time::timeout(deadline, rx).await
        } else {
            match self
                .tokio_handle
                .spawn(async move { tokio::time::timeout(deadline, rx).await })
                .await
            {
                Ok(res) => res,
                Err(_) => {
                    return Err(HostRpcError::Disconnected {
                        message: "RPC timeout task aborted".into(),
                    });
                }
            }
        };
        match wait_res {
            Ok(Ok(res)) => {
                guard.disarm();
                res
            }
            Ok(Err(_)) => Err(HostRpcError::Disconnected {
                message: "RPC response channel dropped".into(),
            }),
            Err(_) => Err(HostRpcError::Timeout {
                message: format!("RPC {req_id} timed out after {}s", deadline.as_secs()),
            }),
        }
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
        Box::pin(async move {
            if !req.is_repeated_read() {
                return self.request(req).await;
            }
            let last = self.inner.kept_answers.of(&req);
            let mut last = last.lock().await;
            let changes = HostRequest::ReadChanges {
                since: last.as_ref().map(|(version, _)| *version),
                read: Box::new(req),
            };
            match self.request(changes).await? {
                HostResponse::ChangedSince(read) => full_answer(&mut last, read),
                other => Ok(other),
            }
        })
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
            })
    }
}
