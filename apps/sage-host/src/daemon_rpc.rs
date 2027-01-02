//! Per-connection bounded RPC execution, cancellation slots, and trace span forwarding.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sage_core::encoded_len::encoded_len;
use sage_core::perf_trace::{ThreadCpuMark, TraceStage, WireTraceSpan};
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{MAX_IN_FLIGHT_RPCS, RpcLane, SOCKET_FRAME_PART_BYTES, WireFrame};
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, HostRpcError, TerminalOpRequest, TerminalOpResponse,
};
use tokio::task::AbortHandle;

use crate::byte_queue::TrySendError;
use crate::daemon_lanes::{OutboundLanes, encode_outbound_frame};
use crate::daemon_queue::DaemonState;
use crate::daemon_terminals::{PendingTerminalForward, forward_terminal_stream};
use crate::daemon_tunnels::{ClientTunnels, PendingTunnelRead};

pub(crate) type InFlightRpcs = Arc<std::sync::Mutex<HashMap<u64, (u64, bool, AbortHandle)>>>;

pub(crate) struct RpcRequestArgs {
    pub(crate) req_id: u64,
    pub(crate) lane: RpcLane,
    pub(crate) payload: HostRequest,
    pub(crate) action_id: Option<u64>,
}

enum PostResponseStream {
    Terminal(PendingTerminalForward),
    Tunnel(PendingTunnelRead),
}

struct RpcSlotGuard {
    in_flight: InFlightRpcs,
    req_id: u64,
    task_seq: u64,
    armed: bool,
}

impl RpcSlotGuard {
    fn release(&mut self) {
        if self.armed {
            self.armed = false;
            let mut map = self
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if map
                .get(&self.req_id)
                .is_some_and(|(seq, _, _)| *seq == self.task_seq)
            {
                map.remove(&self.req_id);
            }
        }
    }
}

impl Drop for RpcSlotGuard {
    fn drop(&mut self) {
        self.release();
    }
}

pub(crate) async fn dispatch_rpc_request(
    state: &Arc<DaemonState>,
    client_id: &str,
    in_flight: &InFlightRpcs,
    tunnels: &Arc<ClientTunnels>,
    next_rpc_seq: &mut u64,
    args: RpcRequestArgs,
    lanes: &OutboundLanes,
) {
    let RpcRequestArgs {
        req_id,
        lane,
        payload,
        action_id,
    } = args;
    let reject_err = {
        let mut map = in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if map.len() >= MAX_IN_FLIGHT_RPCS {
            Some(HostRpcError::HostBusy {
                message: format!("max {MAX_IN_FLIGHT_RPCS} in-flight RPCs exceeded"),
            })
        } else if map.contains_key(&req_id) {
            Some(HostRpcError::InvalidRequest {
                message: format!("duplicate in-flight req_id {req_id}"),
            })
        } else {
            let task_seq = *next_rpc_seq;
            *next_rpc_seq = next_rpc_seq.wrapping_add(1);
            let state_c = Arc::clone(state);
            let tunnels_c = Arc::clone(tunnels);
            let client_id_c = client_id.to_owned();
            let device = state.device_of(client_id);
            let lanes_c = lanes.clone();
            let target_tx = lanes.for_rpc_lane(lane).clone();
            let in_flight_c = Arc::clone(in_flight);
            let cancel_on_disconnect = !matches!(
                payload,
                HostRequest::SendPrompt { .. }
                    | HostRequest::SteerTurn { .. }
                    | HostRequest::ResolvePermission { .. }
                    | HostRequest::GracefulStop { .. }
            );
            let join = tokio::spawn(async move {
                let mut slot_guard = RpcSlotGuard {
                    in_flight: in_flight_c,
                    req_id,
                    task_seq,
                    armed: true,
                };
                let (result, trace_spans, post_stream) = execute_daemon_rpc(
                    &state_c,
                    &tunnels_c,
                    &client_id_c,
                    device,
                    payload,
                    action_id,
                    &lanes_c,
                )
                .await;
                let encoded = encode_outbound_frame(WireFrame::RpcResponse {
                    req_id,
                    result,
                    trace_spans,
                });
                if let Some(outbound) = encoded {
                    let len = outbound.byte_len();
                    if let Ok(permit) = target_tx.reserve(len).await {
                        slot_guard.release();
                        permit.send(outbound);
                    } else {
                        slot_guard.release();
                        return;
                    }
                } else {
                    slot_guard.release();
                }
                match post_stream {
                    Some(PostResponseStream::Terminal(pending)) => {
                        tokio::spawn(forward_terminal_stream(
                            state_c,
                            pending,
                            lanes_c.term_data,
                            lanes_c.allow_binary_streams,
                        ));
                    }
                    Some(PostResponseStream::Tunnel(pending)) => pending.start(),
                    None => {}
                }
            });
            map.insert(
                req_id,
                (task_seq, cancel_on_disconnect, join.abort_handle()),
            );
            None
        }
    };
    if let Some(err) = reject_err {
        let resp = WireFrame::rpc_response(req_id, Err(err));
        if let Some(outbound) = encode_outbound_frame(resp) {
            let len = outbound.byte_len();
            let reject_tx = lanes.for_reject_lane(lane);
            if let Err(TrySendError::Full(outbound)) = reject_tx.try_send(outbound, len) {
                let _ = reject_tx.send(outbound, len).await;
            }
        }
    }
}

pub(crate) fn cancel_rpc_request(in_flight: &InFlightRpcs, req_id: u64) {
    if let Some((_, _, abort)) = in_flight
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&req_id)
    {
        abort.abort();
    }
}

pub(crate) fn cancel_all_rpcs(in_flight: &InFlightRpcs) {
    let mut map = in_flight
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (_, (_, cancel_on_disconnect, abort)) in map.drain() {
        if cancel_on_disconnect {
            abort.abort();
        }
    }
}

fn framed_wire_bytes(json_bytes: u64) -> u64 {
    let limit = SOCKET_FRAME_PART_BYTES as u64;
    if json_bytes > limit {
        let parts = json_bytes.div_ceil(limit - 2);
        json_bytes.saturating_add(parts.saturating_mul(6))
    } else {
        json_bytes.saturating_add(4)
    }
}

fn finish_daemon_trace(
    started: Option<(Instant, Option<ThreadCpuMark>, u64)>,
    result: &Result<HostResponse, HostRpcError>,
) -> Option<Vec<WireTraceSpan>> {
    let (started_at, cpu_start, req_wire) = started?;
    let elapsed_us = u64::try_from(started_at.elapsed().as_micros()).unwrap_or(u64::MAX);
    let cpu_us = cpu_start.and_then(ThreadCpuMark::elapsed_us);
    let logical_bytes = match result {
        Ok(resp) => encoded_len(resp).unwrap_or(0) as u64,
        Err(_) => 0,
    };
    let wire_bytes = req_wire.saturating_add(framed_wire_bytes(logical_bytes));
    Some(vec![WireTraceSpan {
        stage: TraceStage::HostWorker,
        elapsed_us,
        cpu_us,
        logical_bytes,
        wire_bytes,
    }])
}

async fn execute_daemon_rpc(
    state: &Arc<DaemonState>,
    tunnels: &Arc<ClientTunnels>,
    client_id: &str,
    device: Option<String>,
    payload: HostRequest,
    action_id: Option<u64>,
    lanes: &OutboundLanes,
) -> (
    Result<HostResponse, HostRpcError>,
    Option<Vec<WireTraceSpan>>,
    Option<PostResponseStream>,
) {
    let req_wire = action_id.map(|_| framed_wire_bytes(encoded_len(&payload).unwrap_or(0) as u64));
    let trace_start =
        || action_id.map(|_| (Instant::now(), ThreadCpuMark::now(), req_wire.unwrap_or(0)));
    match payload {
        HostRequest::TerminalOp(TerminalOpRequest::Open {
            project_id,
            cwd,
            cols,
            rows,
            initial_command,
        }) => {
            let started = trace_start();
            let (result, stream) = match state
                .engine
                .open_remote_terminal_with_rx(project_id, cwd, cols, rows, initial_command, device)
                .await
            {
                Ok((resp, rx, guard)) => {
                    let initial = match &resp {
                        TerminalOpResponse::Opened { handle, .. } => {
                            Some(PostResponseStream::Terminal(PendingTerminalForward {
                                handle: *handle,
                                initial_last_seq: 0,
                                missed: Vec::new(),
                                gap: false,
                                rx,
                                guard,
                            }))
                        }
                        _ => None,
                    };
                    (Ok(HostResponse::TerminalOp(resp)), initial)
                }
                Err(err) => (Err(err), None),
            };
            let spans = finish_daemon_trace(started, &result);
            (result, spans, stream)
        }
        HostRequest::TerminalOp(TerminalOpRequest::Attach {
            handle,
            last_stream_seq,
        }) => {
            let started = trace_start();
            let (result, stream) = match state
                .engine
                .attach_remote_terminal_with_rx(handle, last_stream_seq)
            {
                Ok((resp, missed, gap, rx, guard)) => (
                    Ok(HostResponse::TerminalOp(resp)),
                    Some(PostResponseStream::Terminal(PendingTerminalForward {
                        handle,
                        initial_last_seq: last_stream_seq,
                        missed,
                        gap,
                        rx,
                        guard,
                    })),
                ),
                Err(err) => (Err(err), None),
            };
            let spans = finish_daemon_trace(started, &result);
            (result, spans, stream)
        }
        HostRequest::OpenTunnel {
            target_host,
            target_port,
        } => {
            let started = trace_start();
            let (result, stream) = match tunnels
                .open_tunnel(
                    &target_host,
                    target_port,
                    lanes.control.clone(),
                    lanes.tunnel_data.clone(),
                    lanes.allow_binary_streams,
                )
                .await
            {
                Ok((tunnel_id, pending)) => (
                    Ok(HostResponse::TunnelOpened { tunnel_id }),
                    Some(PostResponseStream::Tunnel(pending)),
                ),
                Err(err) => (Err(err), None),
            };
            let spans = finish_daemon_trace(started, &result);
            (result, spans, stream)
        }
        HostRequest::CloseTunnel { tunnel_id } => {
            let started = trace_start();
            tunnels.close_tunnel(tunnel_id);
            let result = Ok(HostResponse::Ack);
            let spans = finish_daemon_trace(started, &result);
            (result, spans, None)
        }
        HostRequest::HostStatus => {
            let started = trace_start();
            let result = Ok(HostResponse::HostStatus(
                state.engine.status_snapshot(state.connected_client_count()),
            ));
            let spans = finish_daemon_trace(started, &result);
            (result, spans, None)
        }
        HostRequest::GracefulStop { .. } if state.runs_in_app => {
            let started = trace_start();
            let message = "Sage is open as an app on that host. Close it there.".into();
            let result = Err(HostRpcError::Conflict { message });
            let spans = finish_daemon_trace(started, &result);
            (result, spans, None)
        }
        HostRequest::GracefulStop { force } => {
            let started = trace_start();
            let result = if !state.try_begin_shutdown(force, 1) {
                Err(HostRpcError::HostBusy {
                    message: "an app is connected, an agent is working or a terminal is open"
                        .into(),
                })
            } else {
                state.engine.emit(HostEvent::HostShuttingDown {
                    reason: "gracefulStop".into(),
                });
                let notify_state = Arc::clone(state);
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    let _ = notify_state.shutdown_tx.send(true);
                });
                Ok(HostResponse::Ack)
            };
            let spans = finish_daemon_trace(started, &result);
            (result, spans, None)
        }
        other => {
            if let HostRequest::SetShownChats { ref chat_ids } = other {
                state.set_client_shown_chats(client_id, chat_ids);
            }
            let (result, mut spans) = state
                .engine
                .dispatch_traced(client_id, other, action_id)
                .await;
            if let Some(spans_vec) = spans.as_mut() {
                let req_bytes = req_wire.unwrap_or(0);
                for span in spans_vec.iter_mut() {
                    if span.stage == TraceStage::HostWorker && span.wire_bytes == 0 {
                        span.wire_bytes =
                            req_bytes.saturating_add(framed_wire_bytes(span.logical_bytes));
                    }
                }
            }
            (result, spans, None)
        }
    }
}
