//! End-to-end `sage-host` daemon wire-turbo contracts (`perf/remote-wire-turbo`, Section 8.2):
//! 1. Loopback TLS WSS + `SharedComputer` + `TailscaleWssTransport` + `RemoteHostSession`:
//!    plain-JSON `Hello`/`HelloAck`, `Bootstrap` raw-DEFLATE `framed < logical * 0.5`, and
//!    binary `Message::Binary` `TunnelData`/`TerminalData` with `framed <= logical + parts * 17`.
//! 2. `stdio_proxy::relay_streams` over 150 ms RTT `ShapedDuplex`: binary `TunnelData` saves
//!    >=20% proxy wire bytes vs legacy JSON, and legacy clients complete RPC + tunnel fallback.
//! 3. Simultaneous turbo + legacy clients on one `SharedComputer`: `SetShownChats` + scoped
//!    `ChatStreamDelta` + reconnect clean replay produce zero `SequenceGap` / `Resync`.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener as StdTcpListener, TcpStream as StdTcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rcgen::generate_simple_self_signed;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sage_host::ipc::{connect_local, read_raw_packet, read_wire_frame, write_wire_frame};
use sage_host::pair::create_pairing_code;
use sage_host::share::SharedComputer;
use sage_host::stdio_proxy::{ProxyRelayStats, relay_streams};
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::{ChatStreamDelta, ChatStreamDeltaKind, HostEvent};
use sage_host_protocol::frame::{
    ClientCapabilities, FRAME_PART_PREFIX, MAX_UPLOAD_FRAME_BYTES, PROTOCOL_VERSION, RpcLane,
    WireFrame,
};
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{HostConnectionState, RouteKind, SshTarget};
use sage_host_protocol::rpc::{HostRequest, HostResponse, TerminalOpRequest, TerminalOpResponse};
use sage_host_protocol::wire_turbo::{WireCodecConfig, is_turbo_tag, push_stream_packet};
use sage_host_runtime::backend::{HostBackend, HostRunMode, TerminalStreamEvent};
use sage_host_runtime::local_engine::LocalHostEngine;
use sage_remote_transport::TransportError;
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig, SessionOptions};
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_remote_transport::tailscale_transport::{
    CredentialStore, TailscaleWssTransport, TlsClientOptions, pair_with_host,
};
use sage_remote_transport::wire_metrics::{
    ShapedLinkProfile, WireMetricsRecorder, shaped_duplex_pair,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::runtime::Builder;
use tokio::task::AbortHandle;
use uuid::Uuid;

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("sage-turbo-daemon-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn session_cfg(client_id: &str, host_id: HostInstanceId) -> SessionConfig {
    SessionConfig {
        client_id: client_id.to_owned(),
        client_version: env!("CARGO_PKG_VERSION").into(),
        expected_host_id: Some(host_id),
        auth_proof: None,
    }
}

async fn read_plain_frame<R: AsyncRead + Unpin>(
    io: &mut R,
    asm: &mut FramePartAssembler,
) -> WireFrame {
    loop {
        let pkt = read_raw_packet(io, MAX_UPLOAD_FRAME_BYTES)
            .await
            .unwrap()
            .expect("EOF");
        assert!(!is_turbo_tag(pkt[0]) && (pkt[0] == b'{' || pkt[0] == FRAME_PART_PREFIX));
        if let Some((f, _)) =
            push_stream_packet(asm, &pkt, 4, WireCodecConfig::handshake(true)).unwrap()
        {
            return f;
        }
    }
}

async fn legacy_handshake<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    asm: &mut FramePartAssembler,
    client_id: &str,
) {
    let hello = WireFrame::Hello {
        protocol_version: PROTOCOL_VERSION,
        client_id: client_id.to_owned(),
        client_version: "0.1.0".into(),
        client_capabilities: ClientCapabilities {
            frame_parts_48k: true,
            ..Default::default()
        },
        last_event_log_id: None,
        last_event_seq: 0,
        auth_proof: None,
    };
    write_wire_frame(io, &hello, true).await.unwrap();
    assert!(matches!(
        read_plain_frame(io, asm).await,
        WireFrame::HelloAck { .. }
    ));
}

async fn legacy_rpc<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    asm: &mut FramePartAssembler,
    req_id: u64,
    lane: RpcLane,
    payload: HostRequest,
) -> HostResponse {
    write_wire_frame(io, &WireFrame::rpc_request(req_id, lane, payload), true)
        .await
        .unwrap();
    loop {
        if let WireFrame::RpcResponse {
            req_id: id, result, ..
        } = read_plain_frame(io, asm).await
            && id == req_id
        {
            return result.unwrap();
        }
    }
}

async fn echo_through_tunnel(s: &RemoteHostSession, cid: &str, port: u16, payload: &[u8]) {
    let mut tunnel = s.open_loopback_tunnel(cid, port).await.unwrap();
    tunnel.write_all(payload).await.unwrap();
    tunnel.flush().await.unwrap();
    let mut echoed = vec![0_u8; payload.len()];
    tunnel.read_exact(&mut echoed).await.unwrap();
    assert_eq!(echoed, payload);
}

fn spawn_tls_bridge(upstream: SocketAddr, host: &str) -> (SocketAddr, Arc<rustls::RootCertStore>) {
    let cert = generate_simple_self_signed(vec![host.to_owned()]).unwrap();
    let cert_der: CertificateDer<'static> = cert.cert.der().clone();
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert_der.clone()).unwrap();
    let cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .unwrap(),
    );
    let listener = StdTcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        while let Ok((mut tcp_in, _)) = listener.accept() {
            let cfg = Arc::clone(&cfg);
            std::thread::spawn(move || {
                let Ok(mut conn) = rustls::ServerConnection::new(cfg) else {
                    return;
                };
                if conn.complete_io(&mut tcp_in).is_err() {
                    return;
                }
                let Ok(mut up) = StdTcpStream::connect(upstream) else {
                    return;
                };
                let _ = tcp_in.set_nonblocking(true);
                let _ = up.set_nonblocking(true);
                let (mut tls, mut buf) =
                    (rustls::Stream::new(&mut conn, &mut tcp_in), [0_u8; 16_384]);
                loop {
                    let mut moved = false;
                    match tls.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let _ = up.write_all(&buf[..n]);
                            let _ = up.flush();
                            moved = true;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => break,
                    }
                    match up.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if tls.write_all(&buf[..n]).is_err() || tls.flush().is_err() {
                                break;
                            }
                            moved = true;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => break,
                    }
                    if !moved {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            });
        }
    });
    (addr, Arc::new(roots))
}

async fn spawn_echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0_u8; 16_384];
                while let Ok(n) = sock.read(&mut buf).await {
                    if n == 0 || sock.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    port
}

struct WssConnector {
    wss_url: String,
    token: String,
    tls: TlsClientOptions,
}
impl TransportConnector for WssConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let (wss_url, token, tls) = (self.wss_url.clone(), self.token.clone(), self.tls.clone());
        Box::pin(async move {
            let (r, w) = TailscaleWssTransport::connect(&wss_url, &token, &tls).await?;
            Ok(WireTransportStream {
                reader: Box::new(r),
                writer: Box::new(w),
                route: RouteKind::TailscaleServeWss { url: wss_url },
                guard: None,
                sign_in: None,
            })
        })
    }
}

struct ShapedProxyConnector {
    profile: PathBuf,
    link: ShapedLinkProfile,
    stats: Option<Arc<ProxyRelayStats>>,
    active: Arc<Mutex<Vec<AbortHandle>>>,
}
impl ShapedProxyConnector {
    fn new(profile: PathBuf, link: ShapedLinkProfile, stats: Option<Arc<ProxyRelayStats>>) -> Self {
        Self {
            profile,
            link,
            stats,
            active: Arc::new(Mutex::new(Vec::new())),
        }
    }
    fn cut(&self) {
        for h in self.active.lock().unwrap().drain(..) {
            h.abort();
        }
    }
}
impl TransportConnector for ShapedProxyConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let (profile, link, stats, active) = (
            self.profile.clone(),
            self.link,
            self.stats.clone(),
            Arc::clone(&self.active),
        );
        Box::pin(async move {
            let ipc = connect_local(&profile).await.map_err(|e| {
                TransportError::Connect(sage_host_protocol::route::HostConnectError::Transport(
                    e.to_string(),
                ))
            })?;
            let (client_end, proxy_end) = shaped_duplex_pair(link);
            let ((pr, pw), (ir, iw)) = (tokio::io::split(proxy_end), tokio::io::split(ipc));
            let abort = tokio::spawn(async move {
                let _ = relay_streams(pr, pw, ir, iw, 4 * 1024 * 1024, stats.as_deref()).await;
            })
            .abort_handle();
            active.lock().unwrap().push(abort);
            let (cr, cw) = tokio::io::split(client_end);
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(cr)),
                writer: Box::new(LengthPrefixedWriter(cw)),
                route: RouteKind::DirectSsh {
                    target: SshTarget {
                        user: None,
                        host: "proxy-turbo.local".into(),
                        port: None,
                        identity_file: None,
                        proxy_jump: None,
                    },
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

#[test]
fn daemon_wire_turbo_wss_deflate_ssh_proxy_binary_legacy_fallback_and_replay_isolation() {
    let dir = TempDir::new();
    let (profile, ws) = (dir.0.join("profile"), dir.0.join("ws"));
    std::fs::create_dir_all(&ws).unwrap();
    let engine =
        Arc::new(LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap());
    let project_id = engine.create_project(&ws).unwrap().project.unwrap().id;
    let chat_id = (0..32)
        .map(|_| engine.create_chat(&project_id).unwrap())
        .collect::<Vec<_>>()
        .remove(0);
    let payload: Vec<u8> = (0..32_768_usize).map(|i| (i * 13 % 251) as u8).collect();
    let host_id = engine.host_instance_id();

    let rt = Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let shared = SharedComputer::start(Arc::clone(&engine)).await.unwrap();
        let echo_port = spawn_echo_server().await;

        // Contract 1: WSS deflate (<50% Bootstrap), plain-JSON Hello/HelloAck, binary TunnelData & TerminalData.
        let (tls_addr, roots) = spawn_tls_bridge(
            SocketAddr::from((Ipv4Addr::LOCALHOST, shared.local_port())),
            "turbo.tailnet.ts.net",
        );
        let tls = TlsClientOptions {
            custom_roots: Some(roots),
            connect_addr: Some(tls_addr),
        };
        let wss_url = format!("wss://turbo.tailnet.ts.net:{}", tls_addr.port());
        let cred = pair_with_host(
            &wss_url,
            &create_pairing_code(&profile).unwrap().code,
            "turbo",
            &CredentialStore::in_dir(dir.0.join("creds")),
            &tls,
        )
        .await
        .unwrap();
        let metrics = Arc::new(WireMetricsRecorder::new());
        let wss = RemoteHostSession::connect_once_with_options(
            Arc::new(WssConnector {
                wss_url,
                token: cred.token,
                tls,
            }),
            session_cfg("wss-turbo", host_id),
            SessionOptions::default().with_wire_metrics(Arc::clone(&metrics)),
        )
        .await
        .unwrap();
        let caps = wss.capabilities();
        assert!(caps.frame_compression && caps.binary_stream_frames && caps.chat_stream_delta);
        let hs = metrics.snapshot();
        assert_eq!(
            hs.by_frame_kind["hello"].framed,
            hs.by_frame_kind["hello"].logical
        );
        assert_eq!(
            hs.by_frame_kind["helloAck"].framed,
            hs.by_frame_kind["helloAck"].logical
        );

        metrics.reset();
        assert!(matches!(
            wss.call("wss-turbo", HostRequest::Bootstrap).await.unwrap(),
            HostResponse::Bootstrap(_)
        ));
        let boot_rx = metrics.snapshot().rx;
        assert!(
            boot_rx.logical >= 4096 && boot_rx.framed * 2 < boot_rx.logical,
            "{boot_rx:?}"
        );

        metrics.reset();
        echo_through_tunnel(&wss, "wss-turbo", echo_port, &payload).await;
        let td = metrics.snapshot().by_frame_kind["tunnelData"].clone();
        assert!(
            td.logical >= (payload.len() * 2) as u64 && td.framed <= td.logical + td.parts * 17,
            "{td:?}"
        );

        metrics.reset();
        let HostResponse::TerminalOp(TerminalOpResponse::Opened { handle, .. }) = wss
            .call(
                "wss-turbo",
                HostRequest::TerminalOp(TerminalOpRequest::Open {
                    project_id: project_id.clone(),
                    cwd: None,
                    cols: 80,
                    rows: 24,
                    initial_command: None,
                }),
            )
            .await
            .unwrap()
        else {
            panic!("expected Opened")
        };
        let mut term_rx = wss.subscribe_terminal(handle).unwrap();
        let _ = wss
            .call(
                "wss-turbo",
                HostRequest::TerminalOp(TerminalOpRequest::WriteBatch {
                    handle,
                    seq: 1,
                    data: b"echo SAGE_WSS_TURBO_TERM\n".to_vec(),
                }),
            )
            .await
            .unwrap();
        let mut out = String::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !out.contains("SAGE_WSS_TURBO_TERM") {
                if let Ok(TerminalStreamEvent::Data { chunk, .. }) = term_rx.recv().await {
                    out.push_str(&String::from_utf8_lossy(&chunk));
                }
            }
        })
        .await
        .expect("WSS terminal output timed out");
        let term = metrics.snapshot().by_frame_kind["terminalData"].clone();
        assert!(
            term.logical > 0 && term.framed <= term.logical + term.parts * 17,
            "{term:?}"
        );
        let _ = wss
            .call(
                "wss-turbo",
                HostRequest::TerminalOp(TerminalOpRequest::Close { handle }),
            )
            .await;
        wss.shutdown();

        // Contract 2: stdio_proxy::relay_streams over 150ms RTT ShapedDuplex + legacy JSON fallback.
        let link = ShapedLinkProfile::ssh_simulated(150, 50);
        let turbo_stats = Arc::new(ProxyRelayStats::default());
        let turbo_conn = Arc::new(ShapedProxyConnector::new(
            profile.clone(),
            link,
            Some(Arc::clone(&turbo_stats)),
        ));
        let turbo_ssh = RemoteHostSession::connect_once(
            Arc::clone(&turbo_conn) as Arc<dyn TransportConnector>,
            session_cfg("proxy-turbo", host_id),
        )
        .await
        .unwrap();
        echo_through_tunnel(&turbo_ssh, "proxy-turbo", echo_port, &payload).await;
        turbo_ssh.shutdown();
        turbo_conn.cut();
        let turbo_snap = turbo_stats.snapshot();

        let legacy_stats = Arc::new(ProxyRelayStats::default());
        let ipc = connect_local(&profile).await.unwrap();
        let (mut leg_io, proxy_end) = shaped_duplex_pair(link);
        let ((pr, pw), (ir, iw)) = (tokio::io::split(proxy_end), tokio::io::split(ipc));
        let leg_stats_c = Arc::clone(&legacy_stats);
        let proxy_task = tokio::spawn(async move {
            let _ = relay_streams(pr, pw, ir, iw, 4 * 1024 * 1024, Some(&leg_stats_c)).await;
        });
        let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        legacy_handshake(&mut leg_io, &mut asm, "proxy-legacy").await;
        assert!(matches!(
            legacy_rpc(
                &mut leg_io,
                &mut asm,
                1,
                RpcLane::Control,
                HostRequest::HostStatus
            )
            .await,
            HostResponse::HostStatus(_)
        ));
        let HostResponse::TunnelOpened { tunnel_id: tid } = legacy_rpc(
            &mut leg_io,
            &mut asm,
            2,
            RpcLane::Data,
            HostRequest::OpenTunnel {
                target_host: "127.0.0.1".into(),
                target_port: echo_port,
            },
        )
        .await
        else {
            panic!("expected TunnelOpened")
        };
        for (idx, chunk) in payload.chunks(16_384).enumerate() {
            let f = WireFrame::TunnelData {
                tunnel_id: tid,
                stream_seq: (idx + 1) as u64,
                chunk: chunk.to_vec(),
            };
            write_wire_frame(&mut leg_io, &f, true).await.unwrap();
        }
        let mut leg_echo = Vec::with_capacity(payload.len());
        while leg_echo.len() < payload.len() {
            if let WireFrame::TunnelData {
                tunnel_id, chunk, ..
            } = read_plain_frame(&mut leg_io, &mut asm).await
                && tunnel_id == tid
            {
                leg_echo.extend_from_slice(&chunk);
            }
        }
        assert_eq!(leg_echo, payload);
        drop(leg_io);
        proxy_task.abort();
        let leg_snap = legacy_stats.snapshot();
        assert!(
            turbo_snap.c2s_framed_bytes * 100 < leg_snap.c2s_framed_bytes * 80
                && turbo_snap.s2c_framed_bytes * 100 < leg_snap.s2c_framed_bytes * 80,
            "binary proxy framing must save >=20%: turbo={turbo_snap:?}, legacy={leg_snap:?}"
        );

        // Contract 3: Simultaneous turbo + legacy clients with scoped ChatStreamDelta & clean replay.
        let iso_conn = Arc::new(ShapedProxyConnector::new(
            profile.clone(),
            ShapedLinkProfile::local_ipc(),
            None,
        ));
        let iso_turbo = RemoteHostSession::connect_once(
            Arc::clone(&iso_conn) as Arc<dyn TransportConnector>,
            session_cfg("iso-turbo", host_id),
        )
        .await
        .unwrap();
        let mut turbo_ev = iso_turbo.subscribe();
        let resyncs_after_connect = iso_turbo.replay_stats().resyncs_emitted;
        assert!(matches!(
            iso_turbo
                .call(
                    "iso-turbo",
                    HostRequest::SetShownChats {
                        chat_ids: vec![chat_id.clone()]
                    }
                )
                .await
                .unwrap(),
            HostResponse::Ack
        ));

        let mut iso_legacy = connect_local(&profile).await.unwrap();
        let mut leg_asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        legacy_handshake(&mut iso_legacy, &mut leg_asm, "iso-legacy").await;
        assert!(matches!(
            legacy_rpc(
                &mut iso_legacy,
                &mut leg_asm,
                1,
                RpcLane::Control,
                HostRequest::SetShownChats {
                    chat_ids: vec![chat_id.clone()]
                }
            )
            .await,
            HostResponse::Ack
        ));

        engine.emit(HostEvent::ChatStreamDelta(ChatStreamDelta {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            turn_id: "t1".into(),
            item_id: "i1".into(),
            delta_kind: ChatStreamDeltaKind::AssistantText,
            base_revision: 1,
            item_revision: 2,
            projection_revision: 2,
            base_byte_len: Some(4),
            delta_text: " delta".into(),
        }));
        engine.emit(HostEvent::ProjectionChanged {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            projection_revision: Some(2),
            text_delta_only: true,
        });
        engine.emit(HostEvent::CommandsChanged);

        let (mut saw_delta, mut saw_resync) = (false, false);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let ev = turbo_ev.recv().await.unwrap();
                match ev.event {
                    HostEvent::ChatStreamDelta(_) => {
                        assert_eq!(ev.seq, 0);
                        saw_delta = true;
                    }
                    HostEvent::Resync => saw_resync = true,
                    HostEvent::CommandsChanged => break,
                    _ => {}
                }
            }
        })
        .await
        .expect("turbo events timed out");
        assert!(saw_delta && !saw_resync);

        let (mut leg_delta, mut leg_resync, mut leg_proj) = (false, false, false);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(WireFrame::Event { event, .. }) =
                    read_wire_frame(&mut iso_legacy, &mut leg_asm)
                        .await
                        .unwrap()
                {
                    match event {
                        HostEvent::ChatStreamDelta(_) => leg_delta = true,
                        HostEvent::Resync => leg_resync = true,
                        HostEvent::ProjectionChanged {
                            projection_revision,
                            text_delta_only,
                            ..
                        } => {
                            assert!(projection_revision.is_none() && !text_delta_only);
                            leg_proj = true;
                        }
                        HostEvent::CommandsChanged => break,
                        _ => {}
                    }
                }
            }
        })
        .await
        .expect("legacy events timed out");
        assert!(!leg_delta && !leg_resync && leg_proj);

        let clean_before = iso_turbo.replay_stats().clean_replays;
        iso_conn.cut();
        engine.emit(HostEvent::CommandsChanged);
        engine.emit(HostEvent::projection_changed(
            project_id.as_str(),
            chat_id.as_str(),
        ));
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            iso_turbo.check_connection();
            if matches!(
                iso_turbo.connection_state(),
                HostConnectionState::Connected { .. }
            ) && iso_turbo.replay_stats().clean_replays > clean_before
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(iso_turbo.replay_stats().clean_replays > clean_before);
        assert_eq!(
            iso_turbo.replay_stats().resyncs_emitted,
            resyncs_after_connect
        );
        assert!(!iso_turbo.needs_resync_after_connect());

        iso_turbo.shutdown();
        drop(iso_legacy);
        shared.stop().await;
    });
}
