//! Session reconnect loop, fair multi-lane writer, heartbeat, and inbound dispatch.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use sage_core::sync::lock;
use sage_host_protocol::codec::{CodecError, FramePartAssembler, WireFrameBytes};
use sage_host_protocol::frame::{
    CONNECTION_LOST, MAX_UPLOAD_FRAME_BYTES, WireFrame, too_large_to_send,
};
use sage_host_protocol::route::{HostConnectError, HostConnectionState, RouteKind};
use sage_host_protocol::rpc::HostRpcError;
use tokio::sync::mpsc;

use crate::TransportError;
use crate::heartbeat::Heartbeat;
use crate::session_handshake::{HandshakenConn, PreparedChannels};
use crate::session_inbound::handle_inbound_frame;
use crate::session_reattach::spawn_reattach_active_terminals;
use crate::session_wire::{
    MuxInner, SessionConfig, TransportConnector, init_jitter_seed, jittered_backoff,
    next_jitter_seed,
};

pub(crate) use crate::session_handshake::{activate_connection_channels, perform_handshake};

const FIRST_ROUTE_CHECK: Duration = Duration::from_secs(60);
const LONGEST_ROUTE_CHECK: Duration = Duration::from_secs(30 * 60);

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
                inner.state.send_if_modified(HostConnectionState::end_pause);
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
                            last_error: connect_err,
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
                            last_error: err.into(),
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

        attempt = 0;
        let better = drive_active_connection(&inner, &connector, &config, conn, channels).await;
        pending = better.map(|conn| {
            let channels = activate_connection_channels(&inner, &conn);
            (conn, channels)
        });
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
        stream, wire_cfg, ..
    } = conn;
    let _guard = stream.guard;
    let mut reader = stream.reader;
    let mut writer = stream.writer;
    let PreparedChannels {
        control_tx,
        mut control_rx,
        mut reply_rx,
        mut data_rpc_rx,
        mut tunnel_data_rx,
    } = channels;

    let inner_writer = Arc::clone(inner);
    let _writer_abort = AbortOnDrop(tokio::spawn(async move {
        let mut tunnel_turn = false;
        loop {
            let (is_control, queued) = if tunnel_turn {
                tokio::select! {
                    biased;
                    Some(f) = control_rx.recv() => (true, f),
                    Some(f) = reply_rx.recv() => (false, f),
                    Some(f) = tunnel_data_rx.recv() => { tunnel_turn = false; (false, f) }
                    Some(f) = data_rpc_rx.recv() => { tunnel_turn = true; (false, f) }
                    else => break,
                }
            } else {
                tokio::select! {
                    biased;
                    Some(f) = control_rx.recv() => (true, f),
                    Some(f) = reply_rx.recv() => (false, f),
                    Some(f) = data_rpc_rx.recv() => { tunnel_turn = true; (false, f) }
                    Some(f) = tunnel_data_rx.recv() => { tunnel_turn = false; (false, f) }
                    else => break,
                }
            };
            if is_control && let Some(metrics) = &inner_writer.wire_metrics {
                metrics.record_control_queue_wait(queued.enqueued_at.elapsed());
            }
            let frame_kind = queued.frame.kind_name();
            let method = match &queued.frame {
                WireFrame::RpcRequest { payload, .. } => Some(payload.method_name()),
                _ => None,
            };
            match writer.write_frame_configured(&queued.frame, wire_cfg).await {
                Ok(stats) => {
                    inner_writer
                        .sent_bytes
                        .fetch_add(stats.logical, Ordering::Relaxed);
                    if let Some(metrics) = &inner_writer.wire_metrics {
                        metrics.record_tx_frame(frame_kind, method, stats);
                    }
                }
                Err(TransportError::Codec(CodecError::FrameTooLarge { max_bytes, .. })) => {
                    if let WireFrame::RpcRequest { req_id, .. } = queued.frame
                        && let Some(entry) = lock(&inner_writer.in_flight).remove(&req_id)
                    {
                        let _ = entry.tx.send(Err(HostRpcError::InvalidRequest {
                            message: too_large_to_send(max_bytes),
                        }));
                    }
                }
                Err(_) => break,
            }
        }
    }));

    let (inbound_tx, mut inbound_rx) =
        mpsc::channel::<Result<Option<(WireFrame, WireFrameBytes)>, TransportError>>(64);
    let inner_reader = Arc::clone(inner);
    let _reader_abort = AbortOnDrop(tokio::spawn(async move {
        let mut assembler = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        loop {
            let res = reader.read_frame_configured(&mut assembler, wire_cfg).await;
            inner_reader
                .received_bytes
                .fetch_add(assembler.take_received_bytes(), Ordering::Relaxed);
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
        if better.is_some() && !inner.is_in_use() {
            break;
        }
        tokio::select! {
            msg = inbound_rx.recv() => {
                let Some(Ok(Some((frame, rx_stats)))) = msg else {
                    break;
                };
                if let Some(round_trip) = heartbeat.heard(&frame) {
                    *lock(&inner.round_trip) = Some(round_trip);
                }
                handle_inbound_frame(inner, &control_tx, frame, rx_stats);
            }
            _ = inner.check_now.notified() => {
                let _ = control_tx.try_send(heartbeat.check_now());
            }
            _ = inner.request_sent.notified() => {
                heartbeat.request_sent();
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

    let pending_replay = inner
        .replay
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .flush_pending();
    for ev in pending_replay {
        inner.emit_sequenced(ev);
    }

    if better.is_none() {
        inner.state.send_replace(HostConnectionState::Reconnecting {
            last_error: HostConnectError::Transport("remote host connection lost".into()),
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
        inner.until_unused().await;
        let Some(stream) = connector.connect_better(current).await else {
            continue;
        };
        inner.until_unused().await;
        if let Ok(conn) = perform_handshake(inner, config, stream).await {
            return conn;
        }
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
