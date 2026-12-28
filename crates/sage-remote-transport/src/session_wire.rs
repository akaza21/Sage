//! Transport-agnostic async frame reader/writer.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sage_core::sync::lock;
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::{HostEvent, SequencedHostEvent};
use sage_host_protocol::frame::{HostCapabilities, WireFrame};
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{HostConnectionState, RouteKind};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError};
use sage_host_runtime::backend::TerminalStreamEvent;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, broadcast, mpsc, oneshot, watch};
use uuid::Uuid;

use crate::heartbeat::UNANSWERED_PROBE;
use crate::session_reads::KeptAnswers;
use crate::session_tunnel_entry::TunnelEntry;
use crate::sign_in::SignInPrompts;

pub(crate) const EVENT_BROADCAST_CAP: usize = 512;
pub(crate) const TERMINAL_BROADCAST_CAP: usize = 256;

pub struct SessionConfig {
    pub client_id: String,
    pub client_version: String,
    pub expected_host_id: Option<HostInstanceId>,
    pub auth_proof: Option<String>,
}

pub(crate) struct ActiveSenders {
    pub(crate) conn_gen: u64,
    pub(crate) control_tx: mpsc::Sender<WireFrame>,
    pub(crate) reply_tx: mpsc::Sender<WireFrame>,
    pub(crate) data_tx: mpsc::Sender<WireFrame>,
}

pub(crate) struct MuxInner {
    pub(crate) host_instance_id: Mutex<HostInstanceId>,
    pub(crate) daemon_host_name: Mutex<Option<String>>,
    pub(crate) pinned_host_id: Mutex<Option<HostInstanceId>>,
    pub(crate) state: watch::Sender<HostConnectionState>,
    pub(crate) capabilities: Mutex<HostCapabilities>,
    pub(crate) daemon_owned_by_us: AtomicBool,
    pub(crate) next_req_id: AtomicU64,
    pub(crate) connection_gen: AtomicU64,
    pub(crate) in_flight: Mutex<HashMap<u64, oneshot::Sender<Result<HostResponse, HostRpcError>>>>,
    pub(crate) senders: Mutex<Option<ActiveSenders>>,
    pub(crate) events: broadcast::Sender<SequencedHostEvent>,
    pub(crate) terminals: Mutex<HashMap<u64, broadcast::Sender<TerminalStreamEvent>>>,
    pub(crate) terminal_seqs: Mutex<HashMap<u64, u64>>,
    pub(crate) tunnels: Mutex<HashMap<u64, Arc<TunnelEntry>>>,
    pub(crate) last_event_log_id: Mutex<Option<Uuid>>,
    pub(crate) last_event_seq: AtomicU64,
    pub(crate) check_now: Notify,
    pub(crate) request_sent: Notify,
    pub(crate) round_trip: Mutex<Option<Duration>>,
    pub(crate) kept_answers: KeptAnswers,
    pub(crate) reconnect_now: Notify,
    pub(crate) sent_bytes: AtomicU64,
    pub(crate) received_bytes: AtomicU64,
    pub(crate) closed: AtomicBool,
    pub(crate) access_limit: Mutex<Option<HostRequest>>,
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
    ) -> Arc<Self> {
        Arc::new(Self {
            host_instance_id: Mutex::new(expected_host_id.unwrap_or_default()),
            daemon_host_name: Mutex::new(None),
            pinned_host_id: Mutex::new(expected_host_id),
            state: watch::Sender::new(initial_state),
            capabilities: Mutex::new(HostCapabilities::default()),
            daemon_owned_by_us: AtomicBool::new(false),
            next_req_id: AtomicU64::new(1),
            connection_gen: AtomicU64::new(0),
            in_flight: Mutex::new(HashMap::new()),
            senders: Mutex::new(None),
            events: broadcast::channel(EVENT_BROADCAST_CAP).0,
            terminals: Mutex::new(HashMap::new()),
            terminal_seqs: Mutex::new(HashMap::new()),
            tunnels: Mutex::new(HashMap::new()),
            last_event_log_id: Mutex::new(None),
            last_event_seq: AtomicU64::new(0),
            check_now: Notify::new(),
            request_sent: Notify::new(),
            round_trip: Mutex::new(None),
            kept_answers: KeptAnswers::default(),
            reconnect_now: Notify::new(),
            sent_bytes: AtomicU64::new(0),
            received_bytes: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            access_limit: Mutex::new(None),
        })
    }

    pub(crate) fn disconnect_and_fail_in_flight(&self, err: &HostRpcError) {
        {
            let mut senders = self.senders.lock().unwrap_or_else(PoisonError::into_inner);
            *senders = None;
            self.connection_gen.fetch_add(1, Ordering::SeqCst);
        }
        self.fail_all_in_flight(err);
        self.close_all_tunnels();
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
    ) -> BoxFuture<'a, Result<usize, TransportError>>;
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
    ) -> BoxFuture<'a, Result<usize, TransportError>> {
        Box::pin(write_ssh_wire_frame(&mut self.0, frame, allow_48k_parts))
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

pub(crate) fn lane_for_request(req: &HostRequest) -> sage_host_protocol::frame::RpcLane {
    use sage_host_protocol::frame::RpcLane;
    match req {
        HostRequest::ReadChanges { read, .. } => lane_for_request(read),
        HostRequest::ResyncSnapshot { .. }
        | HostRequest::SteerTurn { .. }
        | HostRequest::CancelTurn { .. }
        | HostRequest::ResolvePermission { .. }
        | HostRequest::ResolveBrowserPermission { .. }
        | HostRequest::BrowserMcpReply { .. }
        | HostRequest::BrowserTabSync { .. }
        | HostRequest::SetShownChats { .. }
        | HostRequest::SetMaxAccessMode { .. }
        | HostRequest::HostStatus
        | HostRequest::GracefulStop { .. } => RpcLane::Control,
        HostRequest::Bootstrap
        | HostRequest::LoadChatPage { .. }
        | HostRequest::LoadThreadMembers { .. }
        | HostRequest::CreateProject { .. }
        | HostRequest::SwitchProject { .. }
        | HostRequest::AddProjectRoot { .. }
        | HostRequest::CreateChat { .. }
        | HostRequest::MoveChat { .. }
        | HostRequest::ArchiveChat { .. }
        | HostRequest::RestoreChat { .. }
        | HostRequest::RemoveProject { .. }
        | HostRequest::DeleteChat { .. }
        | HostRequest::SendPrompt { .. }
        | HostRequest::ForkChat { .. }
        | HostRequest::RewindChat { .. }
        | HostRequest::ListOpenRequests
        | HostRequest::ListDelegatedSubthreads { .. }
        | HostRequest::ApproveSubthread { .. }
        | HostRequest::DeclineSubthread { .. }
        | HostRequest::CancelSubthread { .. }
        | HostRequest::SessionOp(_)
        | HostRequest::TerminalOp(_) => RpcLane::Reply,
        HostRequest::GitOp(sage_host_protocol::rpc::GitOpRequest::CancelClone { .. }) => {
            RpcLane::Control
        }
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

pub(crate) fn init_jitter_seed() -> u64 {
    let mut bytes = [0_u8; 8];
    if getrandom::fill(&mut bytes).is_ok() {
        u64::from_ne_bytes(bytes)
    } else {
        0x9e37_79b9_7f4a_7c15
    }
}

pub(crate) fn next_jitter_seed(fallback_seed: &mut u64) -> u64 {
    let mut bytes = [0_u8; 8];
    if getrandom::fill(&mut bytes).is_ok() {
        u64::from_ne_bytes(bytes)
    } else {
        *fallback_seed = fallback_seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *fallback_seed
    }
}

pub(crate) fn handle_inbound_frame(
    inner: &MuxInner,
    control_tx: &mpsc::Sender<WireFrame>,
    frame: WireFrame,
) {
    match frame {
        WireFrame::Ping { nonce } => {
            let _ = control_tx.try_send(WireFrame::Pong { nonce });
        }
        WireFrame::Pong { .. } => {}
        WireFrame::RpcResponse { req_id, result } => {
            let opened_tunnel = match &result {
                Ok(HostResponse::TunnelOpened { tunnel_id }) => {
                    inner.pre_register_tunnel(*tunnel_id);
                    Some(*tunnel_id)
                }
                _ => None,
            };
            let delivered = inner
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&req_id)
                .is_some_and(|tx| tx.send(result).is_ok());
            if !delivered && let Some(tunnel_id) = opened_tunnel {
                inner.send_close_tunnel_best_effort(tunnel_id);
            }
        }
        WireFrame::TunnelData {
            tunnel_id, chunk, ..
        } => {
            inner.route_tunnel_data(tunnel_id, chunk);
        }
        WireFrame::TunnelCredit {
            tunnel_id,
            add_bytes,
        } => {
            inner.route_tunnel_credit(tunnel_id, add_bytes);
        }
        WireFrame::Event {
            event_log_id,
            seq,
            event,
        } => {
            if seq > 0 {
                let prev = inner.last_event_seq.swap(seq, Ordering::AcqRel);
                if prev > 0 && seq > prev + 1 {
                    inner.emit_event(event_log_id, seq, HostEvent::Resync);
                }
            }
            if let HostEvent::TerminalEnded { handle } = &event {
                inner
                    .terminal_seqs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(handle);
                if let Some(tx) = inner
                    .terminals
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(handle)
                {
                    let _ = tx.send(TerminalStreamEvent::Ended);
                }
            }
            inner.emit_event(event_log_id, seq, event);
        }
        WireFrame::TerminalData {
            handle,
            stream_seq,
            chunk,
        } => {
            inner
                .terminal_seqs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(handle)
                .and_modify(|s| *s = (*s).max(stream_seq))
                .or_insert(stream_seq);
            if let Some(tx) = inner
                .terminals
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&handle)
                .cloned()
            {
                let _ = tx.send(TerminalStreamEvent::Data { stream_seq, chunk });
            }
        }
        _ => {}
    }
}
