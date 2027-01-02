//! Monotonic-deadline RPC dispatch (`#1411`), `#1383` action tracing, and `#1409` single-flight reads.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use sage_core::perf_trace::{self, ActionId, TraceStage};
use sage_core::sync::lock;
use sage_host_protocol::frame::{MAX_IN_FLIGHT_RPCS, RpcLane, WireFrame};
use sage_host_protocol::rpc::{
    GitOpRequest, HostRequest, HostResponse, HostRpcError, RepeatedReadKey, SessionOpRequest,
};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::lane_queue::{LaneSendError, LaneSender};
use crate::session_reads::FlightPlan;
use crate::session_wire::{InFlightEntry, MuxInner, is_mutating_request, lane_for_request};

const CONTROL_RPC_DEADLINE: Duration = Duration::from_secs(30);
const REPLY_RPC_DEADLINE: Duration = Duration::from_secs(30);
const DATA_RPC_DEADLINE: Duration = Duration::from_secs(60);
const LONG_RPC_DEADLINE: Duration = Duration::from_secs(600);

tokio::task_local! {
    static SCOPED_ACTION_ID: Option<ActionId>;
}

/// Runs `fut` with an active `#1383` `ActionId` propagated to remote `WireFrame::RpcRequest`s.
pub async fn scope_action<F: Future>(action_id: Option<ActionId>, fut: F) -> F::Output {
    SCOPED_ACTION_ID.scope(action_id, fut).await
}

pub(crate) fn current_scoped_action_id() -> Option<ActionId> {
    SCOPED_ACTION_ID.try_with(|id| *id).ok().flatten()
}

pub(crate) fn rpc_deadline(inner: &MuxInner, lane: RpcLane, req: &HostRequest) -> Duration {
    if let Some(override_dur) = inner.options.rpc_deadline_override {
        return override_dur;
    }
    if is_long_rpc(req) {
        return LONG_RPC_DEADLINE;
    }
    match lane {
        RpcLane::Control => CONTROL_RPC_DEADLINE,
        RpcLane::Reply => REPLY_RPC_DEADLINE,
        RpcLane::Data => DATA_RPC_DEADLINE,
    }
}

fn is_long_rpc(req: &HostRequest) -> bool {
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
                | SessionOpRequest::FinishHarnessLogin { .. }
                | SessionOpRequest::ScanImportableSessions { .. },
        ) | HostRequest::RemoveProject { .. }
    ) {
        return true;
    }
    matches!(
        req,
        HostRequest::GitOp(GitOpRequest::Repository { action, .. }) if action.changes_repository()
    )
}

struct InFlightGuard {
    inner: Arc<MuxInner>,
    req_id: u64,
    control_tx: LaneSender,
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

pub(crate) async fn execute_call(
    inner: &Arc<MuxInner>,
    tokio_handle: &tokio::runtime::Handle,
    req: HostRequest,
    action_id: Option<ActionId>,
) -> Result<HostResponse, HostRpcError> {
    let resolved_action = action_id.or_else(current_scoped_action_id);
    let lane = lane_for_request(&req);
    let deadline = rpc_deadline(inner, lane, &req);
    let deadline_at = Instant::now() + deadline;

    if let Some(key) = req.repeated_read_key() {
        return execute_repeated_read(
            inner,
            tokio_handle,
            key,
            req,
            deadline,
            deadline_at,
            resolved_action,
        )
        .await;
    }

    let mutating = is_mutating_request(&req);
    if mutating {
        inner.bump_view_gen();
    }
    let result = send_rpc_on_inner(
        inner,
        tokio_handle,
        req,
        deadline,
        deadline_at,
        resolved_action,
        None,
    )
    .await;
    if mutating {
        inner.bump_view_gen();
    }
    result
}

async fn execute_repeated_read(
    inner: &Arc<MuxInner>,
    tokio_handle: &tokio::runtime::Handle,
    key: RepeatedReadKey,
    req: HostRequest,
    deadline: Duration,
    deadline_at: Instant,
    action_id: Option<ActionId>,
) -> Result<HostResponse, HostRpcError> {
    loop {
        if Instant::now() >= deadline_at {
            return Err(HostRpcError::unsent_timeout());
        }
        let view_gen = inner.view_gen.load(Ordering::Acquire);
        let conn_gen = inner.connection_gen.load(Ordering::SeqCst);

        match inner
            .in_flight_reads
            .join_or_lead(key.clone(), view_gen, conn_gen)
        {
            FlightPlan::Joined(waiter) => {
                inner.kept_answers.note_coalesced_waiter();
                return await_on_tokio(tokio_handle, waiter.wait_until(deadline_at)).await;
            }
            FlightPlan::AwaitStale(mut stale_rx) => {
                let wait = async move {
                    while stale_rx.borrow().is_none() {
                        if stale_rx.changed().await.is_err() {
                            break;
                        }
                    }
                };
                if await_on_tokio(tokio_handle, async move {
                    tokio::time::timeout_at(deadline_at, wait).await
                })
                .await
                .is_err()
                {
                    return Err(HostRpcError::unsent_timeout());
                }
            }
            FlightPlan::Lead(mut leader, waiter) => {
                let inner_c = Arc::clone(inner);
                let handle_c = tokio_handle.clone();
                let key_c = key.clone();
                let req_c = req.clone();
                tokio_handle.spawn(async move {
                    let since = inner_c.kept_answers.current_version(&key_c);
                    let changes = HostRequest::ReadChanges {
                        since,
                        read: Box::new(req_c),
                    };
                    let leader_deadline_at = Instant::now() + deadline;
                    let sent_flag = Arc::clone(&leader.sent);
                    let rpc_fut = send_rpc_on_inner(
                        &inner_c,
                        &handle_c,
                        changes,
                        deadline,
                        leader_deadline_at,
                        action_id,
                        Some(&sent_flag),
                    );
                    let outcome = tokio::select! {
                        res = rpc_fut => match res {
                            Ok(HostResponse::ChangedSince(changed)) => {
                                inner_c.kept_answers.apply_changed_read(&key_c, since, changed)
                            }
                            Ok(other) => Ok(Arc::new(other)),
                            Err(err) => Err(err),
                        },
                        _ = &mut leader.cancel_rx => Err(HostRpcError::Disconnected {
                            message: "all read waiters cancelled".into(),
                        }),
                    };
                    leader.finish(outcome);
                });
                return await_on_tokio(tokio_handle, waiter.wait_until(deadline_at)).await;
            }
        }
    }
}

pub(crate) async fn send_rpc_on_inner(
    inner: &Arc<MuxInner>,
    tokio_handle: &tokio::runtime::Handle,
    req: HostRequest,
    deadline: Duration,
    deadline_at: Instant,
    action_id: Option<ActionId>,
    sent_flag: Option<&AtomicBool>,
) -> Result<HostResponse, HostRpcError> {
    if let HostRequest::SetMaxAccessMode { max_access_mode } = &req {
        *lock(&inner.access_limit) = max_access_mode.is_some().then(|| req.clone());
    }
    let senders = inner
        .senders
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|s| {
            (
                s.conn_gen,
                s.control_tx.clone(),
                s.reply_tx.clone(),
                s.data_rpc_tx.clone(),
            )
        });
    let Some((conn_gen, control_tx, reply_tx, data_rpc_tx)) = senders else {
        return Err(HostRpcError::Disconnected {
            message: "remote host not connected".into(),
        });
    };

    let lane = lane_for_request(&req);
    let method = req.method_name();
    let trace_enabled = perf_trace::is_enabled();
    let wire_action_id = if trace_enabled
        && inner
            .capabilities
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .action_trace
    {
        action_id
    } else {
        None
    };

    let req_id = inner.next_req_id.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    let started_at = Instant::now();
    {
        let mut map = inner
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if map.len() >= MAX_IN_FLIGHT_RPCS {
            return Err(HostRpcError::HostBusy {
                message: format!("max {MAX_IN_FLIGHT_RPCS} in-flight RPCs exceeded"),
            });
        }
        map.insert(
            req_id,
            InFlightEntry {
                tx,
                method,
                action_id: wire_action_id,
                started_at,
                enqueued_at: None,
            },
        );
    }

    let mut guard = InFlightGuard {
        inner: Arc::clone(inner),
        req_id,
        control_tx: control_tx.clone(),
        sent: false,
        armed: true,
    };
    if inner.connection_gen.load(Ordering::SeqCst) != conn_gen {
        return Err(HostRpcError::Disconnected {
            message: "remote host disconnected during RPC registration".into(),
        });
    }

    let frame = WireFrame::RpcRequest {
        req_id,
        lane,
        payload: req,
        action_id: wire_action_id.map(ActionId::raw),
    };
    let req_bytes = wire_action_id.map(|_| {
        let logical = sage_core::encoded_len::encoded_len(&frame).unwrap_or(0) as u64;
        let allow_48k = inner
            .capabilities
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .frame_parts_48k;
        (logical, framed_wire_bytes(logical, allow_48k), allow_48k)
    });
    let target = match lane {
        RpcLane::Control => control_tx.clone(),
        RpcLane::Reply => reply_tx,
        RpcLane::Data => data_rpc_tx,
    };

    {
        let queue_span = perf_trace::enter_stage(wire_action_id, TraceStage::RequestQueue);
        let send_res = await_on_tokio(tokio_handle, async move {
            target.send_with_deadline(frame, deadline_at).await
        })
        .await;
        match send_res {
            Ok(()) => queue_span.finish(req_bytes.map_or(0, |b| b.0), 0),
            Err(LaneSendError::Timeout) => return Err(HostRpcError::unsent_timeout()),
            Err(LaneSendError::Closed) => {
                return Err(HostRpcError::Disconnected {
                    message: "transport outbound queue closed".into(),
                });
            }
        }
    }

    guard.mark_sent();
    if let Some(flag) = sent_flag {
        flag.store(true, Ordering::Release);
    }
    if let Some(entry) = inner
        .in_flight
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_mut(&req_id)
    {
        entry.enqueued_at = Some(Instant::now());
    }
    inner.request_sent.notify_one();

    let wire_span = perf_trace::enter_stage(wire_action_id, TraceStage::TransportWire);
    let wait_res = await_on_tokio(tokio_handle, async move {
        tokio::time::timeout_at(deadline_at, rx).await
    })
    .await;
    match wait_res {
        Ok(Ok(reply)) => {
            guard.disarm();
            let (resp_logical, total_wire) = if let Some((_, req_wire, allow_48k)) = req_bytes {
                let logical = reply
                    .as_ref()
                    .ok()
                    .and_then(|r| sage_core::encoded_len::encoded_len(r).ok())
                    .unwrap_or(0) as u64;
                let resp_wire = framed_wire_bytes(logical.saturating_add(48), allow_48k);
                (logical, req_wire.saturating_add(resp_wire))
            } else {
                (0, 0)
            };
            wire_span.finish(resp_logical, total_wire);
            reply
        }
        Ok(Err(_)) => Err(HostRpcError::Disconnected {
            message: "RPC response channel dropped".into(),
        }),
        Err(_) => Err(HostRpcError::Timeout {
            message: format!("RPC {req_id} timed out after {}ms", deadline.as_millis()),
        }),
    }
}

fn framed_wire_bytes(json_bytes: u64, allow_48k: bool) -> u64 {
    let limit = sage_host_protocol::frame::SOCKET_FRAME_PART_BYTES as u64;
    if allow_48k && json_bytes > limit {
        let parts = json_bytes.div_ceil(limit - 2);
        json_bytes.saturating_add(parts.saturating_mul(6))
    } else {
        json_bytes.saturating_add(4)
    }
}

async fn await_on_tokio<F>(handle: &tokio::runtime::Handle, fut: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        fut.await
    } else {
        handle.spawn(fut).await.expect("tokio helper task panicked")
    }
}
