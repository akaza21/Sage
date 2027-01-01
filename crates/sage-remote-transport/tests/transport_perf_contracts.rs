//! Black-box performance & wire transport contracts for `#1383`, `#1384`, `#1409`, `#1411`, `#1412`:
//! 1. `#1383` & `#1384`: Opt-in action tracing over shaped duplex links, zero-alloc disabled parity,
//!    per-method logical/framed/parts telemetry, and `evaluate_wire_budgets` negative control.
//! 2. `#1409`: 32-way single-flight repeated reads, independent waiter cancel, zero-decode empty patch,
//!    mid-flight event invalidation (`0` cross-gen reuse), byte-capped LRU, and disconnect clear.
//! 3. `#1411`: Byte-bounded lane queues (`0` bytes over cap, `0` leaked permits, Control non-starvation)
//!    and monotonic queue-inclusive deadlines distinguishing unsent (`0` `RpcCancel`) vs sent timeout.
//! 4. `#1412`: Zero-copy multipart framing over 17-byte short-writing streams across UTF-8 boundaries
//!    and post-oversize `FramePartAssembler` capacity release.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use sage_core::perf_trace::{
    self, ActionKind, ActionOutcome, HostLocality, TraceStage, WireTraceSpan,
};
use sage_host_protocol::codec::{ASSEMBLER_RETAIN_CAPACITY_BYTES, FramePartAssembler};
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{HostCapabilities, PROTOCOL_VERSION, RpcLane, WireFrame};
use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind, RemoteServerKind};
use sage_host_protocol::json_patch::JsonPatch;
use sage_host_protocol::route::{RouteKind, SshTarget};
use sage_host_protocol::rpc::{ChangedRead, HostRequest, HostResponse, HostRpcError};
use sage_host_runtime::backend::HostBackend;
use sage_remote_transport::TransportError;
use sage_remote_transport::lane_queue::LaneQueueCaps;
use sage_remote_transport::session_mux::{
    RemoteHostSession, SessionConfig, SessionOptions, scope_action,
};
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
    read_ssh_wire_frame_measured, write_ssh_wire_frame_measured,
};
use sage_remote_transport::ssh_transport::{read_ssh_wire_frame, write_ssh_wire_frame};
use sage_remote_transport::wire_metrics::{
    PhysicalByteStatus, ShapedLinkProfile, WireBudgetThresholds, WireJourneyKind,
    WireJourneyMeasurement, WireMetricsRecorder, WireRouteKind, WireRouteReport, WireRouteStatus,
    evaluate_wire_budgets, shaped_duplex_pair,
};
use tokio::io::AsyncWrite;
use tokio::sync::Notify;
use uuid::Uuid;

fn full_caps() -> HostCapabilities {
    HostCapabilities {
        frame_parts_48k: true,
        action_trace: true,
        terminal_write_batch: true,
        port_forward_tunnel: true,
        ..HostCapabilities::default()
    }
}

fn sample_read_response(label: &str) -> serde_json::Value {
    serde_json::to_value(HostResponse::ChatIds {
        chat_ids: vec![label.to_owned(), "payload".repeat(32)],
    })
    .unwrap()
}

struct ScriptedServer {
    host_id: HostInstanceId,
    event_log_id: Uuid,
    profile: ShapedLinkProfile,
    bootstrap_calls: Arc<AtomicUsize>,
    seen_action_ids: Arc<Mutex<Vec<Option<u64>>>>,
    cancels: Arc<Mutex<Vec<u64>>>,
    release_bootstrap: Option<Arc<Notify>>,
    emit_event_on_first_bootstrap: Option<HostEvent>,
    pause_data_reads: Arc<AtomicBool>,
    resume_data_reads: Arc<Notify>,
    hold_data_rpcs: Arc<AtomicBool>,
}

impl ScriptedServer {
    fn new(host_id: HostInstanceId, profile: ShapedLinkProfile) -> Self {
        Self {
            host_id,
            event_log_id: Uuid::new_v4(),
            profile,
            bootstrap_calls: Arc::new(AtomicUsize::new(0)),
            seen_action_ids: Arc::new(Mutex::new(Vec::new())),
            cancels: Arc::new(Mutex::new(Vec::new())),
            release_bootstrap: None,
            emit_event_on_first_bootstrap: None,
            pause_data_reads: Arc::new(AtomicBool::new(false)),
            resume_data_reads: Arc::new(Notify::new()),
            hold_data_rpcs: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl TransportConnector for ScriptedServer {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let host_id = self.host_id;
        let event_log_id = self.event_log_id;
        let profile = self.profile;
        let bootstrap_calls = Arc::clone(&self.bootstrap_calls);
        let seen_action_ids = Arc::clone(&self.seen_action_ids);
        let cancels = Arc::clone(&self.cancels);
        let release_bootstrap = self.release_bootstrap.clone();
        let emit_ev = self.emit_event_on_first_bootstrap.clone();
        let pause_reads = Arc::clone(&self.pause_data_reads);
        let resume_reads = Arc::clone(&self.resume_data_reads);
        let hold_data = Arc::clone(&self.hold_data_rpcs);
        Box::pin(async move {
            let (client_io, server_io) = shaped_duplex_pair(profile);
            let (mut sr, mut sw) = tokio::io::split(server_io);
            tokio::spawn(async move {
                let mut asm = FramePartAssembler::new(8 * 1024 * 1024);
                let Some(WireFrame::Hello { .. }) =
                    read_ssh_wire_frame(&mut sr, &mut asm).await.ok().flatten()
                else {
                    return;
                };
                let ack = WireFrame::HelloAck {
                    protocol_version: PROTOCOL_VERSION,
                    host_id,
                    event_log_id,
                    host_name: "perf-box".into(),
                    os: RemoteOsKind::Linux,
                    arch: RemoteArch::X86_64,
                    always_on: true,
                    daemon_owned_by_us: true,
                    host_version: "0.2.0".into(),
                    daemon_pid: 42,
                    remote_server_kind: RemoteServerKind::Daemon,
                    capabilities: full_caps(),
                    resume_event_seq: 0,
                    replay_available: true,
                };
                let _ = write_ssh_wire_frame(&mut sw, &ack, true).await;
                let mut version = 1_u64;
                let mut seq = 0_u64;
                while let Ok(Some(frame)) = {
                    while pause_reads.load(Ordering::Acquire) {
                        resume_reads.notified().await;
                    }
                    read_ssh_wire_frame(&mut sr, &mut asm).await
                } {
                    match frame {
                        WireFrame::RpcCancel { req_id } => {
                            cancels.lock().unwrap().push(req_id);
                        }
                        WireFrame::RpcRequest {
                            req_id,
                            lane,
                            payload,
                            action_id,
                        } => {
                            seen_action_ids.lock().unwrap().push(action_id);
                            if lane == RpcLane::Data && hold_data.load(Ordering::Acquire) {
                                continue;
                            }
                            let resp = match payload {
                                HostRequest::ReadChanges { since, read }
                                    if matches!(*read, HostRequest::Bootstrap) =>
                                {
                                    let n = bootstrap_calls.fetch_add(1, Ordering::AcqRel) + 1;
                                    if n == 1
                                        && let Some(ev) = emit_ev.clone()
                                    {
                                        seq += 1;
                                        let _ = write_ssh_wire_frame(
                                            &mut sw,
                                            &WireFrame::Event {
                                                event_log_id,
                                                seq,
                                                event: ev,
                                            },
                                            true,
                                        )
                                        .await;
                                        version += 1;
                                    }
                                    if n == 1
                                        && let Some(gate) = release_bootstrap.as_ref()
                                    {
                                        gate.notified().await;
                                    }
                                    let changed = if since == Some(version) {
                                        ChangedRead {
                                            version,
                                            changes: JsonPatch::default(),
                                        }
                                    } else {
                                        let full = sample_read_response(&format!("p-{version}"));
                                        ChangedRead {
                                            version,
                                            changes: JsonPatch::between(
                                                &serde_json::Value::Null,
                                                &full,
                                            ),
                                        }
                                    };
                                    Ok(HostResponse::ChangedSince(changed))
                                }
                                HostRequest::ReadChanges { read, .. } => {
                                    let full = sample_read_response(read.method_name());
                                    Ok(HostResponse::ChangedSince(ChangedRead {
                                        version: 99,
                                        changes: JsonPatch::between(
                                            &serde_json::Value::Null,
                                            &full,
                                        ),
                                    }))
                                }
                                _ => Ok(HostResponse::Ack),
                            };
                            let spans = action_id.map(|_| {
                                vec![WireTraceSpan {
                                    stage: TraceStage::HostWorker,
                                    elapsed_us: 1200,
                                    cpu_us: Some(400),
                                    logical_bytes: 64,
                                    wire_bytes: 0,
                                }]
                            });
                            let _ = write_ssh_wire_frame(
                                &mut sw,
                                &WireFrame::RpcResponse {
                                    req_id,
                                    result: resp,
                                    trace_spans: spans,
                                },
                                true,
                            )
                            .await;
                        }
                        _ => {}
                    }
                }
            });
            let (cr, cw) = tokio::io::split(client_io);
            let writer: Box<dyn sage_remote_transport::session_wire::FrameWriter> =
                Box::new(GatedWriter {
                    inner: Box::new(LengthPrefixedWriter(cw)),
                    block_data_writes: Arc::clone(&self.pause_data_reads),
                    release_writes: Arc::clone(&self.resume_data_reads),
                });
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(cr)),
                writer,
                route: RouteKind::DirectSsh {
                    target: SshTarget::new(None, "perf-box.lan", None, None, None).unwrap(),
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

#[tokio::test]
async fn wire_metrics_action_trace_shaped_rtt_and_budget_negative_control() {
    let host_id = HostInstanceId::new();
    let server = Arc::new(ScriptedServer::new(
        host_id,
        ShapedLinkProfile::ssh_simulated(40, 20),
    ));
    let metrics = Arc::new(WireMetricsRecorder::new());
    let sess = RemoteHostSession::connect_once_with_options(
        server.clone(),
        SessionConfig {
            client_id: "c-trace".into(),
            client_version: "0.2.0".into(),
            expected_host_id: Some(host_id),
            auth_proof: None,
        },
        SessionOptions::default().with_wire_metrics(Arc::clone(&metrics)),
    )
    .await
    .unwrap();

    // Disabled perf_trace keeps legacy wire parity (action_id == None).
    perf_trace::disable_global();
    let _ = sess
        .call("c-trace", HostRequest::ProbeQuota { harness_id: None })
        .await
        .unwrap();
    assert_eq!(*server.seen_action_ids.lock().unwrap(), vec![None]);

    // Enabled perf_trace propagates ActionId on wire and merges returned HostWorker spans.
    perf_trace::global_recorder().reset();
    perf_trace::enable_global_in_memory();
    let action_id = perf_trace::begin_action(ActionKind::ChatSwitch, HostLocality::Remote).unwrap();
    let started = Instant::now();
    scope_action(Some(action_id), async {
        sess.call("c-trace", HostRequest::HostStatus).await.unwrap();
    })
    .await;
    let rtt_elapsed = started.elapsed();
    perf_trace::mark_first_frame(Some(action_id));
    perf_trace::complete_action(Some(action_id), ActionOutcome::Completed);
    perf_trace::disable_global();

    assert!(
        rtt_elapsed >= Duration::from_millis(35),
        "shaped 40 ms RTT link must apply deterministic delay, got {rtt_elapsed:?}"
    );
    assert_eq!(
        *server.seen_action_ids.lock().unwrap(),
        vec![None, Some(action_id.raw())]
    );
    let report = perf_trace::global_recorder().snapshot_report();
    let rec = report
        .actions
        .iter()
        .find(|a| a.action_id == action_id)
        .expect("recorded action");
    assert!(
        rec.spans
            .iter()
            .any(|s| s.stage == TraceStage::RequestQueue)
    );
    assert!(
        rec.spans
            .iter()
            .any(|s| s.stage == TraceStage::TransportWire)
    );
    assert!(rec.spans.iter().any(|s| s.stage == TraceStage::HostWorker));

    let snap = sess.wire_metrics_snapshot().unwrap();
    assert!(snap.multipart_48k);
    assert!(matches!(
        snap.physical_bytes,
        PhysicalByteStatus::Unavailable { .. }
    ));
    assert!(snap.tx.framed > snap.tx.logical);
    assert!(snap.rx.framed > snap.rx.logical);
    assert_eq!(snap.by_method.get("hostStatus").unwrap().calls, 1);

    // Budget evaluator passes valid report, preserves untested status, and fails doubled-RPC negative control.
    let thresholds = WireBudgetThresholds::default();
    let untested = WireRouteReport::untested(WireRouteKind::DirectSsh);
    assert_eq!(untested.status, WireRouteStatus::Untested);
    assert!(evaluate_wire_budgets(&untested, &thresholds).passed);

    let mut good_report = WireRouteReport {
        route: WireRouteKind::SshSimulated,
        status: WireRouteStatus::Measured,
        rtt_ms: 40,
        bandwidth_mbps: 20,
        multipart_48k: true,
        bootstrap_500_unchanged_rx_bytes: Some(200),
        redundant_bootstrap_calls: 0,
        journeys: vec![WireJourneyMeasurement {
            journey: WireJourneyKind::Bootstrap,
            rpc_count: 1,
            ack_rounds: 1,
            resync_count: 0,
            trailing_rpcs_after_cancel: 0,
            metrics: snap.clone(),
        }],
    };
    assert!(evaluate_wire_budgets(&good_report, &thresholds).passed);

    good_report.journeys[0].rpc_count = 2; // doubled RPC negative control
    let neg = evaluate_wire_budgets(&good_report, &thresholds);
    assert!(!neg.passed && !neg.violations.is_empty());

    sess.shutdown();
}

#[tokio::test]
async fn single_flight_reads_coalesce_32_callers_empty_patch_zero_decode_and_invalidate() {
    let host_id = HostInstanceId::new();
    let release = Arc::new(Notify::new());
    let mut server = ScriptedServer::new(host_id, ShapedLinkProfile::local_ipc());
    server.release_bootstrap = Some(Arc::clone(&release));
    let server = Arc::new(server);

    let sess = RemoteHostSession::connect_once_with_options(
        server.clone(),
        SessionConfig {
            client_id: "c-reads".into(),
            client_version: "0.2.0".into(),
            expected_host_id: Some(host_id),
            auth_proof: None,
        },
        SessionOptions::default().with_kept_answers_max_bytes(4 * 1024),
    )
    .await
    .unwrap();

    // 32 concurrent Bootstrap callers collapse to 1 wire RPC; aborting caller 0 does not fail others.
    let mut tasks = Vec::new();
    for _ in 0..32 {
        let s = Arc::clone(&sess);
        tasks.push(tokio::spawn(async move {
            s.call("c-reads", HostRequest::Bootstrap).await
        }));
    }
    while server.bootstrap_calls.load(Ordering::Acquire) < 1 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    tasks.remove(0).abort();
    release.notify_waiters();

    for t in tasks {
        assert!(matches!(t.await.unwrap(), Ok(HostResponse::ChatIds { .. })));
    }
    assert_eq!(server.bootstrap_calls.load(Ordering::Acquire), 1);
    let stats = sess.kept_answers_stats();
    assert!(stats.coalesced_waiters >= 30);
    assert_eq!(stats.full_decodes, 1);

    // Second unchanged Bootstrap gets empty JsonPatch -> zero extra full_decodes.
    let _ = sess.call("c-reads", HostRequest::Bootstrap).await.unwrap();
    let stats2 = sess.kept_answers_stats();
    assert_eq!(stats2.empty_patch_hits, 1);
    assert_eq!(stats2.full_decodes, 1);
    assert!(stats2.total_bytes <= stats2.max_bytes);

    // Disconnect clears kept_answers completely.
    sess.shutdown();
    let cleared = sess.kept_answers_stats();
    assert_eq!(cleared.entries, 0);
    assert_eq!(cleared.total_bytes, 0);

    // Invalidating event mid-flight prevents cross-generation coalescing.
    let release2 = Arc::new(Notify::new());
    let mut server2 = ScriptedServer::new(host_id, ShapedLinkProfile::local_ipc());
    server2.release_bootstrap = Some(Arc::clone(&release2));
    server2.emit_event_on_first_bootstrap = Some(HostEvent::ProjectionChanged {
        project_id: "p1".into(),
        chat_id: "c1".into(),
    });
    let server2 = Arc::new(server2);
    let sess2 = RemoteHostSession::connect_once(
        server2.clone(),
        SessionConfig {
            client_id: "c-inv".into(),
            client_version: "0.2.0".into(),
            expected_host_id: Some(host_id),
            auth_proof: None,
        },
    )
    .await
    .unwrap();

    let s_a = Arc::clone(&sess2);
    let first = tokio::spawn(async move { s_a.call("c-inv", HostRequest::Bootstrap).await });
    while server2.bootstrap_calls.load(Ordering::Acquire) < 1 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(25)).await;
    let s_b = Arc::clone(&sess2);
    let second = tokio::spawn(async move { s_b.call("c-inv", HostRequest::Bootstrap).await });
    tokio::time::sleep(Duration::from_millis(25)).await;
    release2.notify_waiters();

    assert!(first.await.unwrap().is_ok());
    assert!(second.await.unwrap().is_ok());
    assert_eq!(
        server2.bootstrap_calls.load(Ordering::Acquire),
        2,
        "post-event caller must never reuse stale pre-event flight"
    );
    sess2.shutdown();
}

struct GatedWriter {
    inner: Box<dyn sage_remote_transport::session_wire::FrameWriter>,
    block_data_writes: Arc<AtomicBool>,
    release_writes: Arc<Notify>,
}

impl sage_remote_transport::session_wire::FrameWriter for GatedWriter {
    fn write_frame<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<usize, TransportError>> {
        let block = Arc::clone(&self.block_data_writes);
        let release = Arc::clone(&self.release_writes);
        let is_data = matches!(
            frame,
            WireFrame::RpcRequest {
                lane: RpcLane::Data,
                ..
            }
        );
        Box::pin(async move {
            if is_data && block.load(Ordering::Acquire) {
                release.notified().await;
            }
            self.inner.write_frame(frame, allow_48k_parts).await
        })
    }

    fn write_frame_measured<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<sage_host_protocol::codec::WireFrameBytes, TransportError>> {
        let block = Arc::clone(&self.block_data_writes);
        let release = Arc::clone(&self.release_writes);
        let is_data = matches!(
            frame,
            WireFrame::RpcRequest {
                lane: RpcLane::Data,
                ..
            }
        );
        Box::pin(async move {
            if is_data && block.load(Ordering::Acquire) {
                release.notified().await;
            }
            self.inner
                .write_frame_measured(frame, allow_48k_parts)
                .await
        })
    }
}

#[tokio::test]
async fn lane_queue_caps_and_monotonic_deadlines_distinguish_unsent_vs_sent_timeout() {
    let host_id = HostInstanceId::new();
    let server = Arc::new(ScriptedServer::new(host_id, ShapedLinkProfile::local_ipc()));
    server.hold_data_rpcs.store(true, Ordering::Release);

    let caps = LaneQueueCaps {
        control_cap: 16,
        reply_cap: 16,
        data_cap: 4,
        control_max_bytes: 64 * 1024,
        reply_max_bytes: 64 * 1024,
        data_max_bytes: 8 * 1024, // 4 KiB data_rpc + 4 KiB tunnel_data
    };
    let sess = RemoteHostSession::connect_once_with_options(
        server.clone(),
        SessionConfig {
            client_id: "c-q".into(),
            client_version: "0.2.0".into(),
            expected_host_id: Some(host_id),
            auth_proof: None,
        },
        SessionOptions::default()
            .with_lane_queue_caps(caps)
            .with_rpc_deadline_override(Duration::from_millis(120)),
    )
    .await
    .unwrap();

    // 1. Sent RPC that times out awaiting server response emits RpcCancel and is NOT unsent_timeout.
    let t0 = Instant::now();
    let sent_err = sess
        .call("c-q", HostRequest::ProbeQuota { harness_id: None })
        .await
        .unwrap_err();
    assert!(matches!(sent_err, HostRpcError::Timeout { .. }));
    assert!(!sent_err.is_unsent_timeout());
    assert!(t0.elapsed() < Duration::from_millis(350));
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(server.cancels.lock().unwrap().len(), 1);

    // 2. When writer stalls on Data, local data_rpc_tx saturates at <= cap, Control is never
    //    starved once released, and queued-before-send timeout returns unsent_timeout with 0 RpcCancel.
    server.pause_data_reads.store(true, Ordering::Release);
    let big_upload = || HostRequest::StagePromptAttachment {
        upload_id: "u1".into(),
        chunk_index: 0,
        total_chunks: 1,
        media_type: "image/png".into(),
        data: vec![0xAA; 2_500], // ~3.6 KiB fits in 4 KiB data_rpc cap, blocks second frame
    };
    let s1 = Arc::clone(&sess);
    let filler1 = tokio::spawn(async move { s1.call("c-q", big_upload()).await });
    tokio::time::sleep(Duration::from_millis(15)).await;
    let s2 = Arc::clone(&sess);
    let filler2 = tokio::spawn(async move { s2.call("c-q", big_upload()).await });
    tokio::time::sleep(Duration::from_millis(15)).await;

    // Third Data request blocks in local lane_queue (writer stuck on filler1, filler2 holds permits)
    // and expires as unsent_timeout with 0 additional RpcCancel.
    let cancels_before = server.cancels.lock().unwrap().len();
    let queued_err = sess.call("c-q", big_upload()).await.unwrap_err();
    assert!(
        queued_err.is_unsent_timeout(),
        "expected unsent queue timeout, got {queued_err:?}"
    );
    assert!(sess.lane_queue_stats().data_queued_bytes <= caps.data_max_bytes);

    server.pause_data_reads.store(false, Ordering::Release);
    server.resume_data_reads.notify_waiters();
    let f1_err = filler1.await.unwrap().unwrap_err();
    assert!(!f1_err.is_unsent_timeout());
    let f2_err = filler2.await.unwrap().unwrap_err();
    assert!(
        f2_err.is_unsent_timeout(),
        "filler2 held by writer permit must expire as unsent_timeout, got {f2_err:?}"
    );
    // Control lane succeeds cleanly even while hold_data_rpcs is true.
    assert_eq!(
        sess.call("c-q", HostRequest::HostStatus).await,
        Ok(HostResponse::Ack)
    );
    assert_eq!(
        server.cancels.lock().unwrap().len(),
        cancels_before + 1,
        "only the 1 sent filler may emit RpcCancel; unsent queued timeouts must emit 0"
    );

    sess.shutdown();
    let after = sess.lane_queue_stats();
    assert_eq!(after.outstanding_permits, 0);
    assert_eq!(after.data_queued_bytes, 0);
}

struct ShortWriter {
    inner: Vec<u8>,
    max_chunk: usize,
}

impl AsyncWrite for ShortWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let take = buf.len().min(self.max_chunk);
        self.inner.extend_from_slice(&buf[..take]);
        Poll::Ready(Ok(take))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn zero_copy_multipart_round_trip_short_writes_and_assembler_shrink() {
    // Table-driven boundary sizes including 4-byte UTF-8 emojis straddling 48 KiB split boundaries.
    for (size, allow_48k) in [
        (1024_usize, true),
        (49_151, true),
        (49_152, true),
        (49_153, true),
        (256 * 1024, true),
        (256 * 1024, false),
    ] {
        let unit = "a🚀b";
        let payload_text: String = unit.repeat(size / unit.len() + 1);
        let frame = WireFrame::rpc_request(
            7,
            RpcLane::Data,
            HostRequest::StagePromptAttachment {
                upload_id: "u-frag".into(),
                chunk_index: 0,
                total_chunks: 1,
                media_type: "image/png".into(),
                data: payload_text.into_bytes(),
            },
        );

        let mut writer = ShortWriter {
            inner: Vec::new(),
            max_chunk: 17,
        };
        let tx = write_ssh_wire_frame_measured(&mut writer, &frame, allow_48k)
            .await
            .unwrap();
        if allow_48k && tx.logical > 49_152 {
            assert!(tx.parts > 1, "expected multipart split for size={size}");
        } else {
            assert_eq!(tx.parts, 1);
        }

        let mut cursor = std::io::Cursor::new(writer.inner);
        let mut asm = FramePartAssembler::new(8 * 1024 * 1024);
        let (decoded, rx) = read_ssh_wire_frame_measured(&mut cursor, &mut asm)
            .await
            .unwrap()
            .expect("decoded frame");
        assert_eq!(decoded, frame);
        assert_eq!(rx.logical, tx.logical);
        assert_eq!(rx.framed, tx.framed);
        assert_eq!(rx.parts, tx.parts);
        assert!(asm.buffer_capacity() <= ASSEMBLER_RETAIN_CAPACITY_BYTES);
    }
}

#[tokio::test]
async fn mid_flight_lru_eviction_preserves_delta_patch_base() {
    let host_id = HostInstanceId::new();
    let event_log_id = Uuid::new_v4();
    let release_delta = Arc::new(Notify::new());
    let delta_arrived = Arc::new(Notify::new());
    let boot_count = Arc::new(AtomicUsize::new(0));

    struct EvictServer {
        host_id: HostInstanceId,
        event_log_id: Uuid,
        release_delta: Arc<Notify>,
        delta_arrived: Arc<Notify>,
        boot_count: Arc<AtomicUsize>,
    }

    impl TransportConnector for EvictServer {
        fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
            let (host_id, event_log_id) = (self.host_id, self.event_log_id);
            let release = Arc::clone(&self.release_delta);
            let arrived = Arc::clone(&self.delta_arrived);
            let boots = Arc::clone(&self.boot_count);
            Box::pin(async move {
                let (client_io, server_io) = shaped_duplex_pair(ShapedLinkProfile::local_ipc());
                let (mut sr, mut sw) = tokio::io::split(server_io);
                tokio::spawn(async move {
                    let mut asm = FramePartAssembler::new(8 * 1024 * 1024);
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
                            host_name: "evict-box".into(),
                            os: RemoteOsKind::Linux,
                            arch: RemoteArch::X86_64,
                            always_on: true,
                            daemon_owned_by_us: true,
                            host_version: "0.2.0".into(),
                            daemon_pid: 42,
                            remote_server_kind: RemoteServerKind::Daemon,
                            capabilities: full_caps(),
                            resume_event_seq: 0,
                            replay_available: true,
                        },
                        true,
                    )
                    .await;
                    let v1 = sample_read_response("v1");
                    let v2 = sample_read_response("v2");
                    let resync_val = sample_read_response("evictor");
                    let sw = Arc::new(tokio::sync::Mutex::new(sw));
                    while let Ok(Some(WireFrame::RpcRequest {
                        req_id, payload, ..
                    })) = read_ssh_wire_frame(&mut sr, &mut asm).await
                    {
                        let sw_c = Arc::clone(&sw);
                        let rel = Arc::clone(&release);
                        let arr = Arc::clone(&arrived);
                        let boots_c = Arc::clone(&boots);
                        let (v1_c, v2_c, rv_c) = (v1.clone(), v2.clone(), resync_val.clone());
                        tokio::spawn(async move {
                            let resp = match payload {
                                HostRequest::ReadChanges { since, read }
                                    if matches!(*read, HostRequest::Bootstrap) =>
                                {
                                    let n = boots_c.fetch_add(1, Ordering::AcqRel) + 1;
                                    match n {
                                        1 => Ok(HostResponse::ChangedSince(ChangedRead {
                                            version: 1,
                                            changes: JsonPatch::whole(v1_c),
                                        })),
                                        2 => {
                                            assert_eq!(since, Some(1));
                                            arr.notify_one();
                                            rel.notified().await;
                                            Ok(HostResponse::ChangedSince(ChangedRead {
                                                version: 2,
                                                changes: JsonPatch::between(&v1_c, &v2_c),
                                            }))
                                        }
                                        _ => {
                                            assert_eq!(since, Some(2));
                                            arr.notify_one();
                                            rel.notified().await;
                                            Ok(HostResponse::ChangedSince(ChangedRead {
                                                version: 2,
                                                changes: JsonPatch::empty(),
                                            }))
                                        }
                                    }
                                }
                                HostRequest::ReadChanges { .. } => {
                                    Ok(HostResponse::ChangedSince(ChangedRead {
                                        version: 9,
                                        changes: JsonPatch::whole(rv_c),
                                    }))
                                }
                                _ => Ok(HostResponse::Ack),
                            };
                            let mut guard = sw_c.lock().await;
                            let _ = write_ssh_wire_frame(
                                &mut *guard,
                                &WireFrame::rpc_response(req_id, resp),
                                true,
                            )
                            .await;
                        });
                    }
                });
                let (cr, cw) = tokio::io::split(client_io);
                Ok(WireTransportStream {
                    reader: Box::new(LengthPrefixedReader(cr)),
                    writer: Box::new(LengthPrefixedWriter(cw)),
                    route: RouteKind::DirectSsh {
                        target: SshTarget::new(None, "evict.lan", None, None, None).unwrap(),
                    },
                    guard: None,
                    sign_in: None,
                })
            })
        }
    }

    let sess = RemoteHostSession::connect_once_with_options(
        Arc::new(EvictServer {
            host_id,
            event_log_id,
            release_delta: Arc::clone(&release_delta),
            delta_arrived: Arc::clone(&delta_arrived),
            boot_count: Arc::clone(&boot_count),
        }),
        SessionConfig {
            client_id: "c-evict".into(),
            client_version: "0.2.0".into(),
            expected_host_id: Some(host_id),
            auth_proof: None,
        },
        // Fit 1 sample_read_response (~485 B) so a 2nd distinct key evicts the 1st!
        SessionOptions::default().with_kept_answers_max_bytes(640),
    )
    .await
    .unwrap();

    // 1. Prime Bootstrap v1 in KeptAnswers.
    let HostResponse::ChatIds { chat_ids } =
        sess.call("c-evict", HostRequest::Bootstrap).await.unwrap()
    else {
        panic!("expected ChatIds");
    };
    assert_eq!(chat_ids[0], "v1");

    // 2. Start Bootstrap #2 (sends since=Some(1)), then evict Bootstrap via ResyncSnapshot mid-flight.
    let sess_c = Arc::clone(&sess);
    let boot2 = tokio::spawn(async move { sess_c.call("c-evict", HostRequest::Bootstrap).await });
    delta_arrived.notified().await;
    let _ = sess
        .call(
            "c-evict",
            HostRequest::ResyncSnapshot {
                active_project_id: Some("p1".into()),
                visible_chat_ids: Vec::new(),
            },
        )
        .await
        .unwrap();
    assert!(
        sess.kept_answers_stats().evictions >= 1,
        "ResyncSnapshot must evict Bootstrap while Bootstrap #2 is in flight"
    );
    release_delta.notify_one();
    let HostResponse::ChatIds { chat_ids } = boot2.await.unwrap().unwrap() else {
        panic!("expected patched ChatIds after mid-flight LRU eviction");
    };
    assert_eq!(chat_ids[0], "v2");

    // 3. Also verify empty JsonPatch succeeds after mid-flight LRU eviction with 0 extra decodes.
    let sess_c2 = Arc::clone(&sess);
    let boot3 = tokio::spawn(async move { sess_c2.call("c-evict", HostRequest::Bootstrap).await });
    delta_arrived.notified().await;
    let _ = sess
        .call(
            "c-evict",
            HostRequest::ResyncSnapshot {
                active_project_id: Some("p2".into()),
                visible_chat_ids: Vec::new(),
            },
        )
        .await
        .unwrap();
    let decodes_before = sess.kept_answers_stats().full_decodes;
    release_delta.notify_one();
    let HostResponse::ChatIds { chat_ids } = boot3.await.unwrap().unwrap() else {
        panic!("expected empty-patch ChatIds after mid-flight LRU eviction");
    };
    assert_eq!(chat_ids[0], "v2");
    assert_eq!(sess.kept_answers_stats().full_decodes, decodes_before);
    assert!(sess.kept_answers_stats().empty_patch_hits >= 1);
    sess.shutdown();
}
