//! Black-box contracts for `#1413`, `#1414`, `#1417`, `#1418`, `#1437`/`#1443`:
//! 1. `#1413`: 10-way single-flight `HostManager::connect_host_shared` + waiter-safe cancel +
//!    `may_ask` promotion, `HelperCache` + `ensure_remote_binary_cached` warm zero-upload hit &
//!    strict invalidation, `TailscaleDiscoveryCache` TTL + invalidation, and `HelloAck` metadata.
//! 2. `#1414`: Monotonic event validation without rollback on duplicates, clean replay coalescing
//!    with non-coalescable event preservation (`0` Resync), and gap/log-change single `Resync`.
//! 3. `#1417` & `#1418`: Negotiated 64 KiB `WriteBatch` vs legacy 4 KiB `Write`, watch-coalesced
//!    Control-lane `Resize`, duplicate terminal-seq drop, Control-lane `TunnelCredit` with `<32 KiB`
//!    residual flush (`0` stuck credit), and `#1437`/`#1443` `LocalSocks5Proxy::shutdown_within`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{HostCapabilities, PROTOCOL_VERSION, RpcLane, WireFrame};
use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind, RemoteServerKind};
use sage_host_protocol::route::{HostConnectError, RouteKind, SshTarget};
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, HostRpcError, TerminalOpRequest, TerminalOpResponse,
};
use sage_host_runtime::backend::{HostBackend, TerminalStreamEvent};
use sage_remote_transport::TransportError;
use sage_remote_transport::bootstrap::{
    CachedBootstrapTarget, LocalHelper, RemoteBootstrapExecutor, RemoteExecFuture, RemoteShell,
    ensure_remote_binary_cached, ensure_remote_binary_cached_measured, host_version_line,
    sha256_hex,
};
use sage_remote_transport::helper_cache::HelperCache;
use sage_remote_transport::host_manager::{ConnectDedupeKey, HostManager, SharedConnectGate};
use sage_remote_transport::route_manager::{RouteDialFuture, RouteDialer};
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_remote_transport::session_replay::ReconnectReplayStatus;
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_remote_transport::socks_proxy::{
    BoxedTunnelStream, LocalSocks5Proxy, LoopbackTunnelDialer,
};
use sage_remote_transport::ssh_transport::{read_ssh_wire_frame, write_ssh_wire_frame};
use sage_remote_transport::tailscale_discovery::{TailscaleDiscoveryCache, TailscaleStatus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use uuid::Uuid;

struct CountingDialer {
    host_id: HostInstanceId,
    dials: Arc<AtomicUsize>,
    gate: Arc<Notify>,
}

impl RouteDialer<u32> for CountingDialer {
    fn dial_route<'a>(
        &'a self,
        _route: &'a RouteKind,
    ) -> RouteDialFuture<'a, (HostInstanceId, u32)> {
        let id = self.host_id;
        let dials = Arc::clone(&self.dials);
        let gate = Arc::clone(&self.gate);
        Box::pin(async move {
            let n = dials.fetch_add(1, Ordering::AcqRel) + 1;
            gate.notified().await;
            Ok((id, n as u32))
        })
    }
}

struct CountingBootstrapExec {
    probe_stdout: String,
    probes: AtomicUsize,
    uploads: AtomicUsize,
}

impl RemoteBootstrapExecutor for CountingBootstrapExec {
    fn exec_script<'a>(
        &'a self,
        _shell: RemoteShell,
        _script: &'a str,
    ) -> RemoteExecFuture<'a, String> {
        self.probes.fetch_add(1, Ordering::AcqRel);
        let out = self.probe_stdout.clone();
        Box::pin(async move { Ok(out) })
    }

    fn upload_and_install<'a>(
        &'a self,
        _shell: RemoteShell,
        _script: &'a str,
        _payload: &'a [u8],
    ) -> RemoteExecFuture<'a, ()> {
        self.uploads.fetch_add(1, Ordering::AcqRel);
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn connect_sharing_helper_cache_discovery_cache_and_hello_metadata_contracts() {
    // 1. 10 concurrent HostManager::connect_host_shared callers share 1 dial; different creds do not.
    let mgr = Arc::new(HostManager::new());
    let host_id = HostInstanceId::new();
    let route = RouteKind::DirectSsh {
        target: SshTarget::new(Some("dev".into()), "shared.lan", None, None, None).unwrap(),
    };
    mgr.register_host_route(host_id, "shared", route.clone())
        .unwrap();

    let dials = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(Notify::new());
    let dialer = Arc::new(CountingDialer {
        host_id,
        dials: Arc::clone(&dials),
        gate: Arc::clone(&gate),
    });

    let mut waiters = Vec::new();
    for _ in 0..10 {
        let m = Arc::clone(&mgr);
        let d = Arc::clone(&dialer);
        waiters.push(tokio::spawn(async move {
            m.connect_host_shared(host_id, 111, false, d).await
        }));
    }
    while dials.load(Ordering::Acquire) < 1 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    // Different credential fingerprint starts a separate dial (never shares across credentials!).
    let m_diff = Arc::clone(&mgr);
    let d_diff = Arc::clone(&dialer);
    let diff_cred = tokio::spawn(async move {
        m_diff
            .connect_host_shared(host_id, 222, false, d_diff)
            .await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(dials.load(Ordering::Acquire), 2);

    // Aborting 1 waiter leaves the other 9 succeeding.
    waiters.remove(0).abort();
    gate.notify_waiters();

    let mut joined_count = 0_usize;
    for w in waiters {
        let (_, val, joined) = w.await.unwrap().unwrap();
        assert_eq!(val, 1);
        if joined {
            joined_count += 1;
        }
    }
    assert!(joined_count >= 8);
    assert!(diff_cred.await.unwrap().is_ok());
    assert_eq!(mgr.in_flight_connects(), 0);

    // 2. SharedConnectGate promotes silent attempt to interactive may_ask without restarting.
    let shared_gate = Arc::new(SharedConnectGate::<u8>::new());
    let key = ConnectDedupeKey::for_host("h1", &[route], "cred-a");
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let observed_may_ask = Arc::new(AtomicBool::new(false));
    let g1 = Arc::clone(&shared_gate);
    let k1 = key.clone();
    let s1 = Arc::clone(&started);
    let r1 = Arc::clone(&release);
    let o1 = Arc::clone(&observed_may_ask);
    let silent = tokio::spawn(async move {
        g1.join_or_start(k1, false, move |ctx| async move {
            s1.notify_one();
            r1.notified().await;
            o1.store(ctx.may_ask(), Ordering::Release);
            Ok(7_u8)
        })
        .await
    });
    started.notified().await;
    let g2 = Arc::clone(&shared_gate);
    let interactive =
        tokio::spawn(async move { g2.join_or_start(key, true, |_| async { Ok(99_u8) }).await });
    tokio::time::sleep(Duration::from_millis(15)).await;
    release.notify_waiters();
    assert_eq!(silent.await.unwrap().unwrap(), (7, false));
    assert_eq!(interactive.await.unwrap().unwrap(), (7, true));
    assert!(observed_may_ask.load(Ordering::Acquire));

    // 3. HelperCache + ensure_remote_binary_cached: warm reconnect = 0 probes & 0 uploads; error invalidates.
    let helper_file = std::env::temp_dir().join(format!("sage-hc-{}", Uuid::new_v4()));
    let helper_bytes = b"verified-helper-payload";
    std::fs::write(&helper_file, helper_bytes).unwrap();
    let cache = HelperCache::new();
    let hex1 = cache.sha256_file(&helper_file).unwrap();
    let hex2 = cache.sha256_file(&helper_file).unwrap();
    assert_eq!(hex1, sha256_hex(helper_bytes));
    assert_eq!(hex1, hex2);
    assert_eq!(cache.stats().local_hash_hits, 1);

    let exec = CountingBootstrapExec {
        probe_stdout: format!(
            "Linux\nx86_64\nBIN=/home/u/.sage/bin/sage-host-0.2.0\nVER={}\nSUM={hex1}\nWAY=0\n",
            host_version_line("0.2.0")
        ),
        probes: AtomicUsize::new(0),
        uploads: AtomicUsize::new(0),
    };
    let target = CachedBootstrapTarget {
        version: "0.2.0",
        route_key: "ssh://dev@shared.lan",
        expected_host_id: Some(host_id),
        local_sha256_hint: Some(&hex1),
        checksum: None,
    };
    let p_a = helper_file.clone();
    let h_a = hex1.clone();
    let cold = ensure_remote_binary_cached(
        &exec,
        target,
        &cache,
        move |_, _| {
            Ok(LocalHelper {
                path: p_a,
                sha256_hex: h_a,
            })
        },
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(cold.used_existing);
    assert_eq!(exec.probes.load(Ordering::Acquire), 1);

    // Warm reconnect hits HelperCache -> 0 probes, 0 uploads!
    let p_b = helper_file.clone();
    let h_b = hex1.clone();
    let warm = ensure_remote_binary_cached(
        &exec,
        target,
        &cache,
        move |_, _| {
            Ok(LocalHelper {
                path: p_b,
                sha256_hex: h_b,
            })
        },
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(warm.remote_path, cold.remote_path);
    assert_eq!(exec.probes.load(Ordering::Acquire), 1);
    assert_eq!(exec.uploads.load(Ordering::Acquire), 0);

    // Identity mismatch invalidates cache and forces fresh probe.
    cache.invalidate_on_error(
        target.route_key,
        Some(host_id),
        &TransportError::Connect(HostConnectError::HostIdentityMismatch),
    );
    let p_c = helper_file.clone();
    let h_c = hex1.clone();
    let _ = ensure_remote_binary_cached(
        &exec,
        target,
        &cache,
        move |_, _| {
            Ok(LocalHelper {
                path: p_c,
                sha256_hex: h_c,
            })
        },
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(exec.probes.load(Ordering::Acquire), 2);
    let _ = std::fs::remove_file(&helper_file);

    // 4. TailscaleDiscoveryCache: 10 concurrent probes -> 1 call, warm hit -> 0, invalidate -> re-probe.
    let ts_cache = Arc::new(TailscaleDiscoveryCache::new(Duration::from_secs(5)));
    let ts_calls = Arc::new(AtomicUsize::new(0));
    let ts_gate = Arc::new(Notify::new());
    let sample_status = || TailscaleStatus {
        backend_state: "Running".into(),
        self_id: "self-1".into(),
        self_dns_name: "me.work.ts.net".into(),
        tailnet_name: Some("work.ts.net".into()),
        cap_https: true,
        peers: Vec::new(),
    };
    let mut ts_tasks = Vec::new();
    for _ in 0..10 {
        let c = Arc::clone(&ts_cache);
        let calls = Arc::clone(&ts_calls);
        let g = Arc::clone(&ts_gate);
        ts_tasks.push(tokio::spawn(async move {
            c.probe_with(|| async move {
                calls.fetch_add(1, Ordering::AcqRel);
                g.notified().await;
                Ok(sample_status())
            })
            .await
        }));
    }
    while ts_calls.load(Ordering::Acquire) < 1 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(15)).await;
    ts_gate.notify_waiters();
    for t in ts_tasks {
        assert_eq!(t.await.unwrap().unwrap().self_id, "self-1");
    }
    assert_eq!(ts_calls.load(Ordering::Acquire), 1);

    // Warm hit within 5s TTL.
    let _ = ts_cache
        .probe_with(|| async {
            ts_calls.fetch_add(1, Ordering::AcqRel);
            Ok(sample_status())
        })
        .await
        .unwrap();
    assert_eq!(ts_calls.load(Ordering::Acquire), 1);

    // Invalidation forces fresh probe.
    ts_cache.invalidate();
    let _ = ts_cache
        .probe_with(|| async {
            ts_calls.fetch_add(1, Ordering::AcqRel);
            Ok(sample_status())
        })
        .await
        .unwrap();
    assert_eq!(ts_calls.load(Ordering::Acquire), 2);
}

struct ReplayAndTermConnector {
    host_id: HostInstanceId,
    event_log_id: Uuid,
    attempts: AtomicUsize,
    cut_first: Arc<Notify>,
    write_batch_cap: bool,
    recorded_reqs: Arc<Mutex<Vec<(RpcLane, HostRequest)>>>,
    tunnel_credits_received: Arc<Mutex<Vec<u32>>>,
    replay_available_on_second: bool,
}

impl TransportConnector for ReplayAndTermConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let idx = self.attempts.fetch_add(1, Ordering::AcqRel);
        let host_id = self.host_id;
        let event_log_id = self.event_log_id;
        let cut_first = Arc::clone(&self.cut_first);
        let write_batch_cap = self.write_batch_cap;
        let recorded_reqs = Arc::clone(&self.recorded_reqs);
        let tunnel_credits = Arc::clone(&self.tunnel_credits_received);
        let replay_avail = idx == 0 || self.replay_available_on_second;
        Box::pin(async move {
            let (client_io, server_io) = tokio::io::duplex(512 * 1024);
            let (mut sr, mut sw) = tokio::io::split(server_io);
            tokio::spawn(async move {
                let mut asm = FramePartAssembler::new(8 * 1024 * 1024);
                let Some(WireFrame::Hello { .. }) =
                    read_ssh_wire_frame(&mut sr, &mut asm).await.ok().flatten()
                else {
                    return;
                };
                let resume_seq = if idx == 0 { 0 } else { 105 };
                let ack = WireFrame::HelloAck {
                    protocol_version: PROTOCOL_VERSION,
                    host_id,
                    event_log_id,
                    host_name: "replay-box".into(),
                    os: RemoteOsKind::MacOs,
                    arch: RemoteArch::Aarch64,
                    always_on: true,
                    daemon_owned_by_us: true,
                    host_version: "0.2.0".into(),
                    daemon_pid: 77,
                    remote_server_kind: RemoteServerKind::Daemon,
                    capabilities: HostCapabilities {
                        frame_parts_48k: true,
                        port_forward_tunnel: true,
                        terminal_write_batch: write_batch_cap,
                        ..HostCapabilities::default()
                    },
                    resume_event_seq: resume_seq,
                    replay_available: replay_avail,
                };
                let _ = write_ssh_wire_frame(&mut sw, &ack, true).await;

                if idx == 0 {
                    // Send seq 1, 2, then duplicate seq 1 (must NOT roll back!), then seq 3.
                    for seq in [1_u64, 2, 1, 3] {
                        let _ = write_ssh_wire_frame(
                            &mut sw,
                            &WireFrame::Event {
                                event_log_id,
                                seq,
                                event: HostEvent::ProjectionChanged {
                                    project_id: "p1".into(),
                                    chat_id: "c1".into(),
                                },
                            },
                            true,
                        )
                        .await;
                    }
                    // Send duplicate terminal data (seq 5 twice).
                    for seq in [5_u64, 5, 6] {
                        let _ = write_ssh_wire_frame(
                            &mut sw,
                            &WireFrame::TerminalData {
                                handle: 9,
                                stream_seq: seq,
                                chunk: format!("s{seq}").into_bytes(),
                            },
                            true,
                        )
                        .await;
                    }
                } else if replay_avail {
                    // Contiguous replay burst 4..=105: 100 repeated ProjectionChanged + 2 non-coalescable.
                    for seq in 4..=103_u64 {
                        let _ = write_ssh_wire_frame(
                            &mut sw,
                            &WireFrame::Event {
                                event_log_id,
                                seq,
                                event: HostEvent::ProjectionChanged {
                                    project_id: "p1".into(),
                                    chat_id: "c1".into(),
                                },
                            },
                            true,
                        )
                        .await;
                    }
                    let _ = write_ssh_wire_frame(
                        &mut sw,
                        &WireFrame::Event {
                            event_log_id,
                            seq: 104,
                            event: HostEvent::OpenRequestsChanged,
                        },
                        true,
                    )
                    .await;
                    let _ = write_ssh_wire_frame(
                        &mut sw,
                        &WireFrame::Event {
                            event_log_id,
                            seq: 105,
                            event: HostEvent::SteerAccepted {
                                chat_id: "c1".into(),
                                queue_id: 9,
                            },
                        },
                        true,
                    )
                    .await;
                }

                let serve = async {
                    while let Ok(Some(frame)) = read_ssh_wire_frame(&mut sr, &mut asm).await {
                        match frame {
                            WireFrame::TunnelCredit { add_bytes, .. } => {
                                tunnel_credits.lock().unwrap().push(add_bytes);
                            }
                            WireFrame::RpcRequest {
                                req_id,
                                lane,
                                payload,
                                ..
                            } => {
                                recorded_reqs.lock().unwrap().push((lane, payload.clone()));
                                let resp = match payload {
                                    HostRequest::OpenTunnel { .. } => {
                                        let _ = write_ssh_wire_frame(
                                            &mut sw,
                                            &WireFrame::rpc_response(
                                                req_id,
                                                Ok(HostResponse::TunnelOpened { tunnel_id: 11 }),
                                            ),
                                            true,
                                        )
                                        .await;
                                        // Push 270 KiB in odd 10 KiB chunks (leaves <32 KiB residual tail!).
                                        for i in 0..27_u64 {
                                            let _ = write_ssh_wire_frame(
                                                &mut sw,
                                                &WireFrame::TunnelData {
                                                    tunnel_id: 11,
                                                    stream_seq: i + 1,
                                                    chunk: vec![0x5Au8; 10 * 1024],
                                                },
                                                true,
                                            )
                                            .await;
                                        }
                                        continue;
                                    }
                                    HostRequest::TerminalOp(TerminalOpRequest::Attach {
                                        ..
                                    }) => {
                                        Ok(HostResponse::TerminalOp(TerminalOpResponse::Attached {
                                            latest_stream_seq: 10,
                                            gap: false,
                                        }))
                                    }
                                    _ => Ok(HostResponse::Ack),
                                };
                                let _ = write_ssh_wire_frame(
                                    &mut sw,
                                    &WireFrame::rpc_response(req_id, resp),
                                    true,
                                )
                                .await;
                            }
                            _ => {}
                        }
                    }
                };
                if idx == 0 {
                    tokio::select! {
                        () = serve => {}
                        () = cut_first.notified() => {}
                    }
                } else {
                    serve.await;
                }
            });
            let (cr, cw) = tokio::io::split(client_io);
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(cr)),
                writer: Box::new(LengthPrefixedWriter(cw)),
                route: RouteKind::DirectSsh {
                    target: SshTarget::new(None, "replay.lan", None, None, None).unwrap(),
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

#[tokio::test]
async fn replay_coalescing_terminal_batch_resize_tunnel_credit_and_socks_teardown() {
    let host_id = HostInstanceId::new();
    let cut_first = Arc::new(Notify::new());
    let recorded_reqs = Arc::new(Mutex::new(Vec::new()));
    let tunnel_credits = Arc::new(Mutex::new(Vec::new()));
    let connector = Arc::new(ReplayAndTermConnector {
        host_id,
        event_log_id: Uuid::new_v4(),
        attempts: AtomicUsize::new(0),
        cut_first: Arc::clone(&cut_first),
        write_batch_cap: true,
        recorded_reqs: Arc::clone(&recorded_reqs),
        tunnel_credits_received: Arc::clone(&tunnel_credits),
        replay_available_on_second: true,
    });

    let sess = RemoteHostSession::connect_once(
        connector.clone(),
        SessionConfig {
            client_id: "c-r".into(),
            client_version: "0.2.0".into(),
            expected_host_id: Some(host_id),
            auth_proof: None,
        },
    )
    .await
    .unwrap();

    // #1413: HelloAck metadata available with 0 HostStatus RPCs!
    assert_eq!(sess.os(), Some(RemoteOsKind::MacOs));
    assert_eq!(sess.arch(), Some(RemoteArch::Aarch64));
    assert_eq!(sess.host_version().as_deref(), Some("0.2.0"));
    assert!(
        sess.handshake_host_info("replay", None, Some(host_id))
            .is_some()
    );

    let mut ev_rx = sess.subscribe();
    let mut term_rx = sess.subscribe_terminal(9).unwrap();

    // Wait for initial events & verify duplicate seq 1 did NOT cause Resync and duplicate terminal seq 5 was dropped.
    tokio::time::sleep(Duration::from_millis(60)).await;
    let mut initial_events = Vec::new();
    while let Ok(ev) = ev_rx.try_recv() {
        initial_events.push(ev.event);
    }
    assert!(
        !initial_events
            .iter()
            .any(|e| matches!(e, HostEvent::Resync)),
        "duplicate event must never roll back seq or emit Resync"
    );
    assert_eq!(sess.replay_stats().duplicate_events_dropped, 1);

    let mut term_chunks = Vec::new();
    while let Ok(TerminalStreamEvent::Data { stream_seq, .. }) = term_rx.try_recv() {
        term_chunks.push(stream_seq);
    }
    assert!(term_chunks.windows(2).all(|w| w[0] < w[1]));
    assert!(sess.terminal_flow_stats().discarded_duplicate_seqs >= 1);

    // #1417: 64 KiB write uses 1 WriteBatch RPC; 20 rapid resizes coalesce onto Control lane.
    let paste_64k = "x🚀".repeat(12_000); // ~60 KiB multibyte UTF-8
    let rounds = sess
        .write_terminal_input("c-r", 9, paste_64k.as_bytes())
        .await
        .unwrap();
    assert_eq!(rounds, 1);
    let resizer = sess.spawn_terminal_resize_coalescer("c-r", 9);
    for col in 80..100_u16 {
        resizer.resize(col, 40);
    }
    tokio::time::sleep(Duration::from_millis(60)).await;
    drop(resizer);
    {
        let reqs = recorded_reqs.lock().unwrap();
        assert!(reqs.iter().any(|(_, r)| matches!(
            r,
            HostRequest::TerminalOp(TerminalOpRequest::WriteBatch { seq: 1, .. })
        )));
        let resizes: Vec<_> = reqs
            .iter()
            .filter(|(_, r)| matches!(r, HostRequest::TerminalOp(TerminalOpRequest::Resize { .. })))
            .collect();
        assert!(!resizes.is_empty());
        assert!(resizes.iter().all(|(lane, _)| *lane == RpcLane::Control));
        assert!(matches!(
            resizes.last().unwrap().1,
            HostRequest::TerminalOp(TerminalOpRequest::Resize {
                cols: 99,
                rows: 40,
                ..
            })
        ));
    }

    // #1418: Loopback tunnel receives 270 KiB in odd 10 KiB chunks and replenishes 100% credit (0 stuck tail).
    let mut tun = sess.open_loopback_tunnel("c-r", 3000).await.unwrap();
    let mut got = vec![0_u8; 270 * 1024];
    tun.read_exact(&mut got).await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    let total_credited: u32 = tunnel_credits.lock().unwrap().iter().copied().sum();
    assert_eq!(
        total_credited as usize,
        270 * 1024,
        "residual <32 KiB tail must replenish cleanly with 0 stuck credit"
    );
    drop(tun);
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(sess.tunnel_flow_stats().queued_bytes, 0);
    assert_eq!(sess.tunnel_flow_stats().active_streams, 0);

    // #1414: Clean reconnect with 100 repeated ProjectionChanged + 2 non-coalescable events -> 0 Resync!
    cut_first.notify_one();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while !matches!(
        sess.last_reconnect_status(),
        ReconnectReplayStatus::CleanReplay { .. }
    ) {
        assert!(tokio::time::Instant::now() < deadline, "never reconnected");
        sess.check_connection();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!sess.needs_resync_after_connect());
    tokio::time::sleep(Duration::from_millis(60)).await;
    let mut replayed = Vec::new();
    while let Ok(ev) = ev_rx.try_recv() {
        replayed.push(ev.event);
    }
    assert!(!replayed.iter().any(|e| matches!(e, HostEvent::Resync)));
    assert_eq!(
        replayed
            .iter()
            .filter(|e| matches!(e, HostEvent::ProjectionChanged { .. }))
            .count(),
        1,
        "100 repeated ProjectionChanged events during replay burst must coalesce to 1"
    );
    assert!(
        replayed
            .iter()
            .any(|e| matches!(e, HostEvent::OpenRequestsChanged))
    );
    assert!(
        replayed
            .iter()
            .any(|e| matches!(e, HostEvent::SteerAccepted { queue_id: 9, .. }))
    );
    sess.shutdown();

    // Gap reconnect (replay_available = false) emits exactly 1 Resync & legacy Write falls back to 4 KiB chunks.
    let gap_cut = Arc::new(Notify::new());
    let legacy_reqs = Arc::new(Mutex::new(Vec::new()));
    let gap_conn = Arc::new(ReplayAndTermConnector {
        host_id,
        event_log_id: Uuid::new_v4(),
        attempts: AtomicUsize::new(0),
        cut_first: Arc::clone(&gap_cut),
        write_batch_cap: false,
        recorded_reqs: Arc::clone(&legacy_reqs),
        tunnel_credits_received: Arc::default(),
        replay_available_on_second: false,
    });
    let gap_sess = RemoteHostSession::connect_once(
        gap_conn.clone(),
        SessionConfig {
            client_id: "c-gap".into(),
            client_version: "0.2.0".into(),
            expected_host_id: Some(host_id),
            auth_proof: None,
        },
    )
    .await
    .unwrap();
    let legacy_rounds = gap_sess
        .write_terminal_input("c-gap", 9, &vec![b'a'; 10_000])
        .await
        .unwrap();
    assert_eq!(legacy_rounds, 3);
    assert!(
        legacy_reqs
            .lock()
            .unwrap()
            .iter()
            .all(|(_, r)| matches!(r, HostRequest::TerminalOp(TerminalOpRequest::Write { .. })))
    );
    let mut gap_ev = gap_sess.subscribe();
    gap_cut.notify_one();
    let gap_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while !gap_sess.needs_resync_after_connect() {
        assert!(
            tokio::time::Instant::now() < gap_deadline,
            "expected gap resync"
        );
        gap_sess.check_connection();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(40)).await;
    let mut gap_resyncs = 0_usize;
    while let Ok(ev) = gap_ev.try_recv() {
        if matches!(ev.event, HostEvent::Resync) {
            gap_resyncs += 1;
        }
    }
    assert_eq!(gap_resyncs, 1);
    gap_sess.shutdown();

    // #1437 / #1443: LocalSocks5Proxy::shutdown_within cleanly drains active connections & unbinds port.
    let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = echo.accept().await {
            tokio::spawn(async move {
                let mut buf = [0_u8; 64];
                while let Ok(n) = s.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let _ = s.write_all(&buf[..n]).await;
                }
            });
        }
    });
    struct DirectLoopback(u16);
    impl LoopbackTunnelDialer for DirectLoopback {
        fn dial_loopback(
            &self,
            _target_port: u16,
        ) -> BoxFuture<'_, Result<BoxedTunnelStream, TransportError>> {
            let p = self.0;
            Box::pin(async move {
                let s = TcpStream::connect(("127.0.0.1", p)).await?;
                Ok(Box::new(s) as BoxedTunnelStream)
            })
        }
    }
    let proxy = LocalSocks5Proxy::bind(Arc::new(DirectLoopback(echo_port)))
        .await
        .unwrap();
    let addr = proxy.addr();
    let mut client = TcpStream::connect(addr).await.unwrap();
    client.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut m = [0_u8; 2];
    client.read_exact(&mut m).await.unwrap();
    let mut req = vec![0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1];
    req.extend_from_slice(&echo_port.to_be_bytes());
    client.write_all(&req).await.unwrap();
    let mut rep = [0_u8; 10];
    client.read_exact(&mut rep).await.unwrap();
    assert_eq!(rep[1], 0x00);
    assert_eq!(proxy.active_connections(), 1);

    assert!(proxy.shutdown_within(Duration::from_secs(2)).await);
    assert!(proxy.is_closed());
    assert_eq!(proxy.active_connections(), 0);
    assert_eq!(proxy.active_count(), 0);
    assert!(TcpStream::connect(addr).await.is_err());
}

#[tokio::test]
async fn reconnect_delivers_missed_pty_chunks_and_resize_coalescer_exits_cleanly() {
    let host_id = HostInstanceId::new();
    let event_log_id = Uuid::new_v4();
    let cut_first = Arc::new(Notify::new());
    let resize_calls = Arc::new(AtomicUsize::new(0));
    let write_calls = Arc::new(AtomicUsize::new(0));
    let resize_mode = Arc::new(AtomicUsize::new(0)); // 0=busy-once-then-ok, 1=not-found

    struct TermRegressConnector {
        host_id: HostInstanceId,
        event_log_id: Uuid,
        attempts: AtomicUsize,
        cut_first: Arc<Notify>,
        resize_calls: Arc<AtomicUsize>,
        write_calls: Arc<AtomicUsize>,
        resize_mode: Arc<AtomicUsize>,
    }

    impl TransportConnector for TermRegressConnector {
        fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
            let idx = self.attempts.fetch_add(1, Ordering::AcqRel);
            let (host_id, event_log_id) = (self.host_id, self.event_log_id);
            let cut_first = Arc::clone(&self.cut_first);
            let resize_calls = Arc::clone(&self.resize_calls);
            let write_calls = Arc::clone(&self.write_calls);
            let resize_mode = Arc::clone(&self.resize_mode);
            Box::pin(async move {
                let (client_io, server_io) = tokio::io::duplex(256 * 1024);
                let (mut sr, mut sw) = tokio::io::split(server_io);
                tokio::spawn(async move {
                    let mut asm = FramePartAssembler::new(4 * 1024 * 1024);
                    let Some(WireFrame::Hello { .. }) =
                        read_ssh_wire_frame(&mut sr, &mut asm).await.ok().flatten()
                    else {
                        return;
                    };
                    let _ = write_ssh_wire_frame(
                        &mut sw,
                        &WireFrame::HelloAck {
                            protocol_version: PROTOCOL_VERSION,
                            host_id,
                            event_log_id,
                            host_name: "term-box".into(),
                            os: RemoteOsKind::Linux,
                            arch: RemoteArch::X86_64,
                            always_on: true,
                            daemon_owned_by_us: true,
                            host_version: "0.2.0".into(),
                            daemon_pid: 99,
                            remote_server_kind: RemoteServerKind::Daemon,
                            capabilities: HostCapabilities {
                                frame_parts_48k: true,
                                terminal_write_batch: true,
                                ..HostCapabilities::default()
                            },
                            resume_event_seq: 0,
                            replay_available: true,
                        },
                        true,
                    )
                    .await;

                    let serve = async {
                        while let Ok(Some(frame)) = read_ssh_wire_frame(&mut sr, &mut asm).await {
                            let (req_id, payload) = match frame {
                                WireFrame::Ping { nonce } => {
                                    let _ = write_ssh_wire_frame(
                                        &mut sw,
                                        &WireFrame::Pong { nonce },
                                        true,
                                    )
                                    .await;
                                    continue;
                                }
                                WireFrame::RpcRequest {
                                    req_id, payload, ..
                                } => (req_id, payload),
                                _ => continue,
                            };
                            match payload {
                                HostRequest::TerminalOp(TerminalOpRequest::Open { .. }) => {
                                    let _ = write_ssh_wire_frame(
                                        &mut sw,
                                        &WireFrame::rpc_response(
                                            req_id,
                                            Ok(HostResponse::TerminalOp(
                                                TerminalOpResponse::Opened {
                                                    handle: 9,
                                                    cwd: None,
                                                },
                                            )),
                                        ),
                                        true,
                                    )
                                    .await;
                                    for seq in 1..=2_u64 {
                                        let _ = write_ssh_wire_frame(
                                            &mut sw,
                                            &WireFrame::TerminalData {
                                                handle: 9,
                                                stream_seq: seq,
                                                chunk: format!("chunk-{seq}|").into_bytes(),
                                            },
                                            true,
                                        )
                                        .await;
                                    }
                                }
                                HostRequest::TerminalOp(TerminalOpRequest::Attach {
                                    handle,
                                    last_stream_seq,
                                }) => {
                                    assert_eq!(idx, 1, "Attach must run on reconnect");
                                    assert_eq!(last_stream_seq, 2);
                                    // Host sends Attached(latest=5) FIRST, then replays missed 3..=5 (#1418).
                                    let _ = write_ssh_wire_frame(
                                        &mut sw,
                                        &WireFrame::rpc_response(
                                            req_id,
                                            Ok(HostResponse::TerminalOp(
                                                TerminalOpResponse::Attached {
                                                    latest_stream_seq: 5,
                                                    gap: false,
                                                },
                                            )),
                                        ),
                                        true,
                                    )
                                    .await;
                                    for seq in [2_u64, 3, 4, 5] {
                                        let _ = write_ssh_wire_frame(
                                            &mut sw,
                                            &WireFrame::TerminalData {
                                                handle,
                                                stream_seq: seq,
                                                chunk: format!("chunk-{seq}|").into_bytes(),
                                            },
                                            true,
                                        )
                                        .await;
                                    }
                                }
                                HostRequest::TerminalOp(TerminalOpRequest::WriteBatch {
                                    ..
                                }) => {
                                    let n = write_calls.fetch_add(1, Ordering::AcqRel);
                                    let resp = if n == 0 {
                                        Err(HostRpcError::HostBusy {
                                            message: "pty busy".into(),
                                        })
                                    } else {
                                        Ok(HostResponse::Ack)
                                    };
                                    let _ = write_ssh_wire_frame(
                                        &mut sw,
                                        &WireFrame::rpc_response(req_id, resp),
                                        true,
                                    )
                                    .await;
                                }
                                HostRequest::TerminalOp(TerminalOpRequest::Resize { .. }) => {
                                    let n = resize_calls.fetch_add(1, Ordering::AcqRel);
                                    let resp = if resize_mode.load(Ordering::Acquire) == 1 {
                                        Err(HostRpcError::NotFound {
                                            message: "terminal closed".into(),
                                        })
                                    } else if n == 0 {
                                        Err(HostRpcError::HostBusy {
                                            message: "resize busy".into(),
                                        })
                                    } else {
                                        Ok(HostResponse::Ack)
                                    };
                                    let _ = write_ssh_wire_frame(
                                        &mut sw,
                                        &WireFrame::rpc_response(req_id, resp),
                                        true,
                                    )
                                    .await;
                                }
                                _ => {
                                    let _ = write_ssh_wire_frame(
                                        &mut sw,
                                        &WireFrame::rpc_response(req_id, Ok(HostResponse::Ack)),
                                        true,
                                    )
                                    .await;
                                }
                            }
                        }
                    };
                    if idx == 0 {
                        tokio::select! {
                            () = serve => {}
                            () = cut_first.notified() => {}
                        }
                    } else {
                        serve.await;
                    }
                });
                let (cr, cw) = tokio::io::split(client_io);
                Ok(WireTransportStream {
                    reader: Box::new(LengthPrefixedReader(cr)),
                    writer: Box::new(LengthPrefixedWriter(cw)),
                    route: RouteKind::DirectSsh {
                        target: SshTarget::new(None, "term.lan", None, None, None).unwrap(),
                    },
                    guard: None,
                    sign_in: None,
                })
            })
        }
    }

    let sess = RemoteHostSession::connect_once(
        Arc::new(TermRegressConnector {
            host_id,
            event_log_id,
            attempts: AtomicUsize::new(0),
            cut_first: Arc::clone(&cut_first),
            resize_calls: Arc::clone(&resize_calls),
            write_calls: Arc::clone(&write_calls),
            resize_mode: Arc::clone(&resize_mode),
        }),
        SessionConfig {
            client_id: "c-term".into(),
            client_version: "0.2.0".into(),
            expected_host_id: Some(host_id),
            auth_proof: None,
        },
    )
    .await
    .unwrap();

    // Sync driver start before subscribing so idx==0 completes its initial reattach check cleanly.
    let _ = sess.call("c-term", HostRequest::HostStatus).await.unwrap();
    let mut term_rx = sess.subscribe_terminal(9).unwrap();
    let _ = sess
        .call(
            "c-term",
            HostRequest::TerminalOp(TerminalOpRequest::Open {
                project_id: String::new(),
                cwd: None,
                cols: 80,
                rows: 24,
                initial_command: None,
            }),
        )
        .await
        .unwrap();

    let mut got_initial = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while got_initial.len() < 2 {
        assert!(tokio::time::Instant::now() < deadline);
        if let Ok(TerminalStreamEvent::Data { stream_seq, .. }) =
            tokio::time::timeout(Duration::from_millis(200), term_rx.recv())
                .await
                .unwrap()
        {
            got_initial.push(stream_seq);
        }
    }
    assert_eq!(got_initial, vec![1, 2]);
    assert_eq!(sess.last_terminal_seq(9), 2);

    // #1418: Reconnect replays missed seqs 3..=5 after Attached(latest=5); duplicate 2 is dropped.
    cut_first.notify_one();
    let mut replayed = Vec::new();
    let replay_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while replayed.len() < 3 {
        assert!(
            tokio::time::Instant::now() < replay_deadline,
            "missed PTY chunks dropped after Attach! got {replayed:?}"
        );
        sess.check_connection();
        if let Ok(Ok(TerminalStreamEvent::Data { stream_seq, .. })) =
            tokio::time::timeout(Duration::from_millis(50), term_rx.recv()).await
        {
            replayed.push(stream_seq);
        }
    }
    assert_eq!(replayed, vec![3, 4, 5]);
    assert_eq!(sess.last_terminal_seq(9), 5);

    // #1417: write_terminal_input retries transient HostBusy and succeeds cleanly.
    let rounds = sess.write_terminal_input("c-term", 9, b"hi").await.unwrap();
    assert_eq!(rounds, 1);
    assert_eq!(write_calls.load(Ordering::Acquire), 2);

    // #1417: Resize coalescer retries transient HostBusy with backoff, then exits on NotFound (0 spin).
    let resizer = sess.spawn_terminal_resize_coalescer("c-term", 9);
    resizer.resize(100, 30);
    let busy_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while resize_calls.load(Ordering::Acquire) < 2 {
        assert!(tokio::time::Instant::now() < busy_deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(resize_calls.load(Ordering::Acquire), 2);

    resize_mode.store(1, Ordering::Release);
    resizer.resize(110, 35);
    let nf_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while resize_calls.load(Ordering::Acquire) < 3 {
        assert!(tokio::time::Instant::now() < nf_deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    resizer.resize(120, 40);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        resize_calls.load(Ordering::Acquire),
        3,
        "NotFound must terminate resize coalescer immediately with 0 spin"
    );

    // Shutdown exits a live resize coalescer cleanly without busy-spinning.
    let resizer2 = sess.spawn_terminal_resize_coalescer("c-term", 9);
    sess.shutdown();
    resizer2.resize(130, 45);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(resize_calls.load(Ordering::Acquire), 3);
}

#[tokio::test]
async fn bootstrap_cold_cross_os_measures_caches_and_invalidates_on_version_mismatch() {
    let dir = std::env::temp_dir().join(format!("sage-helper-cold-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let linux_bin = dir.join("sage-host-linux-x86_64");
    let bytes = b"linux-remote-helper-payload";
    std::fs::write(&linux_bin, bytes).unwrap();
    let linux_sha = sha256_hex(bytes);

    let probe_stdout = format!(
        "Linux\nx86_64\nBIN=/home/u/.sage/bin/sage-host-0.2.0\nVER={}\nSUM={linux_sha}\nWAY=0\n",
        host_version_line("0.2.0")
    );
    let exec = CountingBootstrapExec {
        probe_stdout,
        probes: AtomicUsize::new(0),
        uploads: AtomicUsize::new(0),
    };
    let cache = HelperCache::new();
    let host_id = HostInstanceId::new();

    // Cold connect with local_sha256_hint=None probes once and caches the resolved remote helper.
    let bin_path = linux_bin.clone();
    let sha_c = linux_sha.clone();
    let (_cold_bin, cold_report) = ensure_remote_binary_cached_measured(
        &exec,
        CachedBootstrapTarget {
            version: "0.2.0",
            route_key: "ssh:u@linux-box:22",
            expected_host_id: Some(host_id),
            local_sha256_hint: None,
            checksum: None,
        },
        &cache,
        move |os, arch| {
            assert_eq!((os, arch), (RemoteOsKind::Linux, RemoteArch::X86_64));
            Ok(LocalHelper {
                path: bin_path,
                sha256_hex: sha_c,
            })
        },
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(!cold_report.reused_cached_helper);
    assert_eq!(cold_report.subprocess_count, 1);
    assert_eq!(exec.probes.load(Ordering::Acquire), 1);

    // Warm reconnect using target remote (Linux, x86_64) SHA-256 hits cache with 0 subprocesses.
    let (_warm_bin, warm_report) = ensure_remote_binary_cached_measured(
        &exec,
        CachedBootstrapTarget {
            version: "0.2.0",
            route_key: "ssh:u@linux-box:22",
            expected_host_id: Some(host_id),
            local_sha256_hint: Some(&linux_sha),
            checksum: None,
        },
        &cache,
        |_, _| Err("should not resolve local helper on warm hit".into()),
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(warm_report.reused_cached_helper);
    assert_eq!(warm_report.subprocess_count, 0);
    assert_eq!(exec.probes.load(Ordering::Acquire), 1);

    // Handshake VersionMismatch strictly invalidates the cached helper so next connect re-probes.
    cache.invalidate_on_error(
        "ssh:u@linux-box:22",
        Some(host_id),
        &TransportError::Rpc(HostRpcError::VersionMismatch {
            client_version: 2,
            host_version: 1,
        }),
    );
    let bin_path2 = linux_bin.clone();
    let sha_c2 = linux_sha.clone();
    let (_post_inv, inv_report) = ensure_remote_binary_cached_measured(
        &exec,
        CachedBootstrapTarget {
            version: "0.2.0",
            route_key: "ssh:u@linux-box:22",
            expected_host_id: Some(host_id),
            local_sha256_hint: Some(&linux_sha),
            checksum: None,
        },
        &cache,
        move |_, _| {
            Ok(LocalHelper {
                path: bin_path2,
                sha256_hex: sha_c2,
            })
        },
        &mut |_| {},
    )
    .await
    .unwrap();
    assert!(!inv_report.reused_cached_helper);
    assert_eq!(exec.probes.load(Ordering::Acquire), 2);
    let _ = std::fs::remove_dir_all(&dir);
}
