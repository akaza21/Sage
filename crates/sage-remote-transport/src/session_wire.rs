//! Transport-agnostic async frame reader/writer, `SessionConfig`/`SessionOptions`, and `MuxInner`.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sage_core::perf_trace::ActionId;
use sage_core::sync::lock;
use sage_host_protocol::codec::{FramePartAssembler, WireFrameBytes};
use sage_host_protocol::event::{HostEvent, SequencedHostEvent};
use sage_host_protocol::frame::{HostCapabilities, WireFrame};
use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind, RemoteServerKind};
use sage_host_protocol::route::{HostConnectionState, RouteKind};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError};
use sage_host_protocol::wire_turbo::WireCodecConfig;
use sage_host_runtime::backend::TerminalStreamEvent;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, broadcast, oneshot, watch};
use tokio::time::Instant;
use uuid::Uuid;

use crate::TransportError;
use crate::heartbeat::UNANSWERED_PROBE;
use crate::lane_queue::{LaneQueueCaps, LaneSender};
use crate::session_reads::{DEFAULT_KEPT_ANSWERS_MAX_BYTES, InFlightReads, KeptAnswers};
use crate::session_replay::{ReconnectReplayStatus, ReplayTracker};
use crate::session_tunnel_entry::{FlowControlCounters, TunnelEntry};
use crate::sign_in::SignInPrompts;
use crate::ssh_wire::{read_ssh_wire_frame, write_ssh_wire_frame};
pub use crate::ssh_wire::{
    read_ssh_wire_frame_configured, read_ssh_wire_frame_measured, write_ssh_wire_frame_configured,
    write_ssh_wire_frame_measured,
};
use crate::wire_metrics::WireMetricsRecorder;

pub(crate) const EVENT_BROADCAST_CAP: usize = 512;
pub(crate) const TERMINAL_BROADCAST_CAP: usize = 256;

pub struct SessionConfig {
    pub client_id: String,
    pub client_version: String,
    pub expected_host_id: Option<HostInstanceId>,
    pub auth_proof: Option<String>,
}

/// Additive tuning & telemetry options for `RemoteHostSession` (`#1384`, `#1409`, `#1411`).
#[derive(Clone)]
pub struct SessionOptions {
    pub wire_metrics: Option<Arc<WireMetricsRecorder>>,
    pub kept_answers_max_bytes: usize,
    pub lane_queue_caps: LaneQueueCaps,
    pub rpc_deadline_override: Option<Duration>,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            wire_metrics: None,
            kept_answers_max_bytes: DEFAULT_KEPT_ANSWERS_MAX_BYTES,
            lane_queue_caps: LaneQueueCaps::default(),
            rpc_deadline_override: None,
        }
    }
}

impl SessionOptions {
    pub fn with_wire_metrics(mut self, metrics: Arc<WireMetricsRecorder>) -> Self {
        self.wire_metrics = Some(metrics);
        self
    }

    pub fn with_kept_answers_max_bytes(mut self, max_bytes: usize) -> Self {
        self.kept_answers_max_bytes = max_bytes;
        self
    }

    pub fn with_lane_queue_caps(mut self, caps: LaneQueueCaps) -> Self {
        self.lane_queue_caps = caps;
        self
    }

    pub fn with_rpc_deadline_override(mut self, deadline: Duration) -> Self {
        self.rpc_deadline_override = Some(deadline);
        self
    }
}

pub(crate) struct ActiveSenders {
    pub(crate) conn_gen: u64,
    pub(crate) control_tx: LaneSender,
    pub(crate) reply_tx: LaneSender,
    pub(crate) data_rpc_tx: LaneSender,
    pub(crate) tunnel_data_tx: LaneSender,
}

pub(crate) struct InFlightEntry {
    pub(crate) tx: oneshot::Sender<Result<HostResponse, HostRpcError>>,
    pub(crate) method: &'static str,
    pub(crate) action_id: Option<ActionId>,
    pub(crate) started_at: Instant,
    pub(crate) enqueued_at: Option<Instant>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct HelloHostMeta {
    pub(crate) os: Option<RemoteOsKind>,
    pub(crate) arch: Option<RemoteArch>,
    pub(crate) host_version: Option<String>,
    pub(crate) remote_server_kind: Option<RemoteServerKind>,
    pub(crate) always_on: bool,
    pub(crate) daemon_pid: Option<u32>,
    pub(crate) hello_rtt_ms: Option<u64>,
}

pub(crate) struct MuxInner {
    pub(crate) host_instance_id: Mutex<HostInstanceId>,
    pub(crate) daemon_host_name: Mutex<Option<String>>,
    pub(crate) hello_meta: Mutex<HelloHostMeta>,
    pub(crate) pinned_host_id: Mutex<Option<HostInstanceId>>,
    pub(crate) state: watch::Sender<HostConnectionState>,
    pub(crate) reconnect_status: watch::Sender<ReconnectReplayStatus>,
    pub(crate) capabilities: Mutex<HostCapabilities>,
    pub(crate) daemon_owned_by_us: AtomicBool,
    pub(crate) next_req_id: AtomicU64,
    pub(crate) connection_gen: AtomicU64,
    pub(crate) view_gen: AtomicU64,
    pub(crate) in_flight: Mutex<HashMap<u64, InFlightEntry>>,
    pub(crate) senders: Mutex<Option<ActiveSenders>>,
    pub(crate) events: broadcast::Sender<SequencedHostEvent>,
    pub(crate) terminals: Mutex<HashMap<u64, broadcast::Sender<TerminalStreamEvent>>>,
    pub(crate) terminal_seqs: Mutex<HashMap<u64, u64>>,
    pub(crate) terminal_write_seqs: Mutex<HashMap<u64, u64>>,
    pub(crate) tunnels: Mutex<HashMap<u64, Arc<TunnelEntry>>>,
    pub(crate) replay: Mutex<ReplayTracker>,
    pub(crate) check_now: Notify,
    pub(crate) request_sent: Notify,
    pub(crate) round_trip: Mutex<Option<Duration>>,
    pub(crate) kept_answers: KeptAnswers,
    pub(crate) in_flight_reads: InFlightReads,
    pub(crate) reconnect_now: Notify,
    pub(crate) sent_bytes: AtomicU64,
    pub(crate) received_bytes: AtomicU64,
    pub(crate) closed: AtomicBool,
    pub(crate) access_limit: Mutex<Option<HostRequest>>,
    pub(crate) options: SessionOptions,
    pub(crate) wire_metrics: Option<Arc<WireMetricsRecorder>>,
    pub(crate) terminal_flow: Arc<FlowControlCounters>,
    pub(crate) tunnel_flow: Arc<FlowControlCounters>,
}

impl MuxInner {
    /// A request waits or a preview is open, so the connection must not change now.
    pub(crate) fn is_in_use(&self) -> bool {
        !lock(&self.in_flight).is_empty() || !lock(&self.tunnels).is_empty()
    }

    pub(crate) async fn until_unused(&self) {
        while self.is_in_use() {
            tokio::time::sleep(UNANSWERED_PROBE).await;
        }
    }

    pub(crate) fn new(
        expected_host_id: Option<HostInstanceId>,
        initial_state: HostConnectionState,
        options: SessionOptions,
    ) -> Arc<Self> {
        let kept_answers = KeptAnswers::with_caps(
            sage_host_protocol::rpc::MAX_KEPT_READS,
            options.kept_answers_max_bytes,
        );
        let wire_metrics = options.wire_metrics.clone();
        Arc::new(Self {
            host_instance_id: Mutex::new(expected_host_id.unwrap_or_default()),
            daemon_host_name: Mutex::new(None),
            hello_meta: Mutex::new(HelloHostMeta::default()),
            pinned_host_id: Mutex::new(expected_host_id),
            state: watch::Sender::new(initial_state),
            reconnect_status: watch::Sender::new(ReconnectReplayStatus::Initial),
            capabilities: Mutex::new(HostCapabilities::default()),
            daemon_owned_by_us: AtomicBool::new(false),
            next_req_id: AtomicU64::new(1),
            connection_gen: AtomicU64::new(0),
            view_gen: AtomicU64::new(1),
            in_flight: Mutex::new(HashMap::new()),
            senders: Mutex::new(None),
            events: broadcast::channel(EVENT_BROADCAST_CAP).0,
            terminals: Mutex::new(HashMap::new()),
            terminal_seqs: Mutex::new(HashMap::new()),
            terminal_write_seqs: Mutex::new(HashMap::new()),
            tunnels: Mutex::new(HashMap::new()),
            replay: Mutex::new(ReplayTracker::new()),
            check_now: Notify::new(),
            request_sent: Notify::new(),
            round_trip: Mutex::new(None),
            kept_answers,
            in_flight_reads: InFlightReads::default(),
            reconnect_now: Notify::new(),
            sent_bytes: AtomicU64::new(0),
            received_bytes: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            access_limit: Mutex::new(None),
            options,
            wire_metrics,
            terminal_flow: Arc::new(FlowControlCounters::default()),
            tunnel_flow: Arc::new(FlowControlCounters::default()),
        })
    }

    pub(crate) fn bump_view_gen(&self) {
        self.view_gen.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn disconnect_and_fail_in_flight(&self, err: &HostRpcError) {
        {
            let mut senders = self.senders.lock().unwrap_or_else(PoisonError::into_inner);
            *senders = None;
            self.connection_gen.fetch_add(1, Ordering::SeqCst);
            self.bump_view_gen();
        }
        self.fail_all_in_flight(err);
        self.in_flight_reads.cancel_all();
        self.kept_answers.clear();
        let drained: Vec<_> = self
            .tunnels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, e)| e)
            .collect();
        for entry in drained {
            entry.close_signal();
        }
    }

    pub(crate) fn fail_all_in_flight(&self, err: &HostRpcError) {
        let drained: Vec<_> = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, entry)| entry.tx)
            .collect();
        for tx in drained {
            let _ = tx.send(Err(err.clone()));
        }
    }

    pub(crate) fn emit_sequenced(&self, event: SequencedHostEvent) {
        let _ = self.events.send(event);
    }

    pub(crate) fn emit_event(&self, event_log_id: Uuid, seq: u64, event: HostEvent) {
        self.emit_sequenced(SequencedHostEvent {
            event_log_id,
            seq,
            event,
        });
    }
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait FrameReader: Send {
    fn read_frame<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
    ) -> BoxFuture<'a, Result<Option<WireFrame>, TransportError>>;

    fn read_frame_measured<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
    ) -> BoxFuture<'a, Result<Option<(WireFrame, WireFrameBytes)>, TransportError>> {
        Box::pin(async move {
            let frame = self.read_frame(assembler).await?;
            let stats = assembler.take_received_stats();
            Ok(frame.map(|f| (f, stats)))
        })
    }

    fn read_frame_configured<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
        _cfg: WireCodecConfig,
    ) -> BoxFuture<'a, Result<Option<(WireFrame, WireFrameBytes)>, TransportError>> {
        self.read_frame_measured(assembler)
    }
}

pub trait FrameWriter: Send {
    fn write_frame<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<usize, TransportError>>;

    fn write_frame_measured<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<WireFrameBytes, TransportError>> {
        Box::pin(async move {
            let sent = self.write_frame(frame, allow_48k_parts).await?;
            Ok(WireFrameBytes {
                logical: sent as u64,
                framed: sent as u64,
                parts: 1,
            })
        })
    }

    fn write_frame_configured<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        cfg: WireCodecConfig,
    ) -> BoxFuture<'a, Result<WireFrameBytes, TransportError>> {
        self.write_frame_measured(frame, cfg.allow_48k_parts)
    }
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

    fn read_frame_measured<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
    ) -> BoxFuture<'a, Result<Option<(WireFrame, WireFrameBytes)>, TransportError>> {
        Box::pin(read_ssh_wire_frame_measured(&mut self.0, assembler))
    }

    fn read_frame_configured<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
        cfg: WireCodecConfig,
    ) -> BoxFuture<'a, Result<Option<(WireFrame, WireFrameBytes)>, TransportError>> {
        Box::pin(read_ssh_wire_frame_configured(&mut self.0, assembler, cfg))
    }
}

impl<W: AsyncWrite + Unpin + Send> FrameWriter for LengthPrefixedWriter<W> {
    fn write_frame<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<usize, TransportError>> {
        Box::pin(write_ssh_wire_frame(&mut self.0, frame, allow_48k_parts))
    }

    fn write_frame_measured<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<WireFrameBytes, TransportError>> {
        Box::pin(write_ssh_wire_frame_measured(
            &mut self.0,
            frame,
            allow_48k_parts,
        ))
    }

    fn write_frame_configured<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        cfg: WireCodecConfig,
    ) -> BoxFuture<'a, Result<WireFrameBytes, TransportError>> {
        Box::pin(write_ssh_wire_frame_configured(&mut self.0, frame, cfg))
    }
}

pub struct WireTransportStream {
    pub reader: Box<dyn FrameReader>,
    pub writer: Box<dyn FrameWriter>,
    pub route: RouteKind,
    pub guard: Option<Box<dyn Send + Sync>>,
    pub sign_in: Option<Arc<SignInPrompts>>,
}

pub trait TransportConnector: Send + Sync {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>>;

    /// Dials a route that ranks above `current`, without asking the person anything.
    fn connect_better<'a>(
        &'a self,
        _current: &'a RouteKind,
    ) -> BoxFuture<'a, Option<WireTransportStream>> {
        Box::pin(std::future::ready(None))
    }
}

pub(crate) use crate::session_classify::{
    init_jitter_seed, is_invalidating_event, is_mutating_request, jittered_backoff,
    lane_for_request, next_jitter_seed,
};
