//! Routing, deduplication, session mux, askpass, ssh_config, and Tailscale
//! discovery contracts (Section 8.3 #11-#13 + mux/discovery invariants).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::frame::{
    HostCapabilities, MAX_IN_FLIGHT_RPCS, PROTOCOL_VERSION, WireFrame,
};
use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind, RemoteServerKind};
use sage_host_protocol::route::{HostConnectError, HostConnectionState, RouteKind, SshTarget};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError};
use sage_host_runtime::backend::HostBackend;
use sage_remote_transport::TransportError;
use sage_remote_transport::askpass::{
    ASKPASS_ADDR_ENV, ASKPASS_TOKEN_ENV, AskpassAnswer, AskpassBroker,
};
use sage_remote_transport::host_manager::{HandshakeHostInfo, HostManager};
use sage_remote_transport::route_manager::{RouteDialFuture, RouteDialer, RouteSelector};
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_remote_transport::session_wire::{
    LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_remote_transport::sign_in::{KnownAnswers, SignInPrompts};
use sage_remote_transport::ssh_config::parse_ssh_config_hosts;
use sage_remote_transport::ssh_transport::{read_ssh_wire_frame, write_ssh_wire_frame};
use sage_remote_transport::tailscale_discovery::{
    parse_tailscale_status_json, redact_tailscale_secrets, verify_tailscale_serve_target,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::runtime::Builder;
use tokio::sync::Notify;
use uuid::Uuid;
use zeroize::Zeroizing;

#[test]
fn host_manager_deduplicates_routes_by_instance_id_and_refuses_mismatch_or_loopback() {
    let mgr = HostManager::new();
    let host_a = HostInstanceId::new();
    let host_b = HostInstanceId::new();

    let ssh_route = RouteKind::DirectSsh {
        target: SshTarget::new(Some("dev".into()), "workstation.lan", None, None, None).unwrap(),
    };
    let ts_ssh_route = RouteKind::TailscaleSsh {
        target: SshTarget::new(
            Some("dev".into()),
            "workstation.tail.ts.net",
            None,
            None,
            None,
        )
        .unwrap(),
    };
    let wss_route = RouteKind::TailscaleServeWss {
        url: "wss://workstation.tail.ts.net".into(),
    };

    mgr.register_host_route(host_a, "workstation", ssh_route.clone())
        .unwrap();
    let merged = mgr
        .merge_on_handshake(HandshakeHostInfo {
            pending_key: None,
            expected_host_id: Some(host_a),
            ack_host_id: host_a,
            display_name: "workstation".into(),
            active_route: wss_route.clone(),
            os: RemoteOsKind::Linux,
            arch: RemoteArch::X86_64,
            always_on: true,
        })
        .unwrap();
    assert_eq!(mgr.list_hosts().len(), 1);
    assert_eq!(merged.routes, vec![wss_route.clone(), ssh_route.clone()]);

    // Identity mismatch aborts immediately.
    let mismatch = mgr.merge_on_handshake(HandshakeHostInfo {
        pending_key: None,
        expected_host_id: Some(host_a),
        ack_host_id: host_b,
        display_name: "evil".into(),
        active_route: ts_ssh_route.clone(),
        os: RemoteOsKind::Linux,
        arch: RemoteArch::X86_64,
        always_on: true,
    });
    assert_eq!(mismatch, Err(HostConnectError::HostIdentityMismatch));

    // Loopback routes are refused for remote hosts.
    let loopback_ssh = RouteKind::DirectSsh {
        target: SshTarget::new(None, "127.0.0.1", None, None, None).unwrap(),
    };
    assert_eq!(
        mgr.register_host_route(host_a, "bad", loopback_ssh),
        Err(HostConnectError::LoopbackRefused)
    );
    let selector = RouteSelector;
    assert_eq!(
        selector.order_routes(
            &[RouteKind::DirectSsh {
                target: SshTarget::new(None, "localhost", None, None, None).unwrap(),
            }],
            None
        ),
        Err(HostConnectError::LoopbackRefused)
    );
}

struct RacingDialer {
    dead_host: &'static str,
    returned_id: HostInstanceId,
}

impl RouteDialer<()> for RacingDialer {
    fn dial_route<'a>(&'a self, route: &'a RouteKind) -> RouteDialFuture<'a, (HostInstanceId, ())> {
        let id = self.returned_id;
        let dead = self.dead_host;
        Box::pin(async move {
            let is_dead = route.ssh_target().is_some_and(|t| t.host == dead);
            if is_dead {
                tokio::time::sleep(Duration::from_secs(5)).await;
                return Err(TransportError::Timeout);
            }
            Ok((id, ()))
        })
    }
}

#[test]
fn parallel_route_racing_ignores_hung_route_and_aborts_on_identity_mismatch() {
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let selector = RouteSelector;
        let expected = HostInstanceId::new();
        let dead = RouteKind::DirectSsh {
            target: SshTarget::new(None, "dead.lan", None, None, None).unwrap(),
        };
        let healthy = RouteKind::TailscaleSsh {
            target: SshTarget::new(None, "alive.tail.ts.net", None, None, None).unwrap(),
        };
        let (chosen, ack_id, _) = selector
            .race_connect(
                &[dead.clone(), healthy.clone()],
                Some(&dead),
                Some(expected),
                Arc::new(RacingDialer {
                    dead_host: "dead.lan",
                    returned_id: expected,
                }),
            )
            .await
            .expect("healthy route wins race without waiting 5s on hung route");
        assert_eq!(chosen, healthy);
        assert_eq!(ack_id, expected);

        let wrong_id = HostInstanceId::new();
        let err = selector
            .race_connect(
                &[healthy],
                None,
                Some(expected),
                Arc::new(RacingDialer {
                    dead_host: "dead.lan",
                    returned_id: wrong_id,
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(err, HostConnectError::HostIdentityMismatch);
    });
}

struct DuplexConnector {
    host_id: HostInstanceId,
    event_log_id: Uuid,
    hold_rpc: bool,
}

impl TransportConnector for DuplexConnector {
    fn connect(
        &self,
    ) -> sage_remote_transport::session_wire::BoxFuture<
        '_,
        Result<WireTransportStream, TransportError>,
    > {
        let host_id = self.host_id;
        let event_log_id = self.event_log_id;
        let hold_rpc = self.hold_rpc;
        Box::pin(async move {
            let (client_io, server_io) = tokio::io::duplex(256 * 1024);
            let (mut sr, mut sw) = tokio::io::split(server_io);
            tokio::spawn(async move {
                let mut asm = FramePartAssembler::default();
                let Some(WireFrame::Hello { .. }) =
                    read_ssh_wire_frame(&mut sr, &mut asm).await.ok().flatten()
                else {
                    return;
                };
                let ack = WireFrame::HelloAck {
                    protocol_version: PROTOCOL_VERSION,
                    host_id,
                    event_log_id,
                    host_name: "mux-test".into(),
                    os: RemoteOsKind::Linux,
                    arch: RemoteArch::X86_64,
                    always_on: true,
                    daemon_owned_by_us: true,
                    host_version: "0.1.0".into(),
                    daemon_pid: 1,
                    remote_server_kind: RemoteServerKind::Daemon,
                    capabilities: HostCapabilities::default(),
                    resume_event_seq: 0,
                    replay_available: true,
                };
                let _ = write_ssh_wire_frame(&mut sw, &ack, true).await;
                let mut held = Vec::new();
                while let Ok(Some(frame)) = read_ssh_wire_frame(&mut sr, &mut asm).await {
                    match frame {
                        WireFrame::Ping { nonce } => {
                            let _ = write_ssh_wire_frame(&mut sw, &WireFrame::Pong { nonce }, true)
                                .await;
                        }
                        WireFrame::RpcRequest { req_id, .. } => {
                            if hold_rpc {
                                held.push(req_id);
                            } else {
                                let resp = WireFrame::RpcResponse {
                                    req_id,
                                    result: Ok(HostResponse::Ack),
                                };
                                let _ = write_ssh_wire_frame(&mut sw, &resp, true).await;
                            }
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
                    target: SshTarget::new(None, "mux-host.lan", None, None, None).unwrap(),
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

#[test]
fn session_mux_enforces_64_in_flight_cap_askpass_token_and_config_discovery_caps() {
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let host_id = HostInstanceId::new();
        let sess = RemoteHostSession::connect_once(
            Arc::new(DuplexConnector {
                host_id,
                event_log_id: Uuid::new_v4(),
                hold_rpc: true,
            }),
            SessionConfig {
                client_id: "c1".into(),
                client_version: "0.1.0".into(),
                expected_host_id: Some(host_id),
                auth_proof: None,
            },
        )
        .await
        .unwrap();

        let mut tasks = Vec::new();
        for _ in 0..MAX_IN_FLIGHT_RPCS {
            let s = Arc::clone(&sess);
            tasks.push(tokio::spawn(async move {
                s.call("c1", HostRequest::ProbeQuota { harness_id: None })
                    .await
            }));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
        let overflow = sess
            .call("c1", HostRequest::ProbeQuota { harness_id: None })
            .await;
        assert!(matches!(overflow, Err(HostRpcError::HostBusy { .. })));
        sess.shutdown();
        for t in tasks {
            let _ = t.await;
        }

        // AskpassBroker answers every prompt of its own `ssh`, and nobody without the token.
        let broker = AskpassBroker::bind(Arc::new(|prompt: String| {
            Box::pin(async move { Some(Zeroizing::new(format!("<{}>", prompt.escape_debug()))) })
        }))
        .await
        .unwrap();
        let envs = broker.child_env(Path::new("sage-gpui.exe"));
        assert!(envs.iter().any(|(k, _)| k == ASKPASS_ADDR_ENV));
        assert!(envs.iter().any(|(k, _)| k == ASKPASS_TOKEN_ENV));

        for (token, answer) in [
            (broker.token(), r"<Duo login\n 1. Push\n\nPasscode:>"),
            ("not-the-token", ""),
            (broker.token(), r"<Duo login\n 1. Push\n\nPasscode:>"),
        ] {
            let mut stream = TcpStream::connect(broker.addr()).await.unwrap();
            let _ = stream
                .write_all(format!("{token}\nDuo login\n 1. Push\n\nPasscode: ").as_bytes())
                .await;
            let _ = stream.shutdown().await;
            let mut resp = String::new();
            let _ = stream.read_to_string(&mut resp).await;
            assert_eq!(resp.trim(), answer);
        }

        // A question ends with its `ssh`, spoils no later try, and only lasting answers are kept.
        let asked = Arc::new(Mutex::new(Vec::new()));
        let answers = KnownAnswers::default();
        let sign_in = |answer: Option<&'static str>| {
            let asked = Arc::clone(&asked);
            let ask = Arc::new(move |words| -> AskpassAnswer {
                asked.lock().unwrap().push(words);
                Box::pin(async move {
                    match answer {
                        Some(answer) => Some(Zeroizing::new(answer.to_owned())),
                        None => std::future::pending().await,
                    }
                })
            });
            SignInPrompts::new(ask, KnownAnswers::clone(&answers))
        };
        let question = |addr, token: &str, words: &str| {
            let sent = format!("{token}\n{words}");
            async move {
                let mut stream = TcpStream::connect(addr).await.unwrap();
                stream.write_all(sent.as_bytes()).await.unwrap();
                stream.shutdown().await.unwrap();
                let mut answer = String::new();
                let _ = stream.read_to_string(&mut answer).await;
                answer.trim().to_owned()
            }
        };
        let waiting = sign_in(None).broker().await.unwrap();
        let unanswered = question(waiting.addr(), waiting.token(), "me@codebox's password:");
        let unanswered = tokio::spawn(unanswered);
        while asked.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        drop(waiting);
        assert_eq!(
            unanswered.await.unwrap(),
            "",
            "the question ends with its ssh"
        );
        for (words, times) in [
            ("me@codebox's password:", 2),
            ("(me@codebox) Verification code:", 2),
        ] {
            for _ in 0..2 {
                let prompts = sign_in(Some("typed"));
                let broker = prompts.broker().await.unwrap();
                let answer = question(broker.addr(), broker.token(), words).await;
                assert_eq!(answer, "typed");
            }
            let asked = asked.lock().unwrap();
            assert_eq!(asked.iter().filter(|q| *q == words).count(), times);
        }
    });

    // SSH config Include depth <= 4 + tailscale_discovery pinned tailnet & tskey redaction.
    let dir = std::env::temp_dir().join(format!("sage-sshcfg-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    for depth in 0..=6_usize {
        let next = if depth < 6 {
            format!("Include level{}.conf\n", depth + 1)
        } else {
            String::new()
        };
        std::fs::write(
            dir.join(format!("level{depth}.conf")),
            format!("{next}Host h{depth}\n  HostName h{depth}.internal\n  User u{depth}\n"),
        )
        .unwrap();
    }
    let parsed = parse_ssh_config_hosts(&dir.join("level0.conf")).unwrap();
    assert!(parsed.iter().any(|h| h.alias == "h4"));
    assert!(!parsed.iter().any(|h| h.alias == "h5"));
    let _ = std::fs::remove_dir_all(dir);

    let ts_json = br#"{"BackendState":"Running","CurrentTailnet":{"Name":"work.ts.net"},"Self":{"ID":"self-1","DNSName":"me.work.ts.net.","CapMap":{"https":{}}},"Peer":{"k1":{"ID":"p1","HostName":"akaza","DNSName":"akaza.work.ts.net.","TailscaleIPs":["100.64.0.1"],"OS":"linux","Online":true}}}"#;
    let status = parse_tailscale_status_json(ts_json).unwrap();
    assert!(verify_tailscale_serve_target(&status, Some("work.ts.net"), Some("self-1")).is_ok());
    assert!(verify_tailscale_serve_target(&status, Some("personal.ts.net"), None).is_err());
    assert_eq!(
        redact_tailscale_secrets("auth failed tskey-auth-k123456-abcdef"),
        "auth failed [REDACTED_TSKEY]"
    );
}

struct WakeBackoffConnector {
    host_id: HostInstanceId,
    drops: std::ops::Range<usize>,
    cut: Arc<Notify>,
    event_log_id: Uuid,
    attempts: std::sync::atomic::AtomicUsize,
}

impl TransportConnector for WakeBackoffConnector {
    fn connect(
        &self,
    ) -> sage_remote_transport::session_wire::BoxFuture<
        '_,
        Result<WireTransportStream, TransportError>,
    > {
        let attempt = self
            .attempts
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let host_id = self.host_id;
        let event_log_id = self.event_log_id;
        let (is_dropped, cut) = (self.drops.contains(&attempt), Arc::clone(&self.cut));
        Box::pin(async move {
            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            if is_dropped {
                // Drop server immediately to trigger handshake backoff sleep before retry.
                drop(server_io);
            } else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let (mut sr, mut sw) = tokio::io::split(server_io);
                tokio::spawn(async move {
                    let mut asm = FramePartAssembler::default();
                    let Some(WireFrame::Hello { .. }) =
                        read_ssh_wire_frame(&mut sr, &mut asm).await.ok().flatten()
                    else {
                        return;
                    };
                    let ack = WireFrame::HelloAck {
                        protocol_version: PROTOCOL_VERSION,
                        host_id,
                        event_log_id,
                        host_name: "wake-test".into(),
                        os: RemoteOsKind::Linux,
                        arch: RemoteArch::X86_64,
                        always_on: true,
                        daemon_owned_by_us: true,
                        host_version: "0.1.0".into(),
                        daemon_pid: 1,
                        remote_server_kind: RemoteServerKind::Daemon,
                        capabilities: HostCapabilities::default(),
                        resume_event_seq: 0,
                        replay_available: true,
                    };
                    let _ = write_ssh_wire_frame(&mut sw, &ack, true).await;
                    let read = async {
                        while let Ok(Some(_)) = read_ssh_wire_frame(&mut sr, &mut asm).await {}
                    };
                    tokio::select! { () = read => {}, () = cut.notified() => {} }
                });
            }
            let (cr, cw) = tokio::io::split(client_io);
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(cr)),
                writer: Box::new(LengthPrefixedWriter(cw)),
                route: RouteKind::DirectSsh {
                    target: SshTarget::new(None, "wake-host.lan", None, None, None).unwrap(),
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

#[test]
fn check_connection_interrupts_handshake_backoff_and_reconnects_immediately() {
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let host_id = HostInstanceId::new();
        let sess = RemoteHostSession::start_reconnecting(
            Arc::new(WakeBackoffConnector {
                host_id,
                drops: 0..1,
                cut: Arc::default(),
                event_log_id: Uuid::new_v4(),
                attempts: std::sync::atomic::AtomicUsize::new(0),
            }),
            SessionConfig {
                client_id: "c-wake".into(),
                client_version: "0.1.0".into(),
                expected_host_id: Some(host_id),
                auth_proof: None,
            },
        );
        let entered_backoff = Instant::now();
        while !matches!(
            sess.connection_state(),
            HostConnectionState::Reconnecting { next_retry_ms, .. } if next_retry_ms > 0
        ) {
            assert!(entered_backoff.elapsed() < Duration::from_secs(2));
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let wake_at = Instant::now();
        let mut is_trying = false;
        sess.check_connection();
        while !matches!(
            sess.connection_state(),
            HostConnectionState::Connected { .. }
        ) {
            assert!(
                wake_at.elapsed() < Duration::from_millis(500),
                "check_connection failed to interrupt >=1s backoff sleep"
            );
            is_trying |= matches!(
                sess.connection_state(),
                HostConnectionState::Reconnecting {
                    next_retry_ms: 0,
                    ..
                }
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(is_trying, "no pause is named while it is trying");
        sess.shutdown();
    });
}

#[test]
fn a_second_cut_soon_after_a_long_one_is_tried_again_at_once() {
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let host_id = HostInstanceId::new();
        let connector = Arc::new(WakeBackoffConnector {
            host_id,
            drops: 0..5,
            cut: Arc::default(),
            event_log_id: Uuid::new_v4(),
            attempts: std::sync::atomic::AtomicUsize::new(0),
        });
        let config = SessionConfig {
            client_id: "c-cut".into(),
            client_version: "0.1.0".into(),
            expected_host_id: Some(host_id),
            auth_proof: None,
        };
        let sess = RemoteHostSession::start_reconnecting(connector.clone(), config);
        let started = Instant::now();
        while !matches!(
            sess.connection_state(),
            HostConnectionState::Connected { .. }
        ) {
            assert!(started.elapsed() < Duration::from_secs(5));
            sess.check_connection();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        (connector.attempts).store(0, std::sync::atomic::Ordering::Release);
        connector.cut.notify_one();
        let pause = loop {
            assert!(started.elapsed() < Duration::from_secs(8));
            if let HostConnectionState::Reconnecting { next_retry_ms, .. } = sess.connection_state()
                && next_retry_ms > 0
            {
                break next_retry_ms;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        assert!(
            pause < 3000,
            "the pause of the first cut goes on: {pause} ms"
        );
        sess.shutdown();
    });
}

fn test_hello_ack(host_id: HostInstanceId) -> WireFrame {
    WireFrame::HelloAck {
        protocol_version: PROTOCOL_VERSION,
        host_id,
        event_log_id: Uuid::new_v4(),
        host_name: "test-host".into(),
        os: RemoteOsKind::Linux,
        arch: RemoteArch::X86_64,
        always_on: true,
        daemon_owned_by_us: true,
        host_version: "0.1.0".into(),
        daemon_pid: 1,
        remote_server_kind: RemoteServerKind::Daemon,
        capabilities: HostCapabilities {
            port_forward_tunnel: true,
            ..HostCapabilities::default()
        },
        resume_event_seq: 0,
        replay_available: true,
    }
}

struct MultiModeConnector {
    ids: Vec<HostInstanceId>,
    attempts: std::sync::atomic::AtomicUsize,
    drop_first: Option<Arc<Notify>>,
    hold_probe: Arc<std::sync::atomic::AtomicBool>,
    closed_tunnels: Arc<std::sync::Mutex<Vec<u64>>>,
    first_request: Arc<std::sync::Mutex<Option<HostRequest>>>,
}

impl TransportConnector for MultiModeConnector {
    fn connect(
        &self,
    ) -> sage_remote_transport::session_wire::BoxFuture<
        '_,
        Result<WireTransportStream, TransportError>,
    > {
        let idx = self
            .attempts
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let host_id = self.ids[idx.min(self.ids.len() - 1)];
        let drop_first = self.drop_first.clone();
        let hold_probe = Arc::clone(&self.hold_probe);
        let closed_tunnels = Arc::clone(&self.closed_tunnels);
        let first_request = Arc::clone(&self.first_request);
        Box::pin(async move {
            let (client_io, server_io) = tokio::io::duplex(512 * 1024);
            let (mut sr, mut sw) = tokio::io::split(server_io);
            tokio::spawn(async move {
                let mut asm = FramePartAssembler::default();
                if !matches!(
                    read_ssh_wire_frame(&mut sr, &mut asm).await.ok().flatten(),
                    Some(WireFrame::Hello { .. })
                ) {
                    return;
                }
                let _ = write_ssh_wire_frame(&mut sw, &test_hello_ack(host_id), true).await;
                if idx == 0
                    && let Some(drop_notify) = drop_first
                {
                    drop_notify.notified().await;
                    return;
                }
                let mut first_request = Some(first_request);
                let mut seq = 1_u64;
                while let Ok(Some(frame)) = read_ssh_wire_frame(&mut sr, &mut asm).await {
                    match frame {
                        WireFrame::RpcRequest {
                            req_id, payload, ..
                        } => {
                            if let Some(first) = first_request.take() {
                                *first.lock().unwrap() = Some(payload.clone());
                            }
                            let resp = match payload {
                                HostRequest::OpenTunnel { .. } => {
                                    Ok(HostResponse::TunnelOpened { tunnel_id: 7 })
                                }
                                HostRequest::CloseTunnel { tunnel_id } => {
                                    closed_tunnels.lock().unwrap().push(tunnel_id);
                                    Ok(HostResponse::Ack)
                                }
                                HostRequest::ProbeQuota { .. }
                                    if hold_probe.load(std::sync::atomic::Ordering::Acquire) =>
                                {
                                    continue;
                                }
                                _ => Ok(HostResponse::Ack),
                            };
                            let _ = write_ssh_wire_frame(
                                &mut sw,
                                &WireFrame::RpcResponse {
                                    req_id,
                                    result: resp,
                                },
                                true,
                            )
                            .await;
                        }
                        WireFrame::TunnelData {
                            tunnel_id, chunk, ..
                        } => {
                            let _ = write_ssh_wire_frame(
                                &mut sw,
                                &WireFrame::TunnelData {
                                    tunnel_id,
                                    stream_seq: seq,
                                    chunk,
                                },
                                true,
                            )
                            .await;
                            seq += 1;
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
                    target: SshTarget::new(None, "tun.lan", None, None, None).unwrap(),
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

#[test]
fn session_pins_host_id_after_first_ack_reclaims_cancelled_rpc_slots_and_bridges_tunnel() {
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let (host_a, host_b) = (HostInstanceId::new(), HostInstanceId::new());
        let drop_first = Arc::new(Notify::new());
        let sess = RemoteHostSession::connect_once(
            Arc::new(MultiModeConnector {
                ids: vec![host_a, host_b],
                attempts: std::sync::atomic::AtomicUsize::new(0),
                drop_first: Some(Arc::clone(&drop_first)),
                hold_probe: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                closed_tunnels: Arc::default(),
                first_request: Arc::default(),
            }),
            SessionConfig {
                client_id: "c-pin".into(),
                client_version: "0.1.0".into(),
                expected_host_id: None,
                auth_proof: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(sess.host_instance_id(), host_a);
        drop_first.notify_one();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !matches!(
            sess.connection_state(),
            HostConnectionState::Failed {
                error: HostConnectError::HostIdentityMismatch
            }
        ) {
            assert!(
                Instant::now() < deadline,
                "expected terminal HostIdentityMismatch"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        sess.shutdown();

        // The limit on what agents may do there is set again before anything else is asked.
        let first_request = Arc::new(std::sync::Mutex::new(None));
        let drop_first = Arc::new(Notify::new());
        let limited = RemoteHostSession::connect_once(
            Arc::new(MultiModeConnector {
                ids: vec![host_a],
                attempts: std::sync::atomic::AtomicUsize::new(0),
                drop_first: Some(Arc::clone(&drop_first)),
                hold_probe: Arc::default(),
                closed_tunnels: Arc::default(),
                first_request: Arc::clone(&first_request),
            }),
            SessionConfig {
                client_id: "c-limit".into(),
                client_version: "0.1.0".into(),
                expected_host_id: Some(host_a),
                auth_proof: None,
            },
        )
        .await
        .unwrap();
        let limit: HostRequest = serde_json::from_value(serde_json::json!({
            "method": "setMaxAccessMode",
            "params": { "max_access_mode": "ask" },
        }))
        .unwrap();
        tokio::join!(limited.call("c-limit", limit.clone()), async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            drop_first.notify_one();
        })
        .0
        .unwrap_err();
        let deadline = Instant::now() + Duration::from_secs(3);
        while limited
            .call("c-limit", HostRequest::ProbeQuota { harness_id: None })
            .await
            .is_err()
        {
            assert!(Instant::now() < deadline, "never connected again");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(*first_request.lock().unwrap(), Some(limit));
        limited.shutdown();

        let hold_probe = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let closed_tunnels = Arc::new(std::sync::Mutex::new(Vec::new()));
        let tun_sess = RemoteHostSession::connect_once(
            Arc::new(MultiModeConnector {
                ids: vec![host_a],
                attempts: std::sync::atomic::AtomicUsize::new(0),
                drop_first: None,
                hold_probe: Arc::clone(&hold_probe),
                closed_tunnels: Arc::clone(&closed_tunnels),
                first_request: Arc::default(),
            }),
            SessionConfig {
                client_id: "c-tun".into(),
                client_version: "0.1.0".into(),
                expected_host_id: Some(host_a),
                auth_proof: None,
            },
        )
        .await
        .unwrap();

        let cancelled: Vec<_> = (0..MAX_IN_FLIGHT_RPCS)
            .map(|_| {
                let s = Arc::clone(&tun_sess);
                tokio::spawn(async move {
                    s.call("c-tun", HostRequest::ProbeQuota { harness_id: None })
                        .await
                })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(40)).await;
        for handle in cancelled {
            handle.abort();
            let _ = handle.await;
        }
        hold_probe.store(false, std::sync::atomic::Ordering::Release);
        assert_eq!(
            tun_sess
                .call("c-tun", HostRequest::ProbeQuota { harness_id: None })
                .await,
            Ok(HostResponse::Ack)
        );

        let mut stream = tun_sess.open_loopback_tunnel("c-tun", 3000).await.unwrap();
        stream.write_all(b"hello-tunnel").await.unwrap();
        stream.flush().await.unwrap();
        let mut echoed = [0_u8; 12];
        stream.read_exact(&mut echoed).await.unwrap();
        assert_eq!(&echoed, b"hello-tunnel");
        drop(stream);
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(closed_tunnels.lock().unwrap().contains(&7));
        tun_sess.shutdown();
    });
}

#[test]
fn slow_mid_frame_pause_survives_heartbeat_tick_and_tailscale_null_fields_parse() {
    use sage_host_protocol::codec::encode_length_prefixed;
    use sage_remote_transport::session_wire::BoxFuture;
    use sage_remote_transport::tailscale_discovery::parse_tailscale_status_json;

    // 1. Go `tailscale status --json` emits `null` for empty lists/maps; parse must succeed.
    let null_json = br#"{
        "BackendState": "Running",
        "Self": {
            "ID": "self-1",
            "HostName": "box",
            "DNSName": "box.tail.ts.net.",
            "TailscaleIPs": null,
            "OS": "linux",
            "Online": true,
            "Capabilities": null,
            "CapMap": null
        },
        "CurrentTailnet": { "Name": "tail.ts.net" },
        "Peer": null
    }"#;
    let status = parse_tailscale_status_json(null_json).expect("null Go fields must parse");
    assert_eq!(status.backend_state, "Running");
    assert!(status.peers.is_empty());

    // 2. A 150 ms pause inside a wire frame must not
    // cancel-corrupt the frame reader.
    struct SlowConnector {
        host_id: HostInstanceId,
    }
    impl TransportConnector for SlowConnector {
        fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
            let host_id = self.host_id;
            Box::pin(async move {
                let (client_io, server_io) = tokio::io::duplex(64 * 1024);
                tokio::spawn(async move {
                    let (mut sr, mut sw) = tokio::io::split(server_io);
                    let mut asm = FramePartAssembler::default();
                    let _ = read_ssh_wire_frame(&mut sr, &mut asm).await;
                    let ack = WireFrame::HelloAck {
                        protocol_version: PROTOCOL_VERSION,
                        host_id,
                        event_log_id: Uuid::new_v4(),
                        host_name: "slow-host".into(),
                        os: RemoteOsKind::Linux,
                        arch: RemoteArch::X86_64,
                        always_on: true,
                        daemon_owned_by_us: true,
                        host_version: "0.1.0".into(),
                        daemon_pid: 99,
                        remote_server_kind: RemoteServerKind::Daemon,
                        capabilities: HostCapabilities::default(),
                        resume_event_seq: 0,
                        replay_available: true,
                    };
                    let _ = write_ssh_wire_frame(&mut sw, &ack, true).await;
                    while let Ok(Some(frame)) = read_ssh_wire_frame(&mut sr, &mut asm).await {
                        if let WireFrame::RpcRequest { req_id, .. } = frame {
                            let bytes = encode_length_prefixed(&WireFrame::RpcResponse {
                                req_id,
                                result: Ok(HostResponse::Ack),
                            })
                            .unwrap();
                            let mid = bytes.len() / 2;
                            let _ = sw.write_all(&bytes[..mid]).await;
                            let _ = sw.flush().await;
                            tokio::time::sleep(Duration::from_millis(160)).await;
                            let _ = sw.write_all(&bytes[mid..]).await;
                            let _ = sw.flush().await;
                        }
                    }
                });
                let (cr, cw) = tokio::io::split(client_io);
                Ok(WireTransportStream {
                    reader: Box::new(LengthPrefixedReader(cr)),
                    writer: Box::new(LengthPrefixedWriter(cw)),
                    route: RouteKind::DirectSsh {
                        target: SshTarget::new(None, "slow.lan", None, None, None).unwrap(),
                    },
                    guard: None,
                    sign_in: None,
                })
            })
        }
    }

    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let host_id = HostInstanceId::new();
        let sess = RemoteHostSession::connect_once(
            Arc::new(SlowConnector { host_id }),
            SessionConfig {
                client_id: "c-slow".into(),
                client_version: "0.1.0".into(),
                expected_host_id: Some(host_id),
                auth_proof: None,
            },
        )
        .await
        .unwrap();
        for _ in 0..3 {
            let reply = sess
                .call("c-slow", HostRequest::ProbeQuota { harness_id: None })
                .await;
            assert_eq!(reply, Ok(HostResponse::Ack));
        }
        sess.shutdown();
    });
}

#[test]
fn a_connection_that_stopped_answering_is_replaced_soon_after_a_check() {
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let host_id = HostInstanceId::new();
        let connector = Arc::new(MultiModeConnector {
            ids: vec![host_id],
            attempts: std::sync::atomic::AtomicUsize::new(0),
            drop_first: None,
            hold_probe: Arc::default(),
            closed_tunnels: Arc::default(),
            first_request: Arc::default(),
        });
        let config = SessionConfig {
            client_id: "c-check".into(),
            client_version: "0.1.0".into(),
            expected_host_id: Some(host_id),
            auth_proof: None,
        };
        let sess = RemoteHostSession::connect_once(connector.clone(), config);
        let sess = sess.await.unwrap();
        let attempts = || {
            connector
                .attempts
                .load(std::sync::atomic::Ordering::Acquire)
        };
        sess.check_connection();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(attempts(), 1, "a slow answer must not cut the connection");
        let checked = Instant::now();
        while attempts() < 2 {
            assert!(checked.elapsed() < Duration::from_secs(5));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        sess.shutdown();
    });
}
