//! Black-box wire-turbo transport contracts (`perf/remote-wire-turbo`):
//! 1. SSH/IPC binary `TerminalData`/`TunnelData` round-trip, >=22% wire-byte savings vs legacy
//!    JSON, and fail-closed rejection + assembler recovery when unnegotiated.
//! 2. `RemoteHostSession` capability negotiation, immediate `hello_rtt` seeding, legacy-host
//!    plain-JSON fallback, and gap-free `ReplayTracker` handling of `seq = 0` `ChatStreamDelta`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use sage_host_protocol::codec::{CodecError, FramePartAssembler};
use sage_host_protocol::event::{ChatStreamDelta, ChatStreamDeltaKind, HostEvent};
use sage_host_protocol::frame::{
    ClientCapabilities, HostCapabilities, MAX_UPLOAD_FRAME_BYTES, PROTOCOL_VERSION, WireFrame,
};
use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind, RemoteServerKind};
use sage_host_protocol::route::{HostConnectionState, RouteKind, SshTarget};
use sage_host_protocol::rpc::{HostRequest, HostResponse};
use sage_host_protocol::wire_turbo::WireCodecConfig;
use sage_remote_transport::TransportError;
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig, SessionOptions};
use sage_remote_transport::session_replay::{ReconnectReplayStatus, ReplayTracker};
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
    read_ssh_wire_frame_configured, write_ssh_wire_frame_configured,
};
use sage_remote_transport::ssh_transport::{read_ssh_wire_frame, write_ssh_wire_frame};
use sage_remote_transport::wire_metrics::{
    ShapedLinkProfile, WireMetricsRecorder, shaped_duplex_pair,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

#[tokio::test]
async fn ssh_wire_binary_stream_round_trip_savings_and_fail_closed_guard() {
    let bin_cfg = WireCodecConfig {
        allow_48k_parts: true,
        allow_deflate: false,
        allow_binary_streams: true,
    };
    let leg_cfg = WireCodecConfig::handshake(true);
    let raw_16k: Vec<u8> = (0..16_384_usize).map(|i| (i % 251) as u8).collect();
    let cases = [
        (
            "term-1b",
            WireFrame::TerminalData {
                handle: 7,
                stream_seq: 1,
                chunk: vec![0x7f],
            },
            1,
            false,
        ),
        (
            "term-16k",
            WireFrame::TerminalData {
                handle: 7,
                stream_seq: 2,
                chunk: raw_16k.clone(),
            },
            16_384,
            true,
        ),
        (
            "tun-eof",
            WireFrame::TunnelData {
                tunnel_id: 9,
                stream_seq: 1,
                chunk: Vec::new(),
            },
            0,
            false,
        ),
        (
            "tun-16k",
            WireFrame::TunnelData {
                tunnel_id: 9,
                stream_seq: 2,
                chunk: raw_16k,
            },
            16_384,
            true,
        ),
    ];
    for (label, frame, chunk_len, check_savings) in cases {
        let (mut tx, mut rx) = tokio::io::duplex(64 * 1024);
        let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        let f_tx = frame.clone();
        let w = tokio::spawn(async move {
            write_ssh_wire_frame_configured(&mut tx, &f_tx, bin_cfg)
                .await
                .unwrap()
        });
        let (dec, rx_s) = read_ssh_wire_frame_configured(&mut rx, &mut asm, bin_cfg)
            .await
            .unwrap()
            .unwrap();
        let tx_s = w.await.unwrap();
        assert_eq!(dec, frame, "{label}");
        assert_eq!(
            (tx_s.logical, tx_s.framed),
            (chunk_len as u64, (chunk_len + 21) as u64),
            "{label}"
        );
        assert_eq!(rx_s, tx_s, "{label}");

        if check_savings {
            let (mut ltx, mut lrx) = tokio::io::duplex(64 * 1024);
            let mut lasm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
            let f_leg = frame.clone();
            let lw = tokio::spawn(async move {
                write_ssh_wire_frame_configured(&mut ltx, &f_leg, leg_cfg)
                    .await
                    .unwrap()
            });
            let (ldec, _) = read_ssh_wire_frame_configured(&mut lrx, &mut lasm, leg_cfg)
                .await
                .unwrap()
                .unwrap();
            let leg_s = lw.await.unwrap();
            assert_eq!(ldec, frame, "{label} legacy");
            assert!(
                tx_s.framed * 100 < leg_s.framed * 78,
                "{label}: {tx_s:?} vs {leg_s:?}"
            );
        }
    }

    let (mut tx, mut rx) = tokio::io::duplex(4096);
    let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
    let w = tokio::spawn(async move {
        let bin = WireFrame::TerminalData {
            handle: 1,
            stream_seq: 1,
            chunk: b"raw".to_vec(),
        };
        write_ssh_wire_frame_configured(&mut tx, &bin, bin_cfg)
            .await
            .unwrap();
        write_ssh_wire_frame_configured(&mut tx, &WireFrame::Ping { nonce: 77 }, leg_cfg)
            .await
            .unwrap();
    });
    let err = read_ssh_wire_frame_configured(&mut rx, &mut asm, leg_cfg)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        TransportError::Codec(CodecError::InvalidFramePart)
    ));
    let (ok, _) = read_ssh_wire_frame_configured(&mut rx, &mut asm, leg_cfg)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ok, WireFrame::Ping { nonce: 77 });
    w.await.unwrap();
}

struct EchoTunnelServer {
    host_id: HostInstanceId,
    turbo: bool,
    seen_caps: Arc<Mutex<Option<ClientCapabilities>>>,
    plain_hello: Arc<AtomicBool>,
}

impl TransportConnector for EchoTunnelServer {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let (host_id, turbo) = (self.host_id, self.turbo);
        let (seen_caps, plain_hello) = (Arc::clone(&self.seen_caps), Arc::clone(&self.plain_hello));
        Box::pin(async move {
            let (client_io, server_io) = shaped_duplex_pair(ShapedLinkProfile::local_ipc());
            let (mut sr, mut sw) = tokio::io::split(server_io);
            tokio::spawn(async move {
                let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
                let Some(WireFrame::Hello {
                    client_capabilities,
                    ..
                }) = read_ssh_wire_frame(&mut sr, &mut asm).await.ok().flatten()
                else {
                    return;
                };
                plain_hello.store(true, Ordering::Release);
                *seen_caps.lock().unwrap() = Some(client_capabilities);
                let host_caps = HostCapabilities {
                    frame_parts_48k: true,
                    port_forward_tunnel: true,
                    frame_compression: turbo,
                    binary_stream_frames: turbo,
                    chat_stream_delta: turbo,
                    ..HostCapabilities::default()
                };
                let ack = WireFrame::HelloAck {
                    protocol_version: PROTOCOL_VERSION,
                    host_id,
                    event_log_id: Uuid::new_v4(),
                    host_name: "turbo-test".into(),
                    os: RemoteOsKind::Linux,
                    arch: RemoteArch::X86_64,
                    always_on: true,
                    daemon_owned_by_us: true,
                    host_version: "0.2.0".into(),
                    daemon_pid: 99,
                    remote_server_kind: RemoteServerKind::Daemon,
                    capabilities: host_caps,
                    resume_event_seq: 0,
                    replay_available: true,
                };
                let _ = write_ssh_wire_frame(&mut sw, &ack, true).await;
                let cfg = WireCodecConfig::negotiate(client_capabilities, host_caps, false);
                let mut seq = 0_u64;
                while let Ok(Some((frame, _))) =
                    read_ssh_wire_frame_configured(&mut sr, &mut asm, cfg).await
                {
                    match frame {
                        WireFrame::RpcRequest {
                            req_id,
                            payload: HostRequest::OpenTunnel { .. },
                            ..
                        } => {
                            let r = WireFrame::rpc_response(
                                req_id,
                                Ok(HostResponse::TunnelOpened { tunnel_id: 1 }),
                            );
                            let _ = write_ssh_wire_frame_configured(&mut sw, &r, cfg).await;
                        }
                        WireFrame::TunnelData {
                            tunnel_id, chunk, ..
                        } => {
                            seq += 1;
                            let f = WireFrame::TunnelData {
                                tunnel_id,
                                stream_seq: seq,
                                chunk,
                            };
                            let _ = write_ssh_wire_frame_configured(&mut sw, &f, cfg).await;
                        }
                        _ => {}
                    }
                }
            });
            let (cr, cw) = tokio::io::split(client_io);
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(cr)),
                writer: Box::new(LengthPrefixedWriter(cw)),
                route: RouteKind::DirectSsh {
                    target: SshTarget {
                        user: None,
                        host: "turbo.local".into(),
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

#[tokio::test]
async fn session_negotiates_wire_turbo_seeds_rtt_falls_back_for_legacy_and_keeps_replay_gapless() {
    let payload: Vec<u8> = (0..16_384_usize).map(|i| (i * 7 % 256) as u8).collect();
    for turbo in [true, false] {
        let host_id = HostInstanceId::new();
        let server = Arc::new(EchoTunnelServer {
            host_id,
            turbo,
            seen_caps: Arc::new(Mutex::new(None)),
            plain_hello: Arc::new(AtomicBool::new(false)),
        });
        let metrics = Arc::new(WireMetricsRecorder::new());
        let session = RemoteHostSession::connect_once_with_options(
            Arc::clone(&server) as Arc<dyn TransportConnector>,
            SessionConfig {
                client_id: format!("c-{turbo}"),
                client_version: "0.2.0".into(),
                expected_host_id: Some(host_id),
                auth_proof: None,
            },
            SessionOptions::default().with_wire_metrics(Arc::clone(&metrics)),
        )
        .await
        .expect("connect session");

        assert!(server.plain_hello.load(Ordering::Acquire));
        let caps = server.seen_caps.lock().unwrap().expect("hello caps");
        assert!(caps.frame_compression && caps.binary_stream_frames && caps.chat_stream_delta);
        assert!(matches!(
            session.connection_state(),
            HostConnectionState::Connected { rtt_ms: Some(ms), .. } if ms >= 1
        ));

        let mut stream = session.open_loopback_tunnel("client", 8080).await.unwrap();
        stream.write_all(&payload).await.unwrap();
        stream.flush().await.unwrap();
        let mut echoed = vec![0_u8; payload.len()];
        stream.read_exact(&mut echoed).await.unwrap();
        assert_eq!(echoed, payload);

        let td = metrics.snapshot().by_frame_kind["tunnelData"].clone();
        if turbo {
            assert_eq!(td.logical, (payload.len() * 2) as u64);
            assert!(td.framed <= td.logical + td.parts * 21, "{td:?}");
        } else {
            assert!(td.logical > (payload.len() * 2) as u64 * 125 / 100 && td.framed > td.logical);
        }
        session.shutdown();
    }

    let log = Uuid::new_v4();
    let mut tracker = ReplayTracker::new();
    assert!(!tracker.on_handshake(log, 0, true).1);
    assert_eq!(
        tracker
            .on_event(log, 1, HostEvent::projection_changed("p1", "c1"))
            .len(),
        1
    );
    let delta = HostEvent::ChatStreamDelta(ChatStreamDelta {
        project_id: "p1".into(),
        chat_id: "c1".into(),
        turn_id: "t1".into(),
        item_id: "i1".into(),
        delta_kind: ChatStreamDeltaKind::AssistantText,
        base_revision: 1,
        item_revision: 2,
        projection_revision: 2,
        base_byte_len: Some(5),
        delta_text: " world".into(),
    });
    let out = tracker.on_event(log, 0, delta);
    assert_eq!((out.len(), out[0].seq, tracker.last_event_seq()), (1, 0, 1));
    assert_eq!(
        tracker
            .on_event(log, 2, HostEvent::projection_changed("p1", "c1"))
            .len(),
        1
    );
    let (status, reconn_resync) = tracker.on_handshake(log, 3, true);
    assert!(!reconn_resync);
    assert!(matches!(
        status,
        ReconnectReplayStatus::CleanReplay {
            resumed_from_seq: 2,
            target_seq: 3
        }
    ));
    assert_eq!(
        tracker.on_event(log, 3, HostEvent::CommandsChanged).len(),
        1
    );
    assert_eq!(
        (
            tracker.stats().resyncs_emitted,
            tracker.stats().clean_replays
        ),
        (0, 1)
    );
}
