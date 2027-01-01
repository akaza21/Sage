//! Session handshake (`Hello`/`HelloAck`), `#1413` metadata capture, `#1414` replay cursor,
//! and byte-bounded channel activation (`#1411`, `#1418`).

use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use sage_core::sync::lock;
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{
    ClientCapabilities, MAX_UPLOAD_FRAME_BYTES, PROTOCOL_VERSION, RpcLane, WireFrame,
};
use sage_host_protocol::route::{HostConnectError, HostConnectionState};
use sage_host_protocol::rpc::HostRpcError;
use sage_host_protocol::wire_turbo::WireCodecConfig;

use crate::TransportError;
use crate::lane_queue::{LaneReceiver, LaneSender, lane_channel};
use crate::session_replay::ReconnectReplayStatus;
use crate::session_wire::{
    ActiveSenders, HelloHostMeta, MuxInner, SessionConfig, WireTransportStream,
};
use crate::sign_in::{unless_cancelled, within};

const FIRST_ACK_LIMIT: Duration = Duration::from_secs(30);

pub(crate) struct HandshakenConn {
    pub(crate) stream: WireTransportStream,
    pub(crate) wire_cfg: WireCodecConfig,
    pub(crate) event_log_id: uuid::Uuid,
    pub(crate) emit_resync: bool,
    pub(crate) reconnect_status: ReconnectReplayStatus,
}

pub(crate) struct PreparedChannels {
    pub(crate) control_tx: LaneSender,
    pub(crate) control_rx: LaneReceiver,
    pub(crate) reply_rx: LaneReceiver,
    pub(crate) data_rpc_rx: LaneReceiver,
    pub(crate) tunnel_data_rx: LaneReceiver,
}

pub(crate) async fn perform_handshake(
    inner: &MuxInner,
    config: &SessionConfig,
    mut stream: WireTransportStream,
) -> Result<HandshakenConn, TransportError> {
    let (last_event_log_id, last_event_seq) = inner
        .replay
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .hello_resume_cursor();
    let client_capabilities = ClientCapabilities {
        frame_parts_48k: true,
        browser_mcp: true,
        action_trace: true,
        compact_editor_save: true,
        frame_compression: true,
        binary_stream_frames: true,
        chat_stream_delta: true,
    };
    let hello = WireFrame::Hello {
        protocol_version: PROTOCOL_VERSION,
        client_id: config.client_id.clone(),
        client_version: config.client_version.clone(),
        client_capabilities,
        last_event_log_id,
        last_event_seq,
        auth_proof: config.auth_proof.clone(),
    };
    let hello_started = Instant::now();
    let hello_tx = stream.writer.write_frame_measured(&hello, false).await?;
    if let Some(metrics) = &inner.wire_metrics {
        metrics.record_tx_frame(hello.kind_name(), None, hello_tx);
    }
    let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
    let sign_in = stream.sign_in.as_ref();
    let (ack, ack_rx) = within(
        sign_in,
        FIRST_ACK_LIMIT,
        stream.reader.read_frame_measured(&mut asm),
    )
    .await
    .flatten()
    .and_then(|pair| pair.ok_or(TransportError::Closed))
    .map_err(|err| unless_cancelled(sign_in, err))?;
    let hello_rtt = hello_started.elapsed();
    let hello_rtt_ms = u64::try_from(hello_rtt.as_millis()).unwrap_or(u64::MAX);
    if let Some(metrics) = &inner.wire_metrics {
        metrics.record_rx_frame(ack.kind_name(), None, ack_rx);
    }

    let WireFrame::HelloAck {
        protocol_version,
        host_id,
        event_log_id,
        host_name,
        os,
        arch,
        always_on,
        daemon_owned_by_us,
        host_version,
        daemon_pid,
        remote_server_kind,
        capabilities,
        resume_event_seq,
        replay_available,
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
        .hello_meta
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = HelloHostMeta {
        os: Some(os),
        arch: Some(arch),
        host_version: Some(host_version),
        remote_server_kind: Some(remote_server_kind),
        always_on,
        daemon_pid: Some(daemon_pid),
        hello_rtt_ms: Some(hello_rtt_ms),
    };
    *lock(&inner.round_trip) = Some(hello_rtt);
    *inner
        .capabilities
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = capabilities;
    inner
        .daemon_owned_by_us
        .store(daemon_owned_by_us, Ordering::Release);
    let wire_cfg =
        WireCodecConfig::negotiate(client_capabilities, capabilities, stream.route.is_wss());
    if let Some(metrics) = &inner.wire_metrics {
        metrics.set_multipart_48k(wire_cfg.allow_48k_parts);
    }

    let (reconnect_status, emit_resync) = inner
        .replay
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .on_handshake(event_log_id, resume_event_seq, replay_available);

    Ok(HandshakenConn {
        stream,
        wire_cfg,
        event_log_id,
        emit_resync,
        reconnect_status,
    })
}

pub(crate) fn activate_connection_channels(
    inner: &MuxInner,
    conn: &HandshakenConn,
) -> PreparedChannels {
    let caps = inner.options.lane_queue_caps;
    let (data_rpc_cap, tunnel_cap, data_rpc_bytes, tunnel_bytes) = caps.split_data_caps();
    let (control_tx, control_rx) = lane_channel(caps.control_cap, caps.control_max_bytes);
    let (reply_tx, reply_rx) = lane_channel(caps.reply_cap, caps.reply_max_bytes);
    let (data_rpc_tx, data_rpc_rx) = lane_channel(data_rpc_cap, data_rpc_bytes);
    let (tunnel_data_tx, tunnel_data_rx) = lane_channel(tunnel_cap, tunnel_bytes);

    if let Some(payload) = lock(&inner.access_limit).clone() {
        let _ = control_tx.try_send(WireFrame::rpc_request(0, RpcLane::Control, payload));
    }

    {
        let mut senders = lock(&inner.senders);
        let conn_gen = inner
            .connection_gen
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        *senders = Some(ActiveSenders {
            conn_gen,
            control_tx: control_tx.clone(),
            reply_tx,
            data_rpc_tx,
            tunnel_data_tx,
        });
    }
    inner.bump_view_gen();
    inner.reconnect_status.send_replace(conn.reconnect_status);
    let initial_rtt_ms = lock(&inner.round_trip)
        .map(|time| u32::try_from(time.as_millis().max(1)).unwrap_or(u32::MAX));
    inner.state.send_replace(HostConnectionState::Connected {
        active_route: conn.stream.route.clone(),
        rtt_ms: initial_rtt_ms,
    });

    if conn.emit_resync {
        let seq = inner
            .replay
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last_event_seq();
        inner.emit_event(conn.event_log_id, seq, HostEvent::Resync);
    }

    PreparedChannels {
        control_tx,
        control_rx,
        reply_rx,
        data_rpc_rx,
        tunnel_data_rx,
    }
}
