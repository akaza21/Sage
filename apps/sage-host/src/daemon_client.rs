//! Client stream handling (local IPC + Tailscale loopback WS) and daemon RPC execution.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use sage_host_protocol::codec::{
    CodecError, FramePartAssembler, decode_frame_bytes, split_frame_parts, validate_frame_len,
};
use sage_host_protocol::frame::{
    HostCapabilities, MAX_UPLOAD_FRAME_BYTES, PING_TIMEOUT_MS, PROTOCOL_VERSION,
    SOCKET_FRAME_PART_BYTES, WireFrame,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadHalf, WriteHalf};
use tokio::sync::{Notify, mpsc, watch};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use crate::daemon_queue::{
    CONTROL_CHANNEL_CAP, ClientEventQueue, ClientHandle, DATA_CHANNEL_CAP, DaemonState,
    HandshakeGuard, REPLY_CHANNEL_CAP,
};
use crate::daemon_rpc::{InFlightRpcs, cancel_all_rpcs, cancel_rpc_request, dispatch_rpc_request};
use crate::daemon_tunnels::ClientTunnels;
use crate::ipc::{LocalStream, read_wire_frame, write_wire_frame};

static NEXT_CONN_ID: AtomicU64 = AtomicU64::new(1);
const CLIENT_READ_TIMEOUT: Duration = Duration::from_millis(PING_TIMEOUT_MS * 2);
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(15);

enum ClientReader<S> {
    Local(ReadHalf<LocalStream>),
    Ws(SplitStream<WebSocketStream<S>>),
}

enum ClientWriter<S> {
    Local(WriteHalf<LocalStream>),
    Ws(SplitSink<WebSocketStream<S>, Message>),
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> ClientReader<S> {
    async fn read_frame(
        &mut self,
        assembler: &mut FramePartAssembler,
    ) -> Result<Option<WireFrame>, ()> {
        let fut = async {
            match self {
                Self::Local(r) => read_wire_frame(r, assembler).await.map_err(|_| ()),
                Self::Ws(ws) => read_ws_frame(ws, assembler).await,
            }
        };
        tokio::time::timeout(CLIENT_READ_TIMEOUT, fut)
            .await
            .map_err(|_| ())?
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> ClientWriter<S> {
    async fn write_frame(&mut self, frame: &WireFrame, allow_48k: bool) -> Result<(), ()> {
        let fut = async {
            match self {
                Self::Local(w) => write_wire_frame(w, frame, allow_48k).await.map_err(|_| ()),
                Self::Ws(ws) => write_ws_frame(ws, frame, allow_48k).await,
            }
        };
        tokio::time::timeout(CLIENT_WRITE_TIMEOUT, fut)
            .await
            .map_err(|_| ())?
    }
}

async fn read_ws_frame<
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
>(
    ws: &mut S,
    assembler: &mut FramePartAssembler,
) -> Result<Option<WireFrame>, ()> {
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(text))) => {
                let Some(completed) = assembler.push_part(text.as_bytes()).map_err(|_| ())? else {
                    continue;
                };
                let frame =
                    decode_frame_bytes(&completed, MAX_UPLOAD_FRAME_BYTES).map_err(|_| ())?;
                validate_frame_len(
                    u32::try_from(completed.len()).unwrap_or(u32::MAX),
                    frame.max_frame_bytes(),
                )
                .map_err(|_| ())?;
                return Ok(Some(frame));
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Close(_))) | None => {
                return if assembler.is_in_progress() {
                    Err(())
                } else {
                    Ok(None)
                };
            }
            Some(Ok(Message::Binary(_) | Message::Frame(_))) | Some(Err(_)) => return Err(()),
        }
    }
}

async fn write_ws_frame<S: futures_util::Sink<Message> + Unpin>(
    ws: &mut S,
    frame: &WireFrame,
    allow_48k_parts: bool,
) -> Result<(), ()> {
    let json = serde_json::to_string(frame).map_err(|_| ())?;
    let max_bytes = frame.max_frame_bytes();
    if json.len() > max_bytes {
        return Err(());
    }
    if allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
        for part in split_frame_parts(&json).map_err(|_| ())? {
            let text = String::from_utf8(part)
                .map_err(|_| CodecError::InvalidUtf8)
                .map_err(|_| ())?;
            ws.send(Message::Text(text.into())).await.map_err(|_| ())?;
        }
    } else {
        ws.send(Message::Text(json.into())).await.map_err(|_| ())?;
    }
    Ok(())
}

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
    )
    .await;
}

pub(crate) async fn handle_ws_client<S>(
    state: Arc<DaemonState>,
    ws: WebSocketStream<S>,
    tailscale_serve: bool,
    handshake_guard: HandshakeGuard,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (w, r) = ws.split();
    serve_client(
        state,
        ClientReader::Ws(r),
        ClientWriter::Ws(w),
        tailscale_serve,
        handshake_guard,
    )
    .await;
}

async fn serve_client<S>(
    state: Arc<DaemonState>,
    mut reader: ClientReader<S>,
    mut writer: ClientWriter<S>,
    tailscale_serve: bool,
    handshake_guard: HandshakeGuard,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut assembler = FramePartAssembler::default();
    let Ok(Some(hello)) = reader.read_frame(&mut assembler).await else {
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
    if protocol_version != PROTOCOL_VERSION {
        return;
    }

    let event_log_id = state.engine.event_log_id();
    let conn_id = NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed);
    let event_queue = Arc::new(std::sync::Mutex::new(ClientEventQueue::new(event_log_id)));
    let event_notify = Arc::new(Notify::new());
    let (resume_event_seq, replay_available) = {
        // Hold `ring` then `clients` (same lock order as `dispatch_sequenced_event`) so no
        // event broadcast during handshake or `HelloAck` write can be lost.
        let ring = state.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let replay = if last_event_log_id == Some(event_log_id) {
            ring.replay_from(last_event_seq)
        } else {
            None
        };
        let replay_available = replay.is_some();
        let resume_seq = ring.latest_seq();
        if let Some(missed) = replay {
            let mut q = event_queue.lock().unwrap_or_else(PoisonError::into_inner);
            for ev in missed {
                q.push(ev);
            }
        }
        let mut clients = state.clients.lock().unwrap_or_else(PoisonError::into_inner);
        tracing::debug!(%client_id, conn_id, count = clients.len() + 1, "client connected");
        clients.insert(
            client_id.clone(),
            ClientHandle {
                events: Arc::clone(&event_queue),
                event_notify: Arc::clone(&event_notify),
            },
        );
        state.engine.connect_client(&client_id);
        drop(clients);
        drop(ring);
        (resume_seq, replay_available)
    };
    drop(handshake_guard);

    let ack = WireFrame::HelloAck {
        protocol_version: PROTOCOL_VERSION,
        host_id: state.engine.host_instance_id(),
        event_log_id,
        host_name: state.engine.host_name(),
        os: sage_host_runtime::current_os_kind(),
        arch: sage_host_runtime::current_arch(),
        always_on: state.engine.idle_exit_secs() == 0,
        daemon_owned_by_us: state.engine.daemon_owned_by_us(),
        host_version: env!("CARGO_PKG_VERSION").to_owned(),
        daemon_pid: std::process::id(),
        remote_server_kind: state.engine.server_kind(),
        capabilities: HostCapabilities {
            worktrees: true,
            port_forward_tunnel: true,
            tailscale_serve,
            frame_parts_48k: true,
            browser_mcp: true,
            prompt_attachment_upload: true,
        },
        resume_event_seq,
        replay_available,
    };
    let allow_48k = client_capabilities.frame_parts_48k;
    if writer.write_frame(&ack, allow_48k).await.is_err() {
        remove_client(&state, &client_id, conn_id, &event_notify);
        return;
    }
    event_notify.notify_one();

    let (control_tx, mut control_rx) = mpsc::channel::<WireFrame>(CONTROL_CHANNEL_CAP);
    let (reply_tx, mut reply_rx) = mpsc::channel::<WireFrame>(REPLY_CHANNEL_CAP);
    let (data_tx, mut data_rx) = mpsc::channel::<WireFrame>(DATA_CHANNEL_CAP);
    let (writer_closed_tx, mut writer_closed_rx) = watch::channel(false);

    let writer_queue = Arc::clone(&event_queue);
    let writer_notify = Arc::clone(&event_notify);
    let writer_task = tokio::spawn(async move {
        loop {
            let next_frame = tokio::select! {
                biased;
                Some(frame) = control_rx.recv() => Some(frame),
                Some(frame) = reply_rx.recv() => Some(frame),
                Some(frame) = data_rx.recv() => Some(frame),
                _ = writer_notify.notified() => {
                    let ev = writer_queue
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .pop();
                    if ev.is_some() {
                        writer_notify.notify_one();
                    }
                    ev.map(|seq_ev| WireFrame::Event {
                        event_log_id: seq_ev.event_log_id,
                        seq: seq_ev.seq,
                        event: seq_ev.event,
                    })
                }
                else => break,
            };
            let Some(frame) = next_frame else {
                continue;
            };
            if writer.write_frame(&frame, allow_48k).await.is_err() {
                break;
            }
        }
        let _ = writer_closed_tx.send(true);
    });

    let in_flight: InFlightRpcs = Arc::new(std::sync::Mutex::new(HashMap::new()));
    let tunnels = Arc::new(ClientTunnels::new());
    let mut next_rpc_seq = 1_u64;

    loop {
        let frame = tokio::select! {
            res = reader.read_frame(&mut assembler) => match res {
                Ok(Some(frame)) => frame,
                _ => break,
            },
            _ = writer_closed_rx.changed() => break,
        };
        match frame {
            WireFrame::Ping { nonce } => {
                let _ = control_tx.try_send(WireFrame::Pong { nonce });
            }
            WireFrame::TerminalCredit { handle, add_bytes } => {
                let _ = state.engine.add_terminal_credit(handle, add_bytes);
            }
            WireFrame::TunnelData {
                tunnel_id, chunk, ..
            } => tunnels.send_data(tunnel_id, chunk).await,
            WireFrame::TunnelCredit {
                tunnel_id,
                add_bytes,
            } => tunnels.add_credit(tunnel_id, add_bytes),
            WireFrame::RpcRequest {
                req_id,
                lane,
                payload,
            } => {
                dispatch_rpc_request(
                    &state,
                    &client_id,
                    &in_flight,
                    &tunnels,
                    &mut next_rpc_seq,
                    req_id,
                    lane,
                    payload,
                    &control_tx,
                    &reply_tx,
                    &data_tx,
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
    writer_task.abort();
    remove_client(&state, &client_id, conn_id, &event_notify);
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
