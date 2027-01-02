//! Client stream handling (local IPC + Tailscale loopback WS) and daemon RPC execution.

use std::collections::{HashMap, VecDeque};
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::frame::{
    HostCapabilities, MAX_UPLOAD_FRAME_BYTES, PROTOCOL_VERSION, WireFrame,
};
use sage_host_protocol::wire_turbo::WireCodecConfig;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, watch};
use tokio_tungstenite::WebSocketStream;

use crate::daemon_lanes::{encode_outbound_frame, outbound_lanes};
use crate::daemon_queue::{ClientEventQueue, ClientHandle, DaemonState, HandshakeGuard};
use crate::daemon_rpc::{
    InFlightRpcs, RpcRequestArgs, cancel_all_rpcs, cancel_rpc_request, dispatch_rpc_request,
};
use crate::daemon_tunnels::ClientTunnels;
use crate::daemon_wire::{ClientReader, ClientWriter};
use crate::daemon_writer::run_client_writer;
use crate::ipc::LocalStream;

const HELLO_LIMIT: Duration = Duration::from_secs(10);

static NEXT_CONN_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) async fn handle_client(
    state: Arc<DaemonState>,
    stream: LocalStream,
    tailscale_serve: bool,
    handshake_guard: HandshakeGuard,
) {
    let (r, w) = tokio::io::split(stream);
    serve_client(
        state,
        ClientReader::<tokio::net::TcpStream>::Local(r),
        ClientWriter::<tokio::net::TcpStream>::Local(w),
        tailscale_serve,
        handshake_guard,
        std::future::pending(),
        None,
    )
    .await;
}

pub(crate) async fn handle_ws_client<S>(
    state: Arc<DaemonState>,
    ws: WebSocketStream<S>,
    handshake_guard: HandshakeGuard,
    until: impl Future<Output = ()>,
    device: String,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (w, r) = ws.split();
    serve_client(
        state,
        ClientReader::Ws(r),
        ClientWriter::ws(w),
        true,
        handshake_guard,
        until,
        Some(device),
    )
    .await;
}

async fn serve_client<S>(
    state: Arc<DaemonState>,
    mut reader: ClientReader<S>,
    mut writer: ClientWriter<S>,
    tailscale_serve: bool,
    handshake_guard: HandshakeGuard,
    until: impl Future<Output = ()>,
    device: Option<String>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut assembler = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    let mut until = pin!(async {
        tokio::select! {
            _ = shutdown_rx.wait_for(|is_ending| *is_ending) => {}
            () = until => {}
        }
    });
    let handshake_read_cfg = WireCodecConfig::handshake(true);
    let hello = tokio::select! {
        biased;
        () = &mut until => return,
        hello = tokio::time::timeout(
            HELLO_LIMIT,
            reader.read_frame(&mut assembler, handshake_read_cfg),
        ) => hello,
    };
    let Ok(Ok(Some(hello))) = hello else {
        return;
    };
    let WireFrame::Hello {
        protocol_version,
        client_id,
        client_capabilities,
        last_event_log_id,
        last_event_seq,
        ..
    } = hello
    else {
        return;
    };
    let host_capabilities = state.engine.capabilities(tailscale_serve);
    if protocol_version != PROTOCOL_VERSION {
        let ack = hello_ack(&state, host_capabilities, 0, false);
        let _ = writer
            .write_frame(&ack, WireCodecConfig::handshake(false))
            .await;
        return;
    }

    let wire_cfg =
        WireCodecConfig::negotiate(client_capabilities, host_capabilities, reader.is_ws());
    let supports_stream_delta =
        client_capabilities.chat_stream_delta && host_capabilities.chat_stream_delta;
    let event_log_id = state.engine.event_log_id();
    let conn_id = NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed);
    let event_queue = Arc::new(std::sync::Mutex::new(ClientEventQueue::new(event_log_id)));
    let event_notify = Arc::new(Notify::new());
    let (resume_event_seq, replay_available, replay_pending) = {
        // Hold `ring` then `clients` (same lock order as `dispatch_sequenced_event`) so no
        // event broadcast during handshake or `HelloAck` write can be lost. Keep the bounded
        // 512-event / 2 MiB replay snapshot separate from the 256-event steady-state queue
        // (`#1414`) so full ring replays never shed or emit false `Resync`s.
        let ring = state.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let replay = if last_event_log_id == Some(event_log_id) {
            ring.replay_from(last_event_seq)
        } else {
            None
        };
        let replay_available = replay.is_some();
        let resume_seq = ring.latest_seq();
        let replay_pending = replay.map(VecDeque::from).unwrap_or_default();
        let mut clients = state.clients.lock().unwrap_or_else(PoisonError::into_inner);
        tracing::debug!(%client_id, conn_id, count = clients.len() + 1, "client connected");
        clients.insert(
            client_id.clone(),
            ClientHandle::new(
                Arc::clone(&event_queue),
                Arc::clone(&event_notify),
                device,
                supports_stream_delta,
            ),
        );
        state.engine.connect_client(&client_id);
        drop(clients);
        drop(ring);
        (resume_seq, replay_available, replay_pending)
    };
    drop(handshake_guard);

    let ack = hello_ack(
        &state,
        host_capabilities,
        resume_event_seq,
        replay_available,
    );
    if writer
        .write_frame(&ack, WireCodecConfig::handshake(wire_cfg.allow_48k_parts))
        .await
        .is_err()
    {
        remove_client(&state, &client_id, conn_id, &event_notify);
        return;
    }
    event_notify.notify_one();

    let (lanes, receivers) = outbound_lanes(wire_cfg.allow_binary_streams);
    let (writer_closed_tx, mut writer_closed_rx) = watch::channel(false);
    let writer_task = tokio::spawn(run_client_writer(
        writer,
        wire_cfg,
        receivers,
        replay_pending,
        Arc::clone(&event_queue),
        Arc::clone(&event_notify),
        writer_closed_tx,
    ));

    let in_flight: InFlightRpcs = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let tunnels = Arc::new(ClientTunnels::new());
    let mut next_rpc_seq = 1_u64;

    loop {
        let frame = tokio::select! {
            res = reader.read_frame(&mut assembler, wire_cfg) => match res {
                Ok(Some(frame)) => frame,
                _ => break,
            },
            _ = writer_closed_rx.changed() => break,
            () = &mut until => break,
        };
        match frame {
            WireFrame::Ping { nonce } => {
                if let Some(outbound) = encode_outbound_frame(WireFrame::Pong { nonce }) {
                    let len = outbound.byte_len();
                    let _ = lanes.control.try_send(outbound, len);
                }
            }
            WireFrame::TerminalCredit { handle, add_bytes } => {
                let _ = state.engine.add_terminal_credit(handle, add_bytes);
            }
            WireFrame::TunnelData {
                tunnel_id, chunk, ..
            } => tunnels.send_data(tunnel_id, chunk),
            WireFrame::TunnelCredit {
                tunnel_id,
                add_bytes,
            } => tunnels.add_credit(tunnel_id, add_bytes),
            WireFrame::RpcRequest {
                req_id,
                lane,
                payload,
                action_id,
            } => {
                dispatch_rpc_request(
                    &state,
                    &client_id,
                    &in_flight,
                    &tunnels,
                    &mut next_rpc_seq,
                    RpcRequestArgs {
                        req_id,
                        lane,
                        payload,
                        action_id,
                    },
                    &lanes,
                )
                .await;
            }
            WireFrame::RpcCancel { req_id } => cancel_rpc_request(&in_flight, req_id),
            WireFrame::Pong { .. } => {}
            _ => {}
        }
    }

    tunnels.close_all();
    cancel_all_rpcs(&in_flight);
    drop(lanes);
    writer_task.abort();
    remove_client(&state, &client_id, conn_id, &event_notify);
}

fn hello_ack(
    state: &DaemonState,
    capabilities: HostCapabilities,
    resume_event_seq: u64,
    replay_available: bool,
) -> WireFrame {
    WireFrame::HelloAck {
        protocol_version: PROTOCOL_VERSION,
        host_id: state.engine.host_instance_id(),
        event_log_id: state.engine.event_log_id(),
        host_name: state.engine.host_name(),
        os: sage_host_runtime::current_os_kind(),
        arch: sage_host_runtime::current_arch(),
        always_on: state.engine.idle_exit_secs() == 0,
        daemon_owned_by_us: state.engine.daemon_owned_by_us(),
        host_version: env!("CARGO_PKG_VERSION").to_owned(),
        daemon_pid: std::process::id(),
        remote_server_kind: state.engine.server_kind(),
        capabilities,
        resume_event_seq,
        replay_available,
    }
}

fn remove_client(state: &DaemonState, client_id: &str, conn_id: u64, event_notify: &Arc<Notify>) {
    let mut clients = state.clients.lock().unwrap_or_else(PoisonError::into_inner);
    let is_same_conn = clients
        .get(client_id)
        .is_some_and(|handle| Arc::ptr_eq(&handle.event_notify, event_notify));
    if is_same_conn {
        clients.remove(client_id);
        tracing::debug!(%client_id, conn_id, count = clients.len(), "client removed");
        state.engine.disconnect_client(client_id);
    } else {
        tracing::debug!(
            %client_id,
            conn_id,
            "skipping disconnect cleanup for superseded connection"
        );
    }
}
