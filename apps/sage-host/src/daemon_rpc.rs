//! Per-connection bounded RPC execution, cancellation slots, and PTY/tunnel stream forwarding.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{MAX_IN_FLIGHT_RPCS, RpcLane, WireFrame};
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, HostRpcError, TerminalOpRequest, TerminalOpResponse,
};
use sage_host_runtime::PtyAttachmentGuard;
use sage_host_runtime::backend::TerminalStreamEvent;
use tokio::sync::{broadcast, mpsc};
use tokio::task::AbortHandle;

use crate::daemon_queue::DaemonState;
use crate::daemon_tunnels::{ClientTunnels, PendingTunnelRead};

pub(crate) type InFlightRpcs = Arc<std::sync::Mutex<HashMap<u64, (u64, bool, AbortHandle)>>>;

struct PendingTerminalForward {
    handle: u64,
    missed: Vec<(u64, Vec<u8>)>,
    gap: bool,
    rx: broadcast::Receiver<TerminalStreamEvent>,
    guard: PtyAttachmentGuard,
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

#[expect(
    clippy::too_many_arguments,
    reason = "internal daemon RPC dispatch wiring"
)]
pub(crate) async fn dispatch_rpc_request(
    state: &Arc<DaemonState>,
    client_id: &str,
    in_flight: &InFlightRpcs,
    tunnels: &Arc<ClientTunnels>,
    next_rpc_seq: &mut u64,
    req_id: u64,
    lane: RpcLane,
    payload: HostRequest,
    control_tx: &mpsc::Sender<WireFrame>,
    reply_tx: &mpsc::Sender<WireFrame>,
    data_tx: &mpsc::Sender<WireFrame>,
) {
    let reject_err = {
        let mut map = in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if map.len() >= MAX_IN_FLIGHT_RPCS {
            Some(HostRpcError::CapacityExceeded {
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
            let target_tx = lane_sender(lane, control_tx, reply_tx, data_tx).clone();
            let data_tx_c = data_tx.clone();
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
                let (result, post_stream) =
                    execute_daemon_rpc(&state_c, &tunnels_c, &client_id_c, payload, &data_tx_c)
                        .await;
                slot_guard.release();
                let _ = target_tx
                    .send(WireFrame::RpcResponse { req_id, result })
                    .await;
                match post_stream {
                    Some(PostResponseStream::Terminal(pending)) => {
                        tokio::spawn(forward_terminal_stream(state_c, pending, data_tx_c));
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
        let resp = WireFrame::RpcResponse {
            req_id,
            result: Err(err),
        };
        let _ = lane_sender(lane, control_tx, reply_tx, data_tx)
            .send(resp)
            .await;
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

fn lane_sender<'a>(
    lane: RpcLane,
    control_tx: &'a mpsc::Sender<WireFrame>,
    reply_tx: &'a mpsc::Sender<WireFrame>,
    data_tx: &'a mpsc::Sender<WireFrame>,
) -> &'a mpsc::Sender<WireFrame> {
    match lane {
        RpcLane::Control => control_tx,
        RpcLane::Reply => reply_tx,
        RpcLane::Data => data_tx,
    }
}

async fn forward_terminal_stream(
    state: Arc<DaemonState>,
    mut pending: PendingTerminalForward,
    term_tx: mpsc::Sender<WireFrame>,
) {
    let _attach_guard = pending.guard;
    let handle = pending.handle;
    let mut last_sent_seq = 0_u64;
    if pending.gap {
        let notice =
            b"\r\n\x1b[2m[terminal reconnected; earlier output omitted]\x1b[0m\r\n".to_vec();
        if term_tx
            .send(WireFrame::TerminalData {
                handle,
                stream_seq: 0,
                chunk: notice,
            })
            .await
            .is_err()
        {
            return;
        }
    }
    for (stream_seq, chunk) in pending.missed {
        last_sent_seq = last_sent_seq.max(stream_seq);
        if term_tx
            .send(WireFrame::TerminalData {
                handle,
                stream_seq,
                chunk,
            })
            .await
            .is_err()
        {
            return;
        }
    }
    loop {
        let next = tokio::select! {
            biased;
            _ = term_tx.closed() => break,
            res = pending.rx.recv() => res,
        };
        match next {
            Ok(TerminalStreamEvent::Data { stream_seq, chunk }) => {
                if stream_seq <= last_sent_seq {
                    continue;
                }
                last_sent_seq = stream_seq;
                if term_tx
                    .send(WireFrame::TerminalData {
                        handle,
                        stream_seq,
                        chunk,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Ok(TerminalStreamEvent::Ended) => break,
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                tracing::warn!(handle, skipped, "PTY broadcast lagged; resyncing tail");
                let notice = format!(
                    "\r\n\x1b[2m[terminal output lagged; {skipped} chunks omitted — redrawing recent output]\x1b[0m\r\n"
                );
                if term_tx
                    .send(WireFrame::TerminalData {
                        handle,
                        stream_seq: last_sent_seq,
                        chunk: notice.into_bytes(),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
                if let Some((snap_seq, snap_chunk)) =
                    state.engine.snapshot_remote_terminal_tail(handle)
                {
                    last_sent_seq = last_sent_seq.max(snap_seq);
                    if term_tx
                        .send(WireFrame::TerminalData {
                            handle,
                            stream_seq: snap_seq,
                            chunk: snap_chunk,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

async fn execute_daemon_rpc(
    state: &Arc<DaemonState>,
    tunnels: &Arc<ClientTunnels>,
    client_id: &str,
    payload: HostRequest,
    data_tx: &mpsc::Sender<WireFrame>,
) -> (
    Result<HostResponse, HostRpcError>,
    Option<PostResponseStream>,
) {
    match payload {
        HostRequest::TerminalOp(TerminalOpRequest::Open {
            project_id,
            cwd,
            cols,
            rows,
            initial_command,
        }) => match state
            .engine
            .open_remote_terminal_with_rx(project_id, cwd, cols, rows, initial_command)
            .await
        {
            Ok((resp, rx, guard)) => {
                let initial = match &resp {
                    TerminalOpResponse::Opened { handle, .. } => {
                        if let Some(device) = state.device_of(client_id) {
                            state.engine.set_terminal_device(*handle, device);
                        }
                        Some(PostResponseStream::Terminal(PendingTerminalForward {
                            handle: *handle,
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
        },
        HostRequest::TerminalOp(TerminalOpRequest::Attach {
            handle,
            last_stream_seq,
        }) => match state
            .engine
            .attach_remote_terminal_with_rx(handle, last_stream_seq)
        {
            Ok((resp, missed, gap, rx, guard)) => (
                Ok(HostResponse::TerminalOp(resp)),
                Some(PostResponseStream::Terminal(PendingTerminalForward {
                    handle,
                    missed,
                    gap,
                    rx,
                    guard,
                })),
            ),
            Err(err) => (Err(err), None),
        },
        HostRequest::OpenTunnel {
            target_host,
            target_port,
        } => match tunnels
            .open_tunnel(&target_host, target_port, data_tx.clone())
            .await
        {
            Ok((tunnel_id, pending)) => (
                Ok(HostResponse::TunnelOpened { tunnel_id }),
                Some(PostResponseStream::Tunnel(pending)),
            ),
            Err(err) => (Err(err), None),
        },
        HostRequest::CloseTunnel { tunnel_id } => {
            tunnels.close_tunnel(tunnel_id);
            (Ok(HostResponse::Ack), None)
        }
        HostRequest::HostStatus => (
            Ok(HostResponse::HostStatus(
                state.engine.status_snapshot(state.connected_client_count()),
            )),
            None,
        ),
        HostRequest::GracefulStop { .. } if state.runs_in_app => {
            let message = "Sage is open as an app on that computer. Close it there.".into();
            (Err(HostRpcError::Conflict { message }), None)
        }
        HostRequest::GracefulStop { force } => {
            if !state.try_begin_shutdown(force, 1) {
                return (
                    Err(HostRpcError::Conflict {
                        message:
                            "active clients, turns, or terminals remain; pass force=true to stop"
                                .into(),
                    }),
                    None,
                );
            }
            state.engine.emit(HostEvent::HostShuttingDown {
                reason: "gracefulStop".into(),
            });
            let notify_state = Arc::clone(state);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(25)).await;
                let _ = notify_state.shutdown_tx.send(true);
            });
            (Ok(HostResponse::Ack), None)
        }
        other => (state.engine.dispatch(client_id, other).await, None),
    }
}
