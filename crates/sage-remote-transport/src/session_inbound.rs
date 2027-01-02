//! Inbound `WireFrame` dispatch with `#1383` span merging, `#1384` wire metrics,
//! `#1414` monotonic event validation, and `#1418` duplicate terminal-seq suppression.

use std::sync::PoisonError;
use std::time::Duration;

use sage_core::perf_trace::{self, TraceStage};
use sage_host_protocol::codec::WireFrameBytes;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::WireFrame;
use sage_host_protocol::rpc::HostResponse;
use sage_host_runtime::backend::TerminalStreamEvent;
use tokio::time::Instant;

use crate::lane_queue::LaneSender;
use crate::session_wire::{MuxInner, is_invalidating_event};
use crate::wire_metrics::RpcTimingSample;

pub(crate) fn handle_inbound_frame(
    inner: &MuxInner,
    control_tx: &LaneSender,
    frame: WireFrame,
    rx_stats: WireFrameBytes,
) {
    let frame_kind = frame.kind_name();
    match frame {
        WireFrame::Ping { nonce } => {
            if let Some(metrics) = &inner.wire_metrics {
                metrics.record_rx_frame(frame_kind, None, rx_stats);
            }
            let _ = control_tx.try_send(WireFrame::Pong { nonce });
        }
        WireFrame::Pong { .. } => {
            if let Some(metrics) = &inner.wire_metrics {
                metrics.record_rx_frame(frame_kind, None, rx_stats);
            }
        }
        WireFrame::RpcResponse {
            req_id,
            result,
            trace_spans,
        } => {
            let opened_tunnel = match &result {
                Ok(HostResponse::TunnelOpened { tunnel_id }) => {
                    inner.pre_register_tunnel(*tunnel_id);
                    Some(*tunnel_id)
                }
                _ => None,
            };
            let entry = inner
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&req_id);
            let Some(entry) = entry else {
                if let Some(metrics) = &inner.wire_metrics {
                    metrics.record_rx_frame(frame_kind, None, rx_stats);
                }
                if let Some(tunnel_id) = opened_tunnel {
                    inner.send_close_tunnel_best_effort(tunnel_id);
                }
                return;
            };

            let now = Instant::now();
            let ok = result.is_ok();
            let service_time = trace_spans.as_deref().and_then(|spans| {
                spans
                    .iter()
                    .find(|s| s.stage == TraceStage::HostWorker)
                    .map(|s| Duration::from_micros(s.elapsed_us))
            });
            if let Some(metrics) = &inner.wire_metrics {
                metrics.record_rx_frame(frame_kind, Some(entry.method), rx_stats);
                let queue_wait = entry.enqueued_at.map_or(Duration::ZERO, |t| {
                    t.saturating_duration_since(entry.started_at)
                });
                let ack_rtt = now.saturating_duration_since(entry.started_at);
                metrics.record_rpc_complete(
                    entry.method,
                    RpcTimingSample {
                        queue_wait,
                        service_time,
                        first_result: ack_rtt,
                        ack_rtt,
                        ok,
                    },
                );
            }
            if perf_trace::is_enabled()
                && let (Some(action_id), Some(spans)) = (entry.action_id, trace_spans.as_deref())
            {
                perf_trace::record_wire_spans(Some(action_id), spans);
            }

            let delivered = entry.tx.send(result).is_ok();
            if !delivered && let Some(tunnel_id) = opened_tunnel {
                inner.send_close_tunnel_best_effort(tunnel_id);
            }
        }
        WireFrame::TunnelData {
            tunnel_id, chunk, ..
        } => {
            if let Some(metrics) = &inner.wire_metrics {
                metrics.record_rx_frame(frame_kind, None, rx_stats);
            }
            inner.route_tunnel_data(tunnel_id, chunk);
        }
        WireFrame::TunnelCredit {
            tunnel_id,
            add_bytes,
        } => {
            if let Some(metrics) = &inner.wire_metrics {
                metrics.record_rx_frame(frame_kind, None, rx_stats);
            }
            inner.route_tunnel_credit(tunnel_id, add_bytes);
        }
        WireFrame::Event {
            event_log_id,
            seq,
            event,
        } => {
            if let Some(metrics) = &inner.wire_metrics {
                metrics.record_rx_frame(frame_kind, None, rx_stats);
            }
            let (emitted, new_status) = {
                let mut replay = inner.replay.lock().unwrap_or_else(PoisonError::into_inner);
                let emitted = replay.on_event(event_log_id, seq, event);
                (emitted, replay.status())
            };
            inner.reconnect_status.send_if_modified(|cur| {
                if *cur != new_status {
                    *cur = new_status;
                    true
                } else {
                    false
                }
            });
            for item in emitted {
                if is_invalidating_event(&item.event) {
                    inner.bump_view_gen();
                }
                if let HostEvent::TerminalEnded { handle } = &item.event {
                    inner
                        .terminal_seqs
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(handle);
                    inner
                        .terminal_write_seqs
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
                inner.emit_sequenced(item);
            }
        }
        WireFrame::TerminalData {
            handle,
            stream_seq,
            chunk,
        } => {
            if let Some(metrics) = &inner.wire_metrics {
                metrics.record_rx_frame(frame_kind, None, rx_stats);
            }
            let should_deliver = {
                let mut seqs = inner
                    .terminal_seqs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let entry = seqs.entry(handle).or_insert(0);
                if stream_seq > 0 && stream_seq <= *entry {
                    inner.terminal_flow.record_duplicate_seq();
                    false
                } else {
                    if stream_seq > *entry {
                        *entry = stream_seq;
                    }
                    true
                }
            };
            if should_deliver
                && let Some(tx) = inner
                    .terminals
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&handle)
                    .cloned()
            {
                let _ = tx.send(TerminalStreamEvent::Data { stream_seq, chunk });
            }
        }
        _ => {
            if let Some(metrics) = &inner.wire_metrics {
                metrics.record_rx_frame(frame_kind, None, rx_stats);
            }
        }
    }
}
