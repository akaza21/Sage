//! Session handshake, reconnect loop, heartbeat, and inbound dispatch.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use sage_core::sync::lock;
use sage_host_protocol::codec::{CodecError, FramePartAssembler};
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{
    CONNECTION_LOST, ClientCapabilities, IDLE_PING_INTERVAL_MS, MAX_UPLOAD_FRAME_BYTES,
    PING_TIMEOUT_MS, PROTOCOL_VERSION, RpcLane, WireFrame, too_large_to_send,
};
use sage_host_protocol::route::{HostConnectError, HostConnectionState, RouteKind};
use sage_host_protocol::rpc::HostRpcError;
use tokio::sync::mpsc;

use crate::TransportError;
use crate::session_reattach::spawn_reattach_active_terminals;
use crate::session_wire::{
    ActiveSenders, MuxInner, SessionConfig, TransportConnector, WireTransportStream,
    handle_inbound_frame, init_jitter_seed, jittered_backoff, next_jitter_seed,
};
use crate::sign_in::{unless_cancelled, within};

const CONTROL_CAP: usize = 64;
const REPLY_CAP: usize = 64;
const DATA_CAP: usize = 256;
const HEALTHY_RESET_SECS: u64 = 30;
const UNANSWERED_PROBE: Duration = Duration::from_secs(1);
const FIRST_ROUTE_CHECK: Duration = Duration::from_secs(60);
const LONGEST_ROUTE_CHECK: Duration = Duration::from_secs(30 * 60);
const CHECK_LIMIT: Duration = Duration::from_secs(3);
const FIRST_ACK_LIMIT: Duration = Duration::from_secs(30);

pub(crate) struct HandshakenConn {
    pub(crate) stream: WireTransportStream,
    pub(crate) allow_48k: bool,
    pub(crate) event_log_id: uuid::Uuid,
    pub(crate) replay_available: bool,
}

pub(crate) async fn perform_handshake(
    inner: &MuxInner,
    config: &SessionConfig,
    mut stream: WireTransportStream,
) -> Result<HandshakenConn, TransportError> {
    let last_event_log_id = *inner
        .last_event_log_id
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let last_event_seq = inner.last_event_seq.load(Ordering::Acquire);
    let hello = WireFrame::Hello {
        protocol_version: PROTOCOL_VERSION,
        client_id: config.client_id.clone(),
        client_version: config.client_version.clone(),
        client_capabilities: ClientCapabilities {
            frame_parts_48k: true,
            browser_mcp: true,
        },
        last_event_log_id,
        last_event_seq,
        auth_proof: config.auth_proof.clone(),
    };
    stream.writer.write_frame(&hello, false).await?;
    let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
    let sign_in = stream.sign_in.as_ref();
    let ack = within(sign_in, FIRST_ACK_LIMIT, stream.reader.read_frame(&mut asm))
        .await
        .flatten()
        .and_then(|ack| ack.ok_or(TransportError::Closed))
        .map_err(|err| unless_cancelled(sign_in, err))?;

    let WireFrame::HelloAck {
        protocol_version,
        host_id,
        event_log_id,
        host_name,
        daemon_owned_by_us,
        capabilities,
        resume_event_seq,
        replay_available,
        ..
    } = ack
    else {
        return Err(TransportError::Closed);
    };
    if protocol_version != PROTOCOL_VERSION {
        return Err(TransportError::Rpc(HostRpcError::VersionMismatch {
            client_version: PROTOCOL_VERSION,
            host_version: protocol_version,
        }));
    }
    {
        let mut pinned = inner
            .pinned_host_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match *pinned {
            Some(expected) if expected != host_id => {
                return Err(TransportError::Connect(
                    HostConnectError::HostIdentityMismatch,
                ));
            }
            None => {
                *pinned = Some(host_id);
            }
            Some(_) => {}
        }
    }

    *inner
        .host_instance_id
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = host_id;
    *inner
        .daemon_host_name
        .lock()
        .unwrap_or_else(PoisonError::into_inner) =
        (!host_name.trim().is_empty()).then_some(host_name);
    *inner
        .capabilities
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = capabilities;
    inner
        .daemon_owned_by_us
        .store(daemon_owned_by_us, Ordering::Release);
    let prev_log = *inner
        .last_event_log_id
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *inner
        .last_event_log_id
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(event_log_id);
    if !replay_available || (prev_log.is_some() && prev_log != Some(event_log_id)) {
        inner
            .last_event_seq
            .store(resume_event_seq, Ordering::Release);
    }

    Ok(HandshakenConn {
        stream,
        allow_48k: capabilities.frame_parts_48k,
        event_log_id,
        replay_available: replay_available
            && (prev_log.is_none() || prev_log == Some(event_log_id)),
    })
}

pub(crate) struct PreparedChannels {
    pub(crate) control_tx: mpsc::Sender<WireFrame>,
    pub(crate) control_rx: mpsc::Receiver<WireFrame>,
    pub(crate) reply_rx: mpsc::Receiver<WireFrame>,
    pub(crate) data_rx: mpsc::Receiver<WireFrame>,
}

pub(crate) fn activate_connection_channels(
    inner: &MuxInner,
    conn: &HandshakenConn,
) -> PreparedChannels {
    let (control_tx, control_rx) = mpsc::channel::<WireFrame>(CONTROL_CAP);
    let (reply_tx, reply_rx) = mpsc::channel::<WireFrame>(REPLY_CAP);
    let (data_tx, data_rx) = mpsc::channel::<WireFrame>(DATA_CAP);

    if let Some(payload) = lock(&inner.access_limit).clone() {
        let _ = control_tx.try_send(WireFrame::RpcRequest {
            req_id: 0,
            lane: RpcLane::Control,
            payload,
        });
    }

    {
        let mut senders = inner.senders.lock().unwrap_or_else(PoisonError::into_inner);
        let conn_gen = inner
            .connection_gen
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        *senders = Some(ActiveSenders {
            conn_gen,
            control_tx: control_tx.clone(),
            reply_tx,
            data_tx,
        });
    }
    inner.state.send_replace(HostConnectionState::Connected {
        active_route: conn.stream.route.clone(),
        rtt_ms: None,
    });

    if !conn.replay_available {
        let seq = inner.last_event_seq.load(Ordering::Acquire);
        inner.emit_event(conn.event_log_id, seq, HostEvent::Resync);
    }

    PreparedChannels {
        control_tx,
        control_rx,
        reply_rx,
        data_rx,
    }
}

pub(crate) async fn run_session_loop(
    inner: Arc<MuxInner>,
    connector: Arc<dyn TransportConnector>,
    config: SessionConfig,
    initial: Option<(HandshakenConn, PreparedChannels)>,
) {
    let mut pending = initial;
    let mut attempt = 0_u32;
    let mut session_seed = init_jitter_seed();

    while !inner.closed.load(Ordering::Acquire) {
        let (conn, channels) = match pending.take() {
            Some(pair) => pair,
            None => {
                let raw = match connector.connect().await {
                    Ok(s) => s,
                    Err(err) => {
                        let connect_err = HostConnectError::from(err);
                        if connect_err.needs_a_person() {
                            inner
                                .state
                                .send_replace(HostConnectionState::Failed { error: connect_err });
                            return;
                        }
                        attempt = attempt.saturating_add(1);
                        let delay = jittered_backoff(attempt, next_jitter_seed(&mut session_seed));
                        inner.state.send_replace(HostConnectionState::Reconnecting {
                            last_error: connect_err.to_string(),
                            next_retry_ms: delay.as_millis() as u64,
                        });
                        tokio::select! {
                            _ = tokio::time::sleep(delay) => {}
                            _ = inner.reconnect_now.notified() => {}
                        }
                        continue;
                    }
                };
                match perform_handshake(&inner, &config, raw).await {
                    Ok(c) => {
                        let ch = activate_connection_channels(&inner, &c);
                        (c, ch)
                    }
                    Err(TransportError::Connect(err)) if err.needs_a_person() => {
                        inner
                            .state
                            .send_replace(HostConnectionState::Failed { error: err });
                        return;
                    }
                    Err(err) => {
                        attempt = attempt.saturating_add(1);
                        let delay = jittered_backoff(attempt, next_jitter_seed(&mut session_seed));
                        inner.state.send_replace(HostConnectionState::Reconnecting {
                            last_error: err.to_string(),
                            next_retry_ms: delay.as_millis() as u64,
                        });
                        tokio::select! {
                            _ = tokio::time::sleep(delay) => {}
                            _ = inner.reconnect_now.notified() => {}
                        }
                        continue;
                    }
                }
            }
        };

        let connected_at = Instant::now();
        let better = drive_active_connection(&inner, &connector, &config, conn, channels).await;
        pending = better.map(|conn| {
            let channels = activate_connection_channels(&inner, &conn);
            (conn, channels)
        });
        if connected_at.elapsed() >= Duration::from_secs(HEALTHY_RESET_SECS) {
            attempt = 0;
        }
    }
}

async fn drive_active_connection(
    inner: &Arc<MuxInner>,
    connector: &Arc<dyn TransportConnector>,
    config: &SessionConfig,
    conn: HandshakenConn,
    channels: PreparedChannels,
) -> Option<HandshakenConn> {
    let HandshakenConn {
        stream, allow_48k, ..
    } = conn;
    let _guard = stream.guard;
    let mut reader = stream.reader;
    let mut writer = stream.writer;
    let PreparedChannels {
        control_tx,
        mut control_rx,
        mut reply_rx,
        mut data_rx,
    } = channels;

    let inner_writer = Arc::clone(inner);
    let _writer_abort = AbortOnDrop(tokio::spawn(async move {
        loop {
            let frame = tokio::select! {
                biased;
                Some(f) = control_rx.recv() => f,
                Some(f) = reply_rx.recv() => f,
                Some(f) = data_rx.recv() => f,
                else => break,
            };
            match writer.write_frame(&frame, allow_48k).await {
                Ok(()) => {}
                Err(TransportError::Codec(CodecError::FrameTooLarge { max_bytes, .. })) => {
                    if let WireFrame::RpcRequest { req_id, .. } = frame
                        && let Some(tx) = inner_writer
                            .in_flight
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .remove(&req_id)
                    {
                        let _ = tx.send(Err(HostRpcError::InvalidRequest {
                            message: too_large_to_send(max_bytes),
                        }));
                    }
                }
                Err(_) => break,
            }
        }
    }));

    let (inbound_tx, mut inbound_rx) =
        mpsc::channel::<Result<Option<WireFrame>, TransportError>>(64);
    let _reader_abort = AbortOnDrop(tokio::spawn(async move {
        let mut assembler = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        loop {
            let res = reader.read_frame(&mut assembler).await;
            let stop = !matches!(&res, Ok(Some(_)));
            if inbound_tx.send(res).await.is_err() || stop {
                break;
            }
        }
    }));

    spawn_reattach_active_terminals(inner);

    let mut heartbeat = Heartbeat::new();
    let mut better = None;
    let find_better = find_better_route(inner, connector, config, &stream.route);
    tokio::pin!(find_better);
    loop {
        let is_waiting = !lock(&inner.in_flight).is_empty();
        if better.is_some() && !is_waiting {
            break;
        }
        tokio::select! {
            msg = inbound_rx.recv() => {
                let Some(Ok(Some(frame))) = msg else {
                    break;
                };
                if let Some(round_trip) = heartbeat.heard(&frame) {
                    *lock(&inner.round_trip) = Some(round_trip);
                }
                handle_inbound_frame(inner, &control_tx, frame);
            }
            _ = inner.check_now.notified() => {
                let _ = control_tx.try_send(heartbeat.probe());
                heartbeat.answer_by = Some(Instant::now() + CHECK_LIMIT);
            }
            _ = inner.request_sent.notified() => {
                heartbeat.waiting_since.get_or_insert_with(Instant::now);
            }
            found = &mut find_better, if better.is_none() => better = Some(found),
            _ = tokio::time::sleep_until(heartbeat.due(is_waiting).into()) => {
                if heartbeat.is_lost() {
                    break;
                }
                let _ = control_tx.try_send(heartbeat.probe());
            }
        }
    }

    if better.is_none() {
        inner.state.send_replace(HostConnectionState::Reconnecting {
            last_error: "remote host connection lost".into(),
            next_retry_ms: 0,
        });
    }
    inner.disconnect_and_fail_in_flight(&HostRpcError::Disconnected {
        message: CONNECTION_LOST.into(),
    });
    better
}

async fn find_better_route(
    inner: &MuxInner,
    connector: &Arc<dyn TransportConnector>,
    config: &SessionConfig,
    current: &RouteKind,
) -> HandshakenConn {
    let mut pause = FIRST_ROUTE_CHECK;
    loop {
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(LONGEST_ROUTE_CHECK);
        let Some(stream) = connector.connect_better(current).await else {
            continue;
        };
        while !lock(&inner.in_flight).is_empty() {
            tokio::time::sleep(UNANSWERED_PROBE).await;
        }
        if let Ok(conn) = perform_handshake(inner, config, stream).await {
            return conn;
        }
    }
}

struct Heartbeat {
    heard_at: Instant,
    asked: Option<(u64, Instant)>,
    waiting_since: Option<Instant>,
    answer_by: Option<Instant>,
    nonce: u64,
}

impl Heartbeat {
    fn new() -> Self {
        Self {
            heard_at: Instant::now(),
            asked: None,
            waiting_since: None,
            answer_by: None,
            nonce: 0,
        }
    }

    fn probe(&mut self) -> WireFrame {
        self.nonce += 1;
        self.asked = Some((self.nonce, Instant::now()));
        WireFrame::Ping { nonce: self.nonce }
    }

    fn heard(&mut self, frame: &WireFrame) -> Option<Duration> {
        self.heard_at = Instant::now();
        self.waiting_since = None;
        self.answer_by = None;
        let (asked, at) = self.asked?;
        matches!(frame, WireFrame::Pong { nonce } if *nonce == asked).then(|| at.elapsed())
    }

    fn lost_at(&self) -> Instant {
        let silent = self.heard_at + Duration::from_millis(PING_TIMEOUT_MS);
        self.answer_by.map_or(silent, |by| by.min(silent))
    }

    fn is_lost(&self) -> bool {
        Instant::now() >= self.lost_at()
    }

    fn due(&self, is_waiting: bool) -> Instant {
        let pause = if is_waiting {
            UNANSWERED_PROBE
        } else {
            Duration::from_millis(IDLE_PING_INTERVAL_MS)
        };
        let asked_at = self.asked.map(|(_, at)| at);
        let quiet_since = [asked_at, self.waiting_since].into_iter().flatten();
        let next_probe = quiet_since.fold(self.heard_at, Instant::max) + pause;
        next_probe.min(self.lost_at())
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
