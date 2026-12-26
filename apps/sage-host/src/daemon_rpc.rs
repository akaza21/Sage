//! Per-connection bounded RPC execution, cancellation slots, and PTY stream forwarding.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{MAX_IN_FLIGHT_RPCS, RpcLane, WireFrame};
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, HostRpcError, TerminalOpRequest, TerminalOpResponse,
};
use sage_host_runtime::backend::TerminalStreamEvent;
use tokio::sync::{broadcast, mpsc};
use tokio::task::AbortHandle;

use crate::daemon_queue::DaemonState;

pub(crate) type InFlightRpcs = Arc<std::sync::Mutex<HashMap<u64, (u64, AbortHandle)>>>;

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
                .is_some_and(|(seq, _)| *seq == self.task_seq)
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
            let client_id_c = client_id.to_owned();
            let target_tx = lane_sender(lane, control_tx, reply_tx, data_tx).clone();
            let data_tx_c = data_tx.clone();
            let in_flight_c = Arc::clone(in_flight);
            let join = tokio::spawn(async move {
                let mut slot_guard = RpcSlotGuard {
                    in_flight: in_flight_c,
                    req_id,
                    task_seq,
                    armed: true,
                };
                let (result, initial_term_rx) =
                    execute_daemon_rpc(&state_c, &client_id_c, payload).await;
                slot_guard.release();
                let _ = target_tx
                    .send(WireFrame::RpcResponse { req_id, result })
                    .await;
                if let Some((handle, term_rx)) = initial_term_rx {
                    tokio::spawn(forward_terminal_stream(handle, term_rx, data_tx_c));
                }
            });
            map.insert(req_id, (task_seq, join.abort_handle()));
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
    if let Some((_, abort)) = in_flight
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&req_id)
    {
        abort.abort();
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
    handle: u64,
    mut term_rx: broadcast::Receiver<TerminalStreamEvent>,
    term_tx: mpsc::Sender<WireFrame>,
) {
    loop {
        match term_rx.recv().await {
            Ok(TerminalStreamEvent::Data { stream_seq, chunk }) => {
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
                tracing::warn!(handle, skipped, "PTY broadcast lagged; continuing stream");
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

async fn execute_daemon_rpc(
    state: &Arc<DaemonState>,
    client_id: &str,
    payload: HostRequest,
) -> (
    Result<HostResponse, HostRpcError>,
    Option<(u64, broadcast::Receiver<TerminalStreamEvent>)>,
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
            Ok((resp, rx)) => {
                let initial = match &resp {
                    TerminalOpResponse::Opened { handle, .. } => Some((*handle, rx)),
                    _ => None,
                };
                (Ok(HostResponse::TerminalOp(resp)), initial)
            }
            Err(err) => (Err(err), None),
        },
        HostRequest::HostStatus => (
            Ok(HostResponse::HostStatus(
                state.engine.status_snapshot(state.connected_client_count()),
            )),
            None,
        ),
        HostRequest::GracefulStop { force } => {
            if !force {
                let other_clients = state.connected_client_count() > 1;
                let active_turns = state.engine.active_turn_count() > 0;
                let active_ptys = state.engine.active_pty_count() > 0;
                let active_children = state.active_remote_children.load(Ordering::Acquire) > 0;
                if other_clients || active_turns || active_ptys || active_children {
                    return (
                        Err(HostRpcError::Conflict {
                            message:
                                "active clients, turns, or terminals remain; pass force=true to stop"
                                    .into(),
                        }),
                        None,
                    );
                }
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
