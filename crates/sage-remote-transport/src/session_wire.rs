//! Transport-agnostic async frame reader/writer and `PingCohort` coordination.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::{HostEvent, SequencedHostEvent};
use sage_host_protocol::frame::{HostCapabilities, IDLE_PING_INTERVAL_MS, WireFrame};
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{HostConnectionState, RouteKind};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError};
use sage_host_runtime::backend::TerminalStreamEvent;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, broadcast, mpsc, oneshot};
use uuid::Uuid;

pub(crate) const EVENT_BROADCAST_CAP: usize = 512;
pub(crate) const TERMINAL_BROADCAST_CAP: usize = 256;

pub struct SessionConfig {
    pub client_id: String,
    pub client_version: String,
    pub expected_host_id: Option<HostInstanceId>,
    pub auth_proof: Option<String>,
    pub ping_cohort: Option<Arc<PingCohort>>,
}

pub(crate) struct ActiveSenders {
    pub(crate) control_tx: mpsc::Sender<WireFrame>,
    pub(crate) reply_tx: mpsc::Sender<WireFrame>,
    pub(crate) data_tx: mpsc::Sender<WireFrame>,
}

pub(crate) struct MuxInner {
    pub(crate) host_instance_id: Mutex<HostInstanceId>,
    pub(crate) expected_host_id: Option<HostInstanceId>,
    pub(crate) state: Mutex<HostConnectionState>,
    pub(crate) capabilities: Mutex<HostCapabilities>,
    pub(crate) daemon_owned_by_us: AtomicBool,
    pub(crate) next_req_id: AtomicU64,
    pub(crate) in_flight: Mutex<HashMap<u64, oneshot::Sender<Result<HostResponse, HostRpcError>>>>,
    pub(crate) senders: Mutex<Option<ActiveSenders>>,
    pub(crate) events: broadcast::Sender<SequencedHostEvent>,
    pub(crate) terminals: Mutex<HashMap<u64, broadcast::Sender<TerminalStreamEvent>>>,
    pub(crate) last_event_log_id: Mutex<Option<Uuid>>,
    pub(crate) last_event_seq: AtomicU64,
    pub(crate) wake_notify: Notify,
    pub(crate) reconnect_now: Notify,
    pub(crate) closed: AtomicBool,
}

impl MuxInner {
    pub(crate) fn new(
        expected_host_id: Option<HostInstanceId>,
        initial_state: HostConnectionState,
    ) -> Arc<Self> {
        Arc::new(Self {
            host_instance_id: Mutex::new(expected_host_id.unwrap_or_default()),
            expected_host_id,
            state: Mutex::new(initial_state),
            capabilities: Mutex::new(HostCapabilities::default()),
            daemon_owned_by_us: AtomicBool::new(false),
            next_req_id: AtomicU64::new(1),
            in_flight: Mutex::new(HashMap::new()),
            senders: Mutex::new(None),
            events: broadcast::channel(EVENT_BROADCAST_CAP).0,
            terminals: Mutex::new(HashMap::new()),
            last_event_log_id: Mutex::new(None),
            last_event_seq: AtomicU64::new(0),
            wake_notify: Notify::new(),
            reconnect_now: Notify::new(),
            closed: AtomicBool::new(false),
        })
    }

    pub(crate) fn fail_all_in_flight(&self, err: &HostRpcError) {
        let drained: Vec<_> = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, tx)| tx)
            .collect();
        for tx in drained {
            let _ = tx.send(Err(err.clone()));
        }
    }

    pub(crate) fn emit_event(&self, event_log_id: Uuid, seq: u64, event: HostEvent) {
        let _ = self.events.send(SequencedHostEvent {
            event_log_id,
            seq,
            event,
        });
    }
}

use crate::TransportError;
use crate::ssh_transport::{read_ssh_wire_frame, write_ssh_wire_frame};
use crate::tailscale_transport::{TailscaleWssReader, TailscaleWssWriter};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait FrameReader: Send {
    fn read_frame<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
    ) -> BoxFuture<'a, Result<Option<WireFrame>, TransportError>>;
}

pub trait FrameWriter: Send {
    fn write_frame<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<(), TransportError>>;
}

pub struct LengthPrefixedReader<R>(pub R);
pub struct LengthPrefixedWriter<W>(pub W);

impl<R: AsyncRead + Unpin + Send> FrameReader for LengthPrefixedReader<R> {
    fn read_frame<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
    ) -> BoxFuture<'a, Result<Option<WireFrame>, TransportError>> {
        Box::pin(read_ssh_wire_frame(&mut self.0, assembler))
    }
}

impl<W: AsyncWrite + Unpin + Send> FrameWriter for LengthPrefixedWriter<W> {
    fn write_frame<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<(), TransportError>> {
        Box::pin(write_ssh_wire_frame(&mut self.0, frame, allow_48k_parts))
    }
}

impl FrameReader for TailscaleWssReader {
    fn read_frame<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
    ) -> BoxFuture<'a, Result<Option<WireFrame>, TransportError>> {
        Box::pin(TailscaleWssReader::read_frame(self, assembler))
    }
}

impl FrameWriter for TailscaleWssWriter {
    fn write_frame<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<(), TransportError>> {
        Box::pin(TailscaleWssWriter::write_frame(
            self,
            frame,
            allow_48k_parts,
        ))
    }
}

pub struct WireTransportStream {
    pub reader: Box<dyn FrameReader>,
    pub writer: Box<dyn FrameWriter>,
    pub route: RouteKind,
    pub guard: Option<Box<dyn Send + Sync>>,
}

pub trait TransportConnector: Send + Sync {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>>;
}

/// Coalesces idle heartbeat wake windows across multiple open host sessions.
#[derive(Debug)]
pub struct PingCohort {
    interval: Duration,
    last_window: Mutex<Instant>,
    nonce: AtomicU64,
}

impl Default for PingCohort {
    fn default() -> Self {
        Self::new(Duration::from_millis(IDLE_PING_INTERVAL_MS))
    }
}

impl PingCohort {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last_window: Mutex::new(Instant::now() - interval),
            nonce: AtomicU64::new(1),
        }
    }

    pub fn should_ping(&self, now: Instant) -> Option<u64> {
        let mut last = self
            .last_window
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if now.duration_since(*last) >= self.interval {
            *last = now;
            Some(self.nonce.fetch_add(1, Ordering::Relaxed))
        } else {
            None
        }
    }

    pub fn next_nonce(&self) -> u64 {
        self.nonce.fetch_add(1, Ordering::Relaxed)
    }
}

pub(crate) fn lane_for_request(req: &HostRequest) -> sage_host_protocol::frame::RpcLane {
    use sage_host_protocol::frame::RpcLane;
    match req {
        HostRequest::ResyncSnapshot { .. }
        | HostRequest::SteerTurn { .. }
        | HostRequest::CancelTurn { .. }
        | HostRequest::ResolvePermission { .. }
        | HostRequest::ResolveBrowserPermission { .. }
        | HostRequest::BrowserMcpReply { .. }
        | HostRequest::BrowserTabSync { .. }
        | HostRequest::SetShownChats { .. }
        | HostRequest::HostStatus
        | HostRequest::GracefulStop { .. } => RpcLane::Control,
        HostRequest::Bootstrap
        | HostRequest::LoadChatPage { .. }
        | HostRequest::CreateProject { .. }
        | HostRequest::SwitchProject { .. }
        | HostRequest::AddProjectRoot { .. }
        | HostRequest::CreateChat { .. }
        | HostRequest::MoveChat { .. }
        | HostRequest::ArchiveChat { .. }
        | HostRequest::RestoreChat { .. }
        | HostRequest::DeleteChat { .. }
        | HostRequest::SendPrompt { .. }
        | HostRequest::ForkChat { .. }
        | HostRequest::RewindChat { .. }
        | HostRequest::ListOpenRequests
        | HostRequest::ListDelegatedSubthreads { .. }
        | HostRequest::ApproveSubthread { .. }
        | HostRequest::DeclineSubthread { .. }
        | HostRequest::CancelSubthread { .. }
        | HostRequest::TerminalOp(_) => RpcLane::Reply,
        HostRequest::ArtifactOp(_)
        | HostRequest::DiscoverHarnesses { .. }
        | HostRequest::ListModels { .. }
        | HostRequest::SlashCatalog { .. }
        | HostRequest::ProbeQuota { .. }
        | HostRequest::WorkspaceOp(_)
        | HostRequest::GitOp(_)
        | HostRequest::ListDevPorts
        | HostRequest::OpenTunnel { .. }
        | HostRequest::CloseTunnel { .. }
        | HostRequest::StagePromptAttachment { .. } => RpcLane::Data,
    }
}

pub(crate) fn jittered_backoff(attempt: u32, seed: u64) -> Duration {
    let shift = attempt.min(9);
    let base_secs = (1_u64 << shift).clamp(1, 300);
    let base_ms = base_secs * 1000;
    let jitter_span = base_ms / 5;
    let offset = (seed % (jitter_span * 2 + 1)) as i64 - jitter_span as i64;
    let final_ms = (base_ms as i64 + offset).clamp(1000, 300_000) as u64;
    Duration::from_millis(final_ms)
}

pub(crate) fn shared_default_cohort() -> Arc<PingCohort> {
    Arc::new(PingCohort::default())
}
