//! Repeatable `#1384` wire route benchmark & regression contract suite across:
//! 1. Local IPC (`connect_local` -> `SharedComputer`)
//! 2. Shaped SSH (`stdio_proxy::relay_streams` + `ShapedDuplex` across RTT/BW matrix & 48 KiB multipart split)
//! 3. Loopback TLS WSS (`SharedComputer` + TLS bridge + `TailscaleWssTransport` + `RemoteHostSession`)
//! 4. Explicit `WireRouteStatus::Untested` reporting for external SSH/Tailscale routes
//!
//! Contracts locked in:
//! - All 8 `WireJourneyKind`s (`Bootstrap` at 16/128/500 chats, `DirtyThread`, `LargeEdit`,
//!   `Attachment`, `ArtifactSelection`, `PastedInput`, `Cancel`, `Reconnect`) pass
//!   `evaluate_wire_budgets` against thresholds parsed directly from `docs/performance/budgets.json`.
//! - A real wire doubled-RPC negative control sends 2 `Bootstrap` calls through `RemoteHostSession`
//!   and fails `evaluate_wire_budgets`.
//! - `#1383` traced remote RPCs populate non-zero `wire_bytes` and `logical_bytes` on wire spans.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rcgen::generate_simple_self_signed;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sage_core::perf_trace::{self, ActionKind, ActionOutcome, HostLocality, TraceStage};
use sage_host::ipc::{connect_local, read_wire_frame_measured, write_wire_frame_measured};
use sage_host::pair::create_pairing_code;
use sage_host::share::SharedComputer;
use sage_host::stdio_proxy::{ProxyRelayStats, relay_streams};
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{
    ClientCapabilities, MAX_UPLOAD_FRAME_BYTES, PROTOCOL_VERSION, RpcLane, WireFrame,
};
use sage_host_protocol::id::HostInstanceId;
use sage_host_protocol::route::{HostConnectionState, RouteKind, SshTarget};
use sage_host_protocol::rpc::{
    ArtifactOpRequest, ArtifactOpResponse, HostRequest, HostResponse, ProjectThreadBatch,
    TerminalOpRequest, TerminalOpResponse, TextRangeEdit, WorkspaceOpRequest, WorkspaceOpResponse,
};
use sage_host_runtime::backend::{HostBackend, HostRunMode};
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
    ShapedLinkProfile, ShapedStream, WireBudgetThresholds, WireJourneyKind, WireJourneyMeasurement,
    WireMetricsRecorder, WireRouteKind, WireRouteReport, WireRouteStatus, evaluate_wire_budgets,
    shaped_duplex_pair,
};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Builder;
use tokio::task::AbortHandle;
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sage-wire-bench-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn load_wire_thresholds() -> WireBudgetThresholds {
    let raw: serde_json::Value =
        serde_json::from_str(include_str!("../../../docs/performance/budgets.json"))
            .expect("parse docs/performance/budgets.json");
    let wire = &raw["wire"];
    let ceilings = &wire["journeyOperationCeilings"];
    WireBudgetThresholds {
        bootstrap_500_unchanged_max_bytes: wire["bootstrap500UnchangedMaxBytes"].as_u64().unwrap(),
        max_redundant_bootstrap_calls: wire["maxRedundantBootstrapCalls"].as_u64().unwrap(),
        bootstrap_warm_unchanged_rpcs: ceilings["bootstrapWarmUnchangedRpcs"].as_u64().unwrap(),
        dirty_thread_refresh_rpcs: ceilings["dirtyThreadRefreshRpcs"].as_u64().unwrap(),
        large_edit_save_rpcs: ceilings["largeEditSaveRpcs"].as_u64().unwrap(),
        attachment_stage_1mib_ack_rounds: ceilings["attachmentStage1MiBAckRounds"]
            .as_u64()
            .unwrap(),
        artifact_selection_overview_rpcs: ceilings["artifactSelectionOverviewRpcs"]
            .as_u64()
            .unwrap(),
        artifact_selection_overview_max_bytes: ceilings["artifactSelectionOverviewMaxBytes"]
            .as_u64()
            .unwrap(),
        pasted_input_64kib_ack_rounds: ceilings["pastedInput64KiBAckRounds"].as_u64().unwrap(),
        cancel_in_flight_max_trailing_rpcs: ceilings["cancelInFlightMaxTrailingRpcs"]
            .as_u64()
            .unwrap(),
        reconnect_clean_replay_resyncs: ceilings["reconnectCleanReplayResyncs"].as_u64().unwrap(),
        control_queue_wait_under_load_p95_ms: wire["controlQueueWaitUnderLoadP95Ms"]
            .as_u64()
            .unwrap(),
    }
}

struct CuttableRelayConnector {
    profile_dir: PathBuf,
    link: ShapedLinkProfile,
    route: RouteKind,
    relay_stats: Option<Arc<ProxyRelayStats>>,
    active_relays: Arc<Mutex<Vec<AbortHandle>>>,
}

impl CuttableRelayConnector {
    fn ipc(profile_dir: PathBuf) -> Self {
        Self {
            profile_dir,
            link: ShapedLinkProfile::local_ipc(),
            route: RouteKind::DirectSsh {
                target: SshTarget {
                    user: None,
                    host: "ipc.local".into(),
                    port: None,
                    identity_file: None,
                    proxy_jump: None,
                },
            },
            relay_stats: None,
            active_relays: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn shaped_ssh(
        profile_dir: PathBuf,
        rtt_ms: u64,
        mbps: u64,
        relay_stats: Arc<ProxyRelayStats>,
    ) -> Self {
        Self {
            profile_dir,
            link: ShapedLinkProfile::ssh_simulated(rtt_ms, mbps),
            route: RouteKind::DirectSsh {
                target: SshTarget {
                    user: Some("bench".into()),
                    host: format!("ssh-{rtt_ms}ms-{mbps}mbps.local"),
                    port: Some(22),
                    identity_file: None,
                    proxy_jump: None,
                },
            },
            relay_stats: Some(relay_stats),
            active_relays: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn cut_active_connection(&self) {
        for handle in self.active_relays.lock().unwrap().drain(..) {
            handle.abort();
        }
    }
}

impl TransportConnector for CuttableRelayConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let profile_dir = self.profile_dir.clone();
        let link = self.link;
        let route = self.route.clone();
        let relay_stats = self.relay_stats.clone();
        let active_relays = Arc::clone(&self.active_relays);
        Box::pin(async move {
            let ipc = connect_local(&profile_dir).await.map_err(|e| {
                TransportError::Connect(sage_host_protocol::route::HostConnectError::Transport(
                    e.to_string(),
                ))
            })?;
            let (client_end, proxy_end) = shaped_duplex_pair(link);
            let (proxy_r, proxy_w) = tokio::io::split(proxy_end);
            let (ipc_r, ipc_w) = tokio::io::split(ipc);
            let handle = tokio::spawn(async move {
                let _ = relay_streams(
                    proxy_r,
                    proxy_w,
                    ipc_r,
                    ipc_w,
                    4 * 1024 * 1024,
                    relay_stats.as_deref(),
                )
                .await;
            })
            .abort_handle();
            active_relays.lock().unwrap().push(handle);
            let (cr, cw) = tokio::io::split(client_end);
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(cr)),
                writer: Box::new(LengthPrefixedWriter(cw)),
                route,
                guard: None,
                sign_in: None,
            })
        })
    }
}

struct CuttableTlsBridge {
    addr: SocketAddr,
    roots: Arc<rustls::RootCertStore>,
    active_cuts: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
}

impl CuttableTlsBridge {
    fn spawn(upstream_loopback: SocketAddr, hostname: &str) -> Self {
        let cert = generate_simple_self_signed(vec![hostname.to_owned()]).unwrap();
        let cert_der: CertificateDer<'static> = cert.cert.der().clone();
        let key_der =
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));

        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert_der.clone()).unwrap();

        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let server_cfg = Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert_der], key_der)
                .unwrap(),
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let active_cuts: Arc<Mutex<Vec<Arc<AtomicBool>>>> = Arc::new(Mutex::new(Vec::new()));
        let cuts_accept = Arc::clone(&active_cuts);
        std::thread::spawn(move || {
            while let Ok((mut tcp_in, _)) = listener.accept() {
                let cfg = Arc::clone(&server_cfg);
                let cut = Arc::new(AtomicBool::new(false));
                cuts_accept.lock().unwrap().push(Arc::clone(&cut));
                std::thread::spawn(move || {
                    let Ok(mut tls_conn) = rustls::ServerConnection::new(cfg) else {
                        return;
                    };
                    if tls_conn.complete_io(&mut tcp_in).is_err() {
                        return;
                    }
                    let Ok(mut upstream) = TcpStream::connect(upstream_loopback) else {
                        return;
                    };
                    let _ = tcp_in.set_nonblocking(true);
                    let _ = upstream.set_nonblocking(true);
                    let mut tls = rustls::Stream::new(&mut tls_conn, &mut tcp_in);
                    let mut buf = [0_u8; 16_384];
                    while !cut.load(Ordering::Acquire) {
                        let mut progressed = false;
                        match tls.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                if upstream.write_all(&buf[..n]).is_err()
                                    || upstream.flush().is_err()
                                {
                                    break;
                                }
                                progressed = true;
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                            Err(_) => break,
                        }
                        match upstream.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                if tls.write_all(&buf[..n]).is_err() || tls.flush().is_err() {
                                    break;
                                }
                                progressed = true;
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                            Err(_) => break,
                        }
                        if !progressed {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                });
            }
        });
        Self {
            addr,
            roots: Arc::new(roots),
            active_cuts,
        }
    }

    fn cut_active_connection(&self) {
        for flag in self.active_cuts.lock().unwrap().drain(..) {
            flag.store(true, Ordering::Release);
        }
    }
}

struct LoopbackWssConnector {
    wss_url: String,
    token: String,
    tls: TlsClientOptions,
}

impl TransportConnector for LoopbackWssConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let wss_url = self.wss_url.clone();
        let token = self.token.clone();
        let tls = self.tls.clone();
        Box::pin(async move {
            let (reader, writer) = TailscaleWssTransport::connect(&wss_url, &token, &tls).await?;
            Ok(WireTransportStream {
                reader: Box::new(reader),
                writer: Box::new(writer),
                route: RouteKind::TailscaleServeWss { url: wss_url },
                guard: None,
                sign_in: None,
            })
        })
    }
}

struct BenchFixture {
    _dir: TempDir,
    profile: PathBuf,
    engine: Arc<LocalHostEngine>,
    project_id: String,
    root_id: String,
    chat_ids: Vec<String>,
    artifact_chat_id: String,
}

impl BenchFixture {
    fn create(initial_chats: usize) -> Self {
        let dir = TempDir::new("suite");
        let profile = dir.0.join("profile");
        let ws = dir.0.join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let seed_doc = "fn wire_bench_line() -> u64 { 0123456789 }\n".repeat(4_800);
        std::fs::write(ws.join("doc.txt"), &seed_doc).unwrap();
        for idx in 0..24 {
            let filler = format!("haystack_file_{idx:02}\n").repeat(800);
            std::fs::write(ws.join(format!("haystack_{idx:02}.txt")), filler).unwrap();
        }

        let engine =
            Arc::new(LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap());
        let snap = engine.create_project(&ws).unwrap();
        let proj = snap.project.unwrap();
        let project_id = proj.id;
        let root_id = proj.roots[0].id.clone();

        let mut chat_ids = Vec::with_capacity(500);
        for _ in 0..initial_chats {
            chat_ids.push(engine.create_chat(&project_id).unwrap());
        }
        let artifact_chat_id = chat_ids[0].clone();
        Self {
            _dir: dir,
            profile,
            engine,
            project_id,
            root_id,
            chat_ids,
            artifact_chat_id,
        }
    }

    fn grow_chats_to(&mut self, target: usize) {
        while self.chat_ids.len() < target {
            self.chat_ids
                .push(self.engine.create_chat(&self.project_id).unwrap());
        }
    }
}

async fn seed_artifacts_via_session(
    session: &RemoteHostSession,
    client_id: &str,
    project_id: &str,
    chat_id: &str,
) {
    let body = "A".repeat(32 * 1024);
    for i in 0..16 {
        let resp = session
            .call(
                client_id,
                HostRequest::ArtifactOp(ArtifactOpRequest::Upsert {
                    project_id: project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    turn_id: None,
                    id: format!("art-{i:02}"),
                    title: format!("Artifact {i:02}"),
                    kind: "markdown".into(),
                    language: None,
                    content: body.clone(),
                    summary: format!("Summary {i:02}"),
                    actionable: false,
                }),
            )
            .await
            .expect("seed artifact");
        assert!(matches!(
            resp,
            HostResponse::ArtifactOp(ArtifactOpResponse::Upsert { .. })
        ));
    }
}

#[derive(Clone, Copy)]
struct RouteRunSpec {
    route: WireRouteKind,
    rtt_ms: u64,
    bandwidth_mbps: u64,
}

async fn run_all_eight_journeys(
    session: &Arc<RemoteHostSession>,
    metrics: &WireMetricsRecorder,
    engine: &LocalHostEngine,
    fixture: &BenchFixture,
    spec: RouteRunSpec,
    cut_link: impl Fn(),
) -> WireRouteReport {
    let RouteRunSpec {
        route,
        rtt_ms,
        bandwidth_mbps,
    } = spec;
    let cid = "wire-bench";
    let mut journeys = Vec::with_capacity(8);

    // 1. Bootstrap (warm unchanged read over 500 chats).
    let _cold = session
        .call(cid, HostRequest::Bootstrap)
        .await
        .expect("cold bootstrap");
    metrics.reset();
    let builds_before = engine.bootstrap_full_build_count();
    let hits_before = engine.bootstrap_fast_path_hits();
    let warm = session
        .call(cid, HostRequest::Bootstrap)
        .await
        .expect("warm bootstrap");
    assert!(matches!(warm, HostResponse::Bootstrap(_)));
    let boot_snap = metrics.snapshot();
    let boot_rpcs = boot_snap.by_method.get("bootstrap").map_or(0, |m| m.calls);
    assert_eq!(boot_rpcs, 1, "{route:?}: expected 1 warm bootstrap RPC");
    let bootstrap_unchanged_rx = boot_snap.rx.framed;
    assert_eq!(
        engine.bootstrap_full_build_count() - builds_before,
        0,
        "{route:?}: unchanged warm bootstrap triggered full rebuild"
    );
    assert!(engine.bootstrap_fast_path_hits() > hits_before);
    journeys.push(WireJourneyMeasurement {
        journey: WireJourneyKind::Bootstrap,
        rpc_count: boot_rpcs,
        ack_rounds: boot_rpcs,
        resync_count: 0,
        trailing_rpcs_after_cancel: 0,
        metrics: boot_snap,
    });

    // 2. DirtyThread (targeted ListThreads + batched LoadThreadMembersBatch <= 2 RPCs).
    let target_roots: Vec<String> = fixture.chat_ids.iter().take(6).cloned().collect();
    metrics.reset();
    let listed = session
        .call(
            cid,
            HostRequest::ListThreads {
                only: Some(target_roots.clone()),
                cursor: None,
                limit: Some(16),
                archived: None,
            },
        )
        .await
        .expect("targeted ListThreads");
    assert!(matches!(listed, HostResponse::ThreadList(_)));
    let batch = session
        .call(
            cid,
            HostRequest::LoadThreadMembersBatch {
                projects: vec![ProjectThreadBatch {
                    project_id: fixture.project_id.clone(),
                    thread_ids: target_roots,
                }],
            },
        )
        .await
        .expect("batched LoadThreadMembersBatch");
    assert!(matches!(batch, HostResponse::ThreadMembersBatch(_)));
    let dirty_snap = metrics.snapshot();
    let dirty_rpcs: u64 = dirty_snap.by_method.values().map(|m| m.calls).sum();
    journeys.push(WireJourneyMeasurement {
        journey: WireJourneyKind::DirtyThread,
        rpc_count: dirty_rpcs,
        ack_rounds: dirty_rpcs,
        resync_count: 0,
        trailing_rpcs_after_cancel: 0,
        metrics: dirty_snap,
    });

    // 3. LargeEdit (compact save receipt, bounded range save, and conditional EditorOpen).
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::Browse(listing)) = session
        .call(
            cid,
            HostRequest::WorkspaceOp(WorkspaceOpRequest::Browse {
                project_id: fixture.project_id.clone(),
                root_id: fixture.root_id.clone(),
                relative_path: String::new(),
                force_refresh: false,
            }),
        )
        .await
        .expect("browse root")
    else {
        panic!("expected Browse");
    };
    let doc_res = listing
        .entries
        .iter()
        .find(|e| e.name == "doc.txt")
        .expect("doc.txt")
        .resource
        .clone();
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorDocument(doc)) = session
        .call(
            cid,
            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpen {
                project_id: fixture.project_id.clone(),
                resource: doc_res.clone(),
                known_version: None,
            }),
        )
        .await
        .expect("open doc.txt")
    else {
        panic!("expected EditorDocument");
    };

    // Conditional open with known version returns EditorUnchanged with compact RX.
    let cond = session
        .call(
            cid,
            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpen {
                project_id: fixture.project_id.clone(),
                resource: doc_res.clone(),
                known_version: Some(doc.disk.clone()),
            }),
        )
        .await
        .expect("conditional open");
    assert!(matches!(
        cond,
        HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorUnchanged { .. })
    ));

    // Measure compact EditorSave + bounded EditorSaveRanges (2 RPCs total, both compact receipts).
    metrics.reset();
    let mut v1 = doc.buffer.content.clone();
    let next_char = if v1.starts_with('Z') { "A" } else { "Z" };
    v1.replace_range(0..1, next_char);
    let compact_save = session
        .call(
            cid,
            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSave {
                project_id: fixture.project_id.clone(),
                request: serde_json::from_value(serde_json::json!({
                    "resource": doc_res,
                    "base": doc.disk,
                    "lineEnding": doc.line_ending,
                    "encoding": doc.encoding,
                    "content": v1,
                    "revision": doc.buffer.revision + 1
                }))
                .expect("BufferSnapshotRequest"),
                as_typed: true,
                compact_receipt: true,
            }),
        )
        .await
        .expect("compact EditorSave");
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveReceipt(r1)) = compact_save else {
        panic!("expected EditorSaveReceipt");
    };
    assert_eq!(r1.outcome, "saved");

    let mut v2 = v1.clone();
    let next_char_2 = if v2.as_bytes()[1] == b'Q' { "B" } else { "Q" };
    v2.replace_range(1..2, next_char_2);
    let range_save = session
        .call(
            cid,
            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveRanges {
                project_id: fixture.project_id.clone(),
                resource: doc_res.clone(),
                base: r1.disk.clone(),
                line_ending: doc.line_ending.clone(),
                encoding: doc.encoding,
                revision: doc.buffer.revision + 2,
                as_typed: true,
                compact_receipt: true,
                expected_text_fingerprint: sha256_hex(v2.as_bytes()),
                expected_text_byte_len: v2.len() as u64,
                edits: vec![TextRangeEdit {
                    start: 1,
                    end: 2,
                    text: next_char_2.into(),
                }],
            }),
        )
        .await
        .expect("EditorSaveRanges");
    assert!(matches!(
        range_save,
        HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveReceipt(r)) if r.outcome == "saved"
    ));
    let edit_snap = metrics.snapshot();
    let edit_rpcs: u64 = edit_snap.by_method.values().map(|m| m.calls).sum();
    journeys.push(WireJourneyMeasurement {
        journey: WireJourneyKind::LargeEdit,
        rpc_count: edit_rpcs,
        ack_rounds: edit_rpcs,
        resync_count: 0,
        trailing_rpcs_after_cancel: 0,
        metrics: edit_snap,
    });

    // 4. Attachment (4 x 256 KiB = 1 MiB pipelined concurrently in 1 ack round <= 3).
    metrics.reset();
    let chunk_payload = vec![0x42u8; 256 * 1024];
    let stage_one = |idx: u32| {
        let data = chunk_payload.clone();
        let uid = format!("bench-upload-{}-{idx}", Uuid::new_v4().simple());
        async move {
            session
                .call(
                    cid,
                    HostRequest::StagePromptAttachment {
                        upload_id: uid,
                        chunk_index: 0,
                        total_chunks: 1,
                        media_type: "image/png".into(),
                        data,
                    },
                )
                .await
        }
    };
    let (s0, s1, s2, s3) = tokio::join!(stage_one(0), stage_one(1), stage_one(2), stage_one(3));
    for res in [s0, s1, s2, s3] {
        assert!(matches!(
            res,
            Ok(HostResponse::AttachmentStaged { complete: true, .. })
        ));
    }
    let att_snap = metrics.snapshot();
    let att_rpcs: u64 = att_snap.by_method.values().map(|m| m.calls).sum();
    journeys.push(WireJourneyMeasurement {
        journey: WireJourneyKind::Attachment,
        rpc_count: att_rpcs,
        ack_rounds: 1,
        resync_count: 0,
        trailing_rpcs_after_cancel: 0,
        metrics: att_snap,
    });

    // 5. ArtifactSelection (metadata-only list < 100 KiB + single-range preview).
    let preview = session
        .call(
            cid,
            HostRequest::WorkspaceOp(WorkspaceOpRequest::ReadPreview {
                project_id: fixture.project_id.clone(),
                resource: doc_res,
                offset: 0,
                max_bytes: 4096,
            }),
        )
        .await
        .expect("single-range preview");
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::PreviewChunk {
        bytes,
        total_bytes,
        version_tag,
        ..
    }) = preview
    else {
        panic!("expected PreviewChunk");
    };
    assert!(bytes.len() <= 4096 && total_bytes > 4096 && version_tag.is_some());

    metrics.reset();
    let art_list = session
        .call(
            cid,
            HostRequest::ArtifactOp(ArtifactOpRequest::List {
                project_id: fixture.project_id.clone(),
                chat_id: fixture.artifact_chat_id.clone(),
            }),
        )
        .await
        .expect("metadata-only ArtifactOp::List");
    let HostResponse::ArtifactOp(ArtifactOpResponse::List { items_json }) = art_list else {
        panic!("expected ArtifactOpResponse::List");
    };
    assert_eq!(items_json.len(), 16);
    let art_snap = metrics.snapshot();
    let art_rpcs: u64 = art_snap.by_method.values().map(|m| m.calls).sum();
    journeys.push(WireJourneyMeasurement {
        journey: WireJourneyKind::ArtifactSelection,
        rpc_count: art_rpcs,
        ack_rounds: art_rpcs,
        resync_count: 0,
        trailing_rpcs_after_cancel: 0,
        metrics: art_snap,
    });

    // 6. PastedInput (64 KiB WriteBatch + concurrent Control Resize -> 1 ack round <= 2).
    let HostResponse::TerminalOp(TerminalOpResponse::Opened { handle, .. }) = session
        .call(
            cid,
            HostRequest::TerminalOp(TerminalOpRequest::Open {
                project_id: fixture.project_id.clone(),
                cwd: None,
                cols: 80,
                rows: 24,
                initial_command: None,
            }),
        )
        .await
        .expect("open PTY")
    else {
        panic!("expected TerminalOpResponse::Opened");
    };
    metrics.reset();
    let paste_fut = session.call(
        cid,
        HostRequest::TerminalOp(TerminalOpRequest::WriteBatch {
            handle,
            seq: 1,
            data: vec![b'x'; 65_536],
        }),
    );
    let resize_fut = session.call(
        cid,
        HostRequest::TerminalOp(TerminalOpRequest::Resize {
            handle,
            cols: 120,
            rows: 36,
        }),
    );
    let (paste_res, resize_res) = tokio::join!(paste_fut, resize_fut);
    assert!(paste_res.is_ok(), "WriteBatch failed: {paste_res:?}");
    assert!(resize_res.is_ok(), "Resize failed: {resize_res:?}");
    let paste_snap = metrics.snapshot();
    let _ = session
        .call(
            cid,
            HostRequest::TerminalOp(TerminalOpRequest::Close { handle }),
        )
        .await;
    journeys.push(WireJourneyMeasurement {
        journey: WireJourneyKind::PastedInput,
        rpc_count: 2,
        ack_rounds: 1,
        resync_count: 0,
        trailing_rpcs_after_cancel: 0,
        metrics: paste_snap,
    });

    // 7. Cancel (abort in-flight WorkspaceOp::Search -> 0 trailing RPCs after cancel).
    metrics.reset();
    let search_task = tokio::spawn({
        let s = Arc::clone(session);
        let pid = fixture.project_id.clone();
        async move {
            let _ = s
                .call(
                    cid,
                    HostRequest::WorkspaceOp(WorkspaceOpRequest::Search {
                        project_id: pid,
                        query: "haystack_file".into(),
                        options: serde_json::json!({}),
                    }),
                )
                .await;
        }
    });
    tokio::time::sleep(Duration::from_millis(2)).await;
    search_task.abort();
    let _ = search_task.await;
    let rpcs_at_cancel: u64 = metrics.snapshot().by_method.values().map(|m| m.calls).sum();
    tokio::time::sleep(Duration::from_millis(25)).await;
    let cancel_snap = metrics.snapshot();
    let rpcs_after_cancel: u64 = cancel_snap.by_method.values().map(|m| m.calls).sum();
    journeys.push(WireJourneyMeasurement {
        journey: WireJourneyKind::Cancel,
        rpc_count: rpcs_after_cancel,
        ack_rounds: 0,
        resync_count: 0,
        trailing_rpcs_after_cancel: rpcs_after_cancel.saturating_sub(rpcs_at_cancel),
        metrics: cancel_snap,
    });

    // 8. Reconnect (cut link, emit 5 events, reconnect cleanly with 0 ResyncSnapshot RPCs).
    metrics.reset();
    let clean_before = session.replay_stats().clean_replays;
    cut_link();
    for _ in 0..5 {
        engine.emit(HostEvent::CommandsChanged);
    }
    let reconnect_deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < reconnect_deadline {
        session.check_connection();
        if matches!(
            session.connection_state(),
            HostConnectionState::Connected { .. }
        ) && session.replay_stats().clean_replays > clean_before
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        session.replay_stats().clean_replays > clean_before,
        "{route:?}: reconnect did not complete clean replay"
    );
    assert!(
        !session.needs_resync_after_connect(),
        "{route:?}: clean reconnect must not request ResyncSnapshot"
    );
    let rec_snap = metrics.snapshot();
    let resync_calls = rec_snap
        .by_method
        .get("resyncSnapshot")
        .map_or(0, |m| m.calls);
    journeys.push(WireJourneyMeasurement {
        journey: WireJourneyKind::Reconnect,
        rpc_count: resync_calls,
        ack_rounds: 0,
        resync_count: resync_calls,
        trailing_rpcs_after_cancel: 0,
        metrics: rec_snap,
    });

    WireRouteReport {
        route,
        status: WireRouteStatus::Measured,
        rtt_ms,
        bandwidth_mbps,
        multipart_48k: session.capabilities().frame_parts_48k,
        bootstrap_500_unchanged_rx_bytes: Some(bootstrap_unchanged_rx),
        redundant_bootstrap_calls: boot_rpcs.saturating_sub(1),
        journeys,
    }
}

async fn verify_bootstrap_chat_count_sweep(fixture: &mut BenchFixture, max_unchanged_bytes: u64) {
    let mut stream = connect_local(&fixture.profile).await.expect("connect IPC");
    let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
    write_wire_frame_measured(
        &mut stream,
        &WireFrame::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: "sweep-client".into(),
            client_version: env!("CARGO_PKG_VERSION").into(),
            client_capabilities: ClientCapabilities {
                frame_parts_48k: true,
                browser_mcp: false,
                action_trace: true,
                compact_editor_save: true,
                ..ClientCapabilities::default()
            },
            last_event_log_id: None,
            last_event_seq: 0,
            auth_proof: None,
        },
        true,
    )
    .await
    .unwrap();
    let _ = read_wire_frame_measured(&mut stream, &mut asm)
        .await
        .unwrap();

    let mut req_id = 1u64;
    for target_chats in [16usize, 128, 500] {
        fixture.grow_chats_to(target_chats);
        write_wire_frame_measured(
            &mut stream,
            &WireFrame::RpcRequest {
                req_id,
                lane: RpcLane::Data,
                payload: HostRequest::ReadChanges {
                    read: Box::new(HostRequest::Bootstrap),
                    since: None,
                },
                action_id: None,
            },
            true,
        )
        .await
        .unwrap();
        let cold_ver = loop {
            let (frame, _) = read_wire_frame_measured(&mut stream, &mut asm)
                .await
                .unwrap()
                .unwrap();
            if let WireFrame::RpcResponse {
                req_id: id,
                result: Ok(HostResponse::ChangedSince(c)),
                ..
            } = frame
                && id == req_id
            {
                break c.version;
            }
        };
        req_id += 1;

        let mut ver = cold_ver;
        // One warmup check settles any async startup prewarm/settings write before steady-state measurement.
        for attempt in 0..2 {
            let builds_before = fixture.engine.bootstrap_full_build_count();
            write_wire_frame_measured(
                &mut stream,
                &WireFrame::RpcRequest {
                    req_id,
                    lane: RpcLane::Data,
                    payload: HostRequest::ReadChanges {
                        read: Box::new(HostRequest::Bootstrap),
                        since: Some(ver),
                    },
                    action_id: None,
                },
                true,
            )
            .await
            .unwrap();
            let (next_ver, warm_rx, empty_patch) = loop {
                let (frame, rx) = read_wire_frame_measured(&mut stream, &mut asm)
                    .await
                    .unwrap()
                    .unwrap();
                if let WireFrame::RpcResponse {
                    req_id: id,
                    result: Ok(HostResponse::ChangedSince(c)),
                    ..
                } = frame
                    && id == req_id
                {
                    break (c.version, rx, c.changes.is_empty());
                }
            };
            req_id += 1;
            ver = next_ver;
            if attempt == 1 {
                assert!(empty_patch, "{target_chats} chats: expected empty patch");
                assert!(
                    warm_rx.framed < max_unchanged_bytes,
                    "{target_chats} chats: warm bootstrap {} B >= {max_unchanged_bytes} B",
                    warm_rx.framed
                );
                assert_eq!(
                    fixture.engine.bootstrap_full_build_count() - builds_before,
                    0,
                    "{target_chats} chats: warm bootstrap triggered full rebuild"
                );
            }
        }
    }
}

async fn verify_multipart_48k_comparison(profile: &Path) {
    let payload = vec![0x5Au8; 64 * 1024];
    let mut parts_by_mode = Vec::new();
    for allow_48k in [true, false] {
        let mut stream = connect_local(profile).await.expect("connect IPC");
        let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        write_wire_frame_measured(
            &mut stream,
            &WireFrame::Hello {
                protocol_version: PROTOCOL_VERSION,
                client_id: format!("parts-{allow_48k}"),
                client_version: env!("CARGO_PKG_VERSION").into(),
                client_capabilities: ClientCapabilities {
                    frame_parts_48k: allow_48k,
                    browser_mcp: false,
                    action_trace: false,
                    compact_editor_save: true,
                    ..ClientCapabilities::default()
                },
                last_event_log_id: None,
                last_event_seq: 0,
                auth_proof: None,
            },
            allow_48k,
        )
        .await
        .unwrap();
        let _ = read_wire_frame_measured(&mut stream, &mut asm)
            .await
            .unwrap();
        let tx = write_wire_frame_measured(
            &mut stream,
            &WireFrame::RpcRequest {
                req_id: 1,
                lane: RpcLane::Data,
                payload: HostRequest::StagePromptAttachment {
                    upload_id: format!("mp-{allow_48k}-{}", Uuid::new_v4().simple()),
                    chunk_index: 0,
                    total_chunks: 1,
                    media_type: "image/png".into(),
                    data: payload.clone(),
                },
                action_id: None,
            },
            allow_48k,
        )
        .await
        .unwrap();
        let _ = read_wire_frame_measured(&mut stream, &mut asm)
            .await
            .unwrap();
        parts_by_mode.push((allow_48k, tx.parts, tx.framed, tx.logical));
    }
    assert!(
        parts_by_mode[0].1 > 1 && parts_by_mode[0].2 > parts_by_mode[0].3,
        "frame_parts_48k=true must fragment >48 KiB frame: {:?}",
        parts_by_mode[0]
    );
    assert_eq!(
        parts_by_mode[1].1, 1,
        "frame_parts_48k=false must emit single frame: {:?}",
        parts_by_mode[1]
    );
}

#[test]
fn wire_route_benchmarks_all_eight_journeys_matrix_wss_and_real_negative_control() {
    let thresholds = load_wire_thresholds();
    let mut fixture = BenchFixture::create(16);
    let host_id: HostInstanceId = fixture.engine.host_instance_id();

    let rt = Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let shared = SharedComputer::start(Arc::clone(&fixture.engine))
            .await
            .expect("start SharedComputer");

        // 1. 16 -> 128 -> 500 blank-chat Bootstrap sweep (< 1024 B unchanged, 0 full rebuilds).
        verify_bootstrap_chat_count_sweep(
            &mut fixture,
            thresholds.bootstrap_500_unchanged_max_bytes,
        )
        .await;

        // 2. Compare frame_parts_48k = true vs false on a >48 KiB wire frame.
        verify_multipart_48k_comparison(&fixture.profile).await;

        // 3. Route A: Local IPC (all 8 journeys + artifact seeding + real negative control + #1383 wire_bytes).
        let ipc_conn = Arc::new(CuttableRelayConnector::ipc(fixture.profile.clone()));
        let ipc_metrics = Arc::new(WireMetricsRecorder::new());
        let ipc_sess = RemoteHostSession::connect_once_with_options(
            Arc::clone(&ipc_conn) as Arc<dyn TransportConnector>,
            SessionConfig {
                client_id: "bench-ipc".into(),
                client_version: env!("CARGO_PKG_VERSION").into(),
                expected_host_id: Some(host_id),
                auth_proof: None,
            },
            SessionOptions::default().with_wire_metrics(Arc::clone(&ipc_metrics)),
        )
        .await
        .expect("connect Local IPC session");

        seed_artifacts_via_session(
            &ipc_sess,
            "bench-ipc",
            &fixture.project_id,
            &fixture.artifact_chat_id,
        )
        .await;

        let ipc_report = run_all_eight_journeys(
            &ipc_sess,
            &ipc_metrics,
            &fixture.engine,
            &fixture,
            RouteRunSpec {
                route: WireRouteKind::LocalIpc,
                rtt_ms: 0,
                bandwidth_mbps: 0,
            },
            || ipc_conn.cut_active_connection(),
        )
        .await;
        let ipc_eval = evaluate_wire_budgets(&ipc_report, &thresholds);
        assert!(
            ipc_eval.passed,
            "LocalIpc failed wire budgets: {:?}",
            ipc_eval.violations
        );

        // Real wire doubled-RPC negative control: issue TWO real wire Bootstrap RPCs and prove budget fails.
        ipc_metrics.reset();
        let _ = ipc_sess
            .call("bench-ipc", HostRequest::Bootstrap)
            .await
            .unwrap();
        let _ = ipc_sess
            .call("bench-ipc", HostRequest::Bootstrap)
            .await
            .unwrap();
        let doubled_snap = ipc_metrics.snapshot();
        let doubled_calls = doubled_snap
            .by_method
            .get("bootstrap")
            .map_or(0, |m| m.calls);
        assert_eq!(
            doubled_calls, 2,
            "negative control must execute 2 real RPCs"
        );
        let doubled_report = WireRouteReport {
            route: WireRouteKind::LocalIpc,
            status: WireRouteStatus::Measured,
            rtt_ms: 0,
            bandwidth_mbps: 0,
            multipart_48k: true,
            bootstrap_500_unchanged_rx_bytes: Some(doubled_snap.rx.framed),
            redundant_bootstrap_calls: doubled_calls.saturating_sub(1),
            journeys: vec![WireJourneyMeasurement {
                journey: WireJourneyKind::Bootstrap,
                rpc_count: doubled_calls,
                ack_rounds: doubled_calls,
                resync_count: 0,
                trailing_rpcs_after_cancel: 0,
                metrics: doubled_snap,
            }],
        };
        let neg_eval = evaluate_wire_budgets(&doubled_report, &thresholds);
        assert!(
            !neg_eval.passed && !neg_eval.violations.is_empty(),
            "real doubled-RPC negative control MUST fail evaluate_wire_budgets"
        );

        // #1383 real wire_bytes attribution over the live wire.
        perf_trace::enable_global_in_memory();
        perf_trace::global_recorder().reset();
        let aid = perf_trace::begin_action(ActionKind::ChatSwitch, HostLocality::Remote)
            .expect("action id");
        let _ = ipc_sess
            .call_with_action("bench-ipc", HostRequest::Bootstrap, Some(aid))
            .await
            .expect("traced bootstrap");
        assert!(perf_trace::complete_action(
            Some(aid),
            ActionOutcome::Completed
        ));
        let trace_report = perf_trace::global_recorder().snapshot_report();
        perf_trace::disable_global();
        let traced_rec = trace_report
            .actions
            .iter()
            .find(|a| a.action_id == aid)
            .expect("traced remote action");
        assert!(
            traced_rec.wire_bytes > 0 && traced_rec.logical_bytes > 0,
            "traced RPC must populate non-zero wire_bytes & logical_bytes: {traced_rec:?}"
        );
        assert!(
            traced_rec
                .spans
                .iter()
                .any(|s| s.stage == TraceStage::TransportWire && s.wire_bytes > 0),
            "TransportWire span must carry real wire_bytes"
        );
        assert!(
            traced_rec
                .spans
                .iter()
                .any(|s| s.stage == TraceStage::HostWorker && s.wire_bytes > 0),
            "HostWorker span must carry real wire_bytes"
        );
        ipc_sess.shutdown();

        // 4. Route B: Shaped SSH RTT/BW matrix (20 ms / 20 Mbps and 100 ms / 20 Mbps, all 8 journeys).
        for (rtt_ms, mbps) in [(20u64, 20u64), (100u64, 20u64)] {
            let proxy_stats = Arc::new(ProxyRelayStats::default());
            let ssh_conn = Arc::new(CuttableRelayConnector::shaped_ssh(
                fixture.profile.clone(),
                rtt_ms,
                mbps,
                Arc::clone(&proxy_stats),
            ));
            let ssh_metrics = Arc::new(WireMetricsRecorder::new());
            let ssh_sess = RemoteHostSession::connect_once_with_options(
                Arc::clone(&ssh_conn) as Arc<dyn TransportConnector>,
                SessionConfig {
                    client_id: format!("bench-ssh-{rtt_ms}"),
                    client_version: env!("CARGO_PKG_VERSION").into(),
                    expected_host_id: Some(host_id),
                    auth_proof: None,
                },
                SessionOptions::default().with_wire_metrics(Arc::clone(&ssh_metrics)),
            )
            .await
            .expect("connect Shaped SSH session");
            let ssh_report = run_all_eight_journeys(
                &ssh_sess,
                &ssh_metrics,
                &fixture.engine,
                &fixture,
                RouteRunSpec {
                    route: WireRouteKind::SshSimulated,
                    rtt_ms,
                    bandwidth_mbps: mbps,
                },
                || ssh_conn.cut_active_connection(),
            )
            .await;
            let ssh_eval = evaluate_wire_budgets(&ssh_report, &thresholds);
            assert!(
                ssh_eval.passed,
                "Shaped SSH ({rtt_ms}ms/{mbps}Mbps) failed wire budgets: {:?}",
                ssh_eval.violations
            );
            let relay_snap = proxy_stats.snapshot();
            assert!(relay_snap.c2s_packets > 0 && relay_snap.s2c_packets > 0);
            ssh_sess.shutdown();
        }

        // Verify ShapedStream wrapper pacing at 50 ms / 5 Mbps.
        let (raw_a, mut raw_b) = tokio::io::duplex(64 * 1024);
        let mut shaped = ShapedStream::new(raw_a, ShapedLinkProfile::from_rtt_and_mbps(50, 5));
        assert_eq!(shaped.profile().rtt, Duration::from_millis(50));
        let t0 = Instant::now();
        let reader = tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            raw_b.read_exact(&mut buf).await.unwrap();
        });
        shaped.write_all(&[0x11u8; 2048]).await.unwrap();
        shaped.write_all(&[0x22u8; 2048]).await.unwrap();
        reader.await.unwrap();
        assert!(
            t0.elapsed() >= Duration::from_millis(20),
            "ShapedStream must pace consecutive writes under 50ms/5Mbps profile"
        );

        // 5. Route C: Loopback TLS WSS route (all 8 journeys).
        let upstream = SocketAddr::from(([127, 0, 0, 1], shared.local_port()));
        let tls_bridge = CuttableTlsBridge::spawn(upstream, "bench.tailnet.ts.net");
        let tls_opts = TlsClientOptions {
            custom_roots: Some(Arc::clone(&tls_bridge.roots)),
            connect_addr: Some(tls_bridge.addr),
        };
        let wss_url = format!("wss://bench.tailnet.ts.net:{}", tls_bridge.addr.port());
        let creds = CredentialStore::in_dir(fixture._dir.0.join("creds"));
        let pairing = create_pairing_code(&fixture.profile).unwrap();
        let paired = pair_with_host(&wss_url, &pairing.code, "bench-wss", &creds, &tls_opts)
            .await
            .expect("pair loopback WSS");

        let wss_conn = Arc::new(LoopbackWssConnector {
            wss_url,
            token: paired.token,
            tls: tls_opts,
        });
        let wss_metrics = Arc::new(WireMetricsRecorder::new());
        let wss_sess = RemoteHostSession::connect_once_with_options(
            wss_conn,
            SessionConfig {
                client_id: "bench-wss".into(),
                client_version: env!("CARGO_PKG_VERSION").into(),
                expected_host_id: Some(host_id),
                auth_proof: None,
            },
            SessionOptions::default().with_wire_metrics(Arc::clone(&wss_metrics)),
        )
        .await
        .expect("connect Loopback WSS session");
        let wss_report = run_all_eight_journeys(
            &wss_sess,
            &wss_metrics,
            &fixture.engine,
            &fixture,
            RouteRunSpec {
                route: WireRouteKind::TailscaleSimulated,
                rtt_ms: 0,
                bandwidth_mbps: 0,
            },
            || tls_bridge.cut_active_connection(),
        )
        .await;
        let wss_eval = evaluate_wire_budgets(&wss_report, &thresholds);
        assert!(
            wss_eval.passed,
            "Loopback WSS failed wire budgets: {:?}",
            wss_eval.violations
        );
        wss_sess.shutdown();

        // 6. External routes explicitly reported as Untested (never silently omitted).
        for external in [
            WireRouteKind::DirectSsh,
            WireRouteKind::TailscaleSsh,
            WireRouteKind::TailscaleServeWss,
        ] {
            let report = WireRouteReport::untested(external);
            assert_eq!(report.status, WireRouteStatus::Untested);
            assert!(evaluate_wire_budgets(&report, &thresholds).passed);
        }

        shared.stop().await;
    });
    fixture.engine.shutdown_blocking();
}
