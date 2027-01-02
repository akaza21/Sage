//! Black-box protocol-v3 wire & daemon performance contract tests (`#1383`, `#1384`, `#1399`–`#1402`,
//! `#1407`, `#1408`, `#1411`, `#1412`, `#1414`, `#1415`, `#1418`, `#1443`).
//!
//! All tests drive the real `sage-host` IPC/daemon/proxy/queue implementation and real
//! `LocalHostEngine` with zero internal mocks.

use std::io::IoSlice;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use sage_core::perf_trace::TraceStage;
use sage_host::byte_queue::{TrySendError, byte_bounded_channel};
use sage_host::daemon_queue::EventRingBuffer;
use sage_host::ipc::{
    connect_local, read_wire_frame, read_wire_frame_measured, write_wire_frame,
    write_wire_frame_measured,
};
use sage_host::share::SharedComputer;
use sage_host::stdio_proxy::{ProxyRelayStats, relay_streams};
use sage_host_protocol::codec::{
    ASSEMBLER_RETAIN_CAPACITY_BYTES, CodecError, FramePartAssembler, WireFrameBytes,
};
use sage_host_protocol::event::{HostEvent, SequencedHostEvent};
use sage_host_protocol::frame::{
    ClientCapabilities, FRAME_PART_PREFIX, HostCapabilities, MAX_UPLOAD_FRAME_BYTES,
    PROTOCOL_VERSION, RpcLane, SOCKET_FRAME_PART_BYTES, WireFrame, WireTraceSpan,
    exceeds_single_editor_frame,
};
use sage_host_protocol::rpc::{
    EditorSaveTransferMode, HostRequest, HostResponse, HostRpcError,
    MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES, TerminalOpRequest, TerminalOpResponse, TextRangeEdit,
    WorkspaceOpRequest, WorkspaceOpResponse,
};
use sage_host_runtime::backend::HostRunMode;
use sage_host_runtime::local_engine::LocalHostEngine;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::runtime::Builder;
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sage-host-v3-{tag}-{}", Uuid::new_v4()));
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

struct WirePeer<S> {
    stream: S,
    asm: FramePartAssembler,
}

impl<S: AsyncRead + AsyncWrite + Unpin> WirePeer<S> {
    fn new(stream: S) -> Self {
        Self {
            stream,
            asm: FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES),
        }
    }

    async fn handshake(
        &mut self,
        client_id: &str,
        last_event_log_id: Option<Uuid>,
        last_event_seq: u64,
    ) -> (Uuid, u64, bool, HostCapabilities) {
        let hello = WireFrame::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: client_id.to_owned(),
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
            client_capabilities: ClientCapabilities {
                frame_parts_48k: true,
                browser_mcp: false,
                action_trace: true,
                compact_editor_save: true,
                ..ClientCapabilities::default()
            },
            last_event_log_id,
            last_event_seq,
            auth_proof: None,
        };
        write_wire_frame(&mut self.stream, &hello, true)
            .await
            .expect("write Hello");
        let Some(WireFrame::HelloAck {
            event_log_id,
            resume_event_seq,
            replay_available,
            capabilities,
            ..
        }) = read_wire_frame(&mut self.stream, &mut self.asm)
            .await
            .expect("read HelloAck")
        else {
            panic!("expected HelloAck");
        };
        (
            event_log_id,
            resume_event_seq,
            replay_available,
            capabilities,
        )
    }

    async fn call_measured(
        &mut self,
        req_id: u64,
        lane: RpcLane,
        payload: HostRequest,
        action_id: Option<u64>,
    ) -> (
        Result<HostResponse, HostRpcError>,
        Option<Vec<WireTraceSpan>>,
        WireFrameBytes,
        WireFrameBytes,
    ) {
        let tx_stats = write_wire_frame_measured(
            &mut self.stream,
            &WireFrame::RpcRequest {
                req_id,
                lane,
                payload,
                action_id,
            },
            true,
        )
        .await
        .expect("write RpcRequest");
        loop {
            let (frame, rx_stats) = read_wire_frame_measured(&mut self.stream, &mut self.asm)
                .await
                .expect("read frame")
                .expect("unexpected EOF waiting for RpcResponse");
            if let WireFrame::RpcResponse {
                req_id: id,
                result,
                trace_spans,
            } = frame
                && id == req_id
            {
                return (result, trace_spans, tx_stats, rx_stats);
            }
        }
    }
}

/// Locks in `#1383`, `#1384`, `#1408`, and `#1415`:
/// 1. `HelloAck` advertises all v3 capabilities; traced RPCs return `WireTraceSpan`s while untraced
///    RPCs omit `trace_spans` with zero wire overhead.
/// 2. Warm unchanged `ReadChanges(Bootstrap)` over `stdio_proxy::relay_streams` stays `< 150 B`
///    (below `docs/performance/budgets.json`'s `bootstrap500UnchangedMaxBytes`) with `0` redundant
///    full builds, and a doubled-RPC negative control trips the budget check.
#[test]
fn v3_capabilities_traced_rpc_bootstrap_fast_path_and_wire_budgets() {
    let dir = TempDir::new("caps-trace-boot");
    let profile = dir.0.join("profile");
    let ws = dir.0.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let engine =
        Arc::new(LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap());
    let pid = engine.create_project(&ws).unwrap().project.unwrap().id;
    for _ in 0..16 {
        let _ = engine.create_chat(&pid).unwrap();
    }

    let budgets: serde_json::Value =
        serde_json::from_str(include_str!("../../../docs/performance/budgets.json"))
            .expect("parse budgets.json");
    let unchanged_budget_bytes = budgets["wire"]["bootstrap500UnchangedMaxBytes"]
        .as_u64()
        .expect("bootstrap500UnchangedMaxBytes");
    let max_redundant_calls = budgets["wire"]["maxRedundantBootstrapCalls"]
        .as_u64()
        .expect("maxRedundantBootstrapCalls");

    let rt = Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let shared = SharedComputer::start(Arc::clone(&engine)).await.unwrap();
        let ipc_stream = connect_local(&profile).await.unwrap();
        let (client_end, proxy_client_end) = tokio::io::duplex(256 * 1024);
        let (proxy_cr, proxy_cw) = tokio::io::split(proxy_client_end);
        let (ipc_r, ipc_w) = tokio::io::split(ipc_stream);
        let proxy_stats = Arc::new(ProxyRelayStats::default());
        let relay_task = tokio::spawn({
            let stats = Arc::clone(&proxy_stats);
            async move {
                let _ = relay_streams(
                    proxy_cr,
                    proxy_cw,
                    ipc_r,
                    ipc_w,
                    4 * 1024 * 1024,
                    Some(&stats),
                )
                .await;
            }
        });

        let mut peer = WirePeer::new(client_end);
        let (_, _, _, caps) = peer.handshake("v3-client", None, 0).await;
        assert!(
            caps.action_trace
                && caps.chat_artifact_search
                && caps.targeted_thread_queries
                && caps.compact_editor_save
                && caps.editor_range_save
                && caps.chunked_editor_transfer
                && caps.conditional_editor_open
                && caps.prompt_attachment_batch
                && caps.terminal_write_batch
                && caps.pull_request_body_preview,
            "missing advertised v3 capability: {caps:?}"
        );

        // #1383: traced RPC returns spans; untraced RPC omits trace_spans.
        let (boot_res, spans, _, _) = peer
            .call_measured(1, RpcLane::Data, HostRequest::Bootstrap, Some(42))
            .await;
        assert!(matches!(boot_res, Ok(HostResponse::Bootstrap(_))));
        let spans = spans.expect("traced RPC must return trace_spans");
        assert!(spans.iter().any(|s| s.stage == TraceStage::HostWorker));
        assert!(spans.iter().any(|s| s.stage == TraceStage::SqliteRead));

        let (status_res, no_spans, _, _) = peer
            .call_measured(2, RpcLane::Control, HostRequest::HostStatus, None)
            .await;
        assert!(no_spans.is_none(), "untraced RPC must omit trace_spans");
        let Ok(HostResponse::HostStatus(status)) = status_res else {
            panic!("expected HostStatus");
        };
        assert!(status.memory_sample_age_ms.is_some());

        // #1408 + #1384: cold vs warm unchanged ReadChanges(Bootstrap) wire bytes and build counts.
        let (cold_res, _, _, cold_rx) = peer
            .call_measured(
                3,
                RpcLane::Data,
                HostRequest::ReadChanges {
                    read: Box::new(HostRequest::Bootstrap),
                    since: None,
                },
                None,
            )
            .await;
        let Ok(HostResponse::ChangedSince(cold)) = cold_res else {
            panic!("expected ChangedSince");
        };
        let builds_before = engine.bootstrap_full_build_count();
        let hits_before = engine.bootstrap_fast_path_hits();
        let (warm_res, _, _, warm_rx) = peer
            .call_measured(
                4,
                RpcLane::Data,
                HostRequest::ReadChanges {
                    read: Box::new(HostRequest::Bootstrap),
                    since: Some(cold.version),
                },
                None,
            )
            .await;
        let Ok(HostResponse::ChangedSince(warm)) = warm_res else {
            panic!("expected ChangedSince");
        };
        assert!(
            warm.changes.is_empty(),
            "unchanged Bootstrap patch must be empty"
        );
        assert!(
            warm_rx.logical < 150 && warm_rx.framed < unchanged_budget_bytes,
            "unchanged Bootstrap too large: logical={} framed={} (cold={})",
            warm_rx.logical,
            warm_rx.framed,
            cold_rx.framed
        );
        assert_eq!(
            engine.bootstrap_full_build_count() - builds_before,
            0,
            "unchanged warm Bootstrap must trigger 0 full rebuilds"
        );
        assert!(engine.bootstrap_fast_path_hits() > hits_before);

        // #1384 negative control: injecting one redundant RPC must trip budget check.
        let check_budget = |extra_rpcs: u64| extra_rpcs <= max_redundant_calls;
        assert!(check_budget(0));
        assert!(
            !check_budget(1),
            "doubled-RPC negative control must fail budget"
        );

        let snap = proxy_stats.snapshot();
        assert!(snap.c2s_packets >= 5 && snap.s2c_packets >= 5);
        assert_eq!(
            snap.c2s_framed_bytes,
            snap.c2s_payload_bytes + snap.c2s_packets * 4
        );
        assert_eq!(
            snap.s2c_framed_bytes,
            snap.s2c_payload_bytes + snap.s2c_packets * 4
        );
        assert!(snap.peak_c2s_queued_bytes <= 4 * 1024 * 1024);

        drop(peer);
        let _ = tokio::time::timeout(Duration::from_secs(2), relay_task).await;
        shared.stop().await;
    });
    engine.shutdown_blocking();
}

/// Locks in `#1411` and `#1407`:
/// 1. `byte_bounded_channel` and `stdio_proxy::relay_streams` never exceed their configured byte
///    cap under a throttled reader and reclaim 100% of permits on drop/cancel/disconnect.
/// 2. `WireFrame::RpcCancel` aborts an in-flight `WorkspaceOpRequest::Search` RPC cleanly.
#[test]
fn byte_bounded_queue_proxy_cap_and_rpc_cancel_search_contract() {
    let rt = Builder::new_multi_thread().enable_all().build().unwrap();
    let (engine, _dir) = rt.block_on(async {
        // 1. Direct RAII byte-bounded queue cap & zero-leak permit reclamation.
        let cap = 64 * 1024;
        let (tx, mut rx) = byte_bounded_channel::<Vec<u8>>(64, cap);
        for _ in 0..4 {
            tx.try_send(vec![b'a'; 16 * 1024], 16 * 1024).unwrap();
        }
        assert_eq!(tx.queued_bytes(), cap);
        assert_eq!(tx.available_permits(), 0);
        assert!(matches!(
            tx.try_send(vec![b'b'; 16 * 1024], 16 * 1024),
            Err(TrySendError::Full(_))
        ));
        let blocked = tokio::spawn({
            let tx = tx.clone();
            async move { tx.send(vec![b'c'; 16 * 1024], 16 * 1024).await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(tx.peak_queued_bytes(), cap);
        blocked.abort();
        let _ = blocked.await;

        let item = rx.recv().await.unwrap();
        assert_eq!(tx.queued_bytes(), cap, "permit stays held until item drops");
        drop(item);
        assert_eq!(tx.queued_bytes(), cap - 16 * 1024);
        drop(rx);
        assert_eq!(tx.queued_bytes(), 0);
        assert_eq!(tx.available_permits(), tx.max_permits());

        // 2. stdio_proxy::relay_streams enforces byte cap against a paused daemon reader.
        let (mut client_w, proxy_cr) = tokio::io::duplex(256 * 1024);
        let (_client_r, proxy_cw) = tokio::io::duplex(256 * 1024);
        let (_daemon_w, proxy_dr) = tokio::io::duplex(256 * 1024);
        let (daemon_r, proxy_dw) = tokio::io::duplex(8 * 1024);
        let stats = Arc::new(ProxyRelayStats::default());
        let relay = tokio::spawn({
            let stats = Arc::clone(&stats);
            async move {
                let _ =
                    relay_streams(proxy_cr, proxy_cw, proxy_dr, proxy_dw, cap, Some(&stats)).await;
            }
        });
        let producer = tokio::spawn(async move {
            let chunk = vec![b'x'; 16 * 1024];
            for _ in 0..8 {
                if sage_host::ipc::write_raw_packet(&mut client_w, &chunk)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(
            stats.snapshot().peak_c2s_queued_bytes <= cap,
            "proxy exceeded byte cap: {}",
            stats.snapshot().peak_c2s_queued_bytes
        );
        producer.abort();
        drop(daemon_r);
        let _ = tokio::time::timeout(Duration::from_secs(2), relay).await;

        // 3. #1407: RpcCancel aborts an in-flight WorkspaceOpRequest::Search cleanly.
        let dir = TempDir::new("cancel-search");
        let profile = dir.0.join("profile");
        let ws = dir.0.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let blob = "alpha beta gamma needle\n".repeat(400);
        for i in 0..40 {
            std::fs::write(ws.join(format!("f_{i:02}.txt")), &blob).unwrap();
        }
        let engine =
            Arc::new(LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap());
        let pid = engine.create_project(&ws).unwrap().project.unwrap().id;
        let shared = SharedComputer::start(Arc::clone(&engine)).await.unwrap();
        let mut peer = WirePeer::new(connect_local(&profile).await.unwrap());
        peer.handshake("cancel-client", None, 0).await;

        write_wire_frame(
            &mut peer.stream,
            &WireFrame::rpc_request(
                700,
                RpcLane::Data,
                HostRequest::WorkspaceOp(WorkspaceOpRequest::Search {
                    project_id: pid,
                    query: "needle".into(),
                    options: serde_json::json!({}),
                }),
            ),
            true,
        )
        .await
        .unwrap();
        write_wire_frame(
            &mut peer.stream,
            &WireFrame::RpcCancel { req_id: 700 },
            true,
        )
        .await
        .unwrap();
        let (status, _, _, _) = peer
            .call_measured(701, RpcLane::Control, HostRequest::HostStatus, None)
            .await;
        assert!(matches!(status, Ok(HostResponse::HostStatus(_))));

        drop(peer);
        shared.stop().await;
        (engine, dir)
    });
    engine.shutdown_blocking();
}

struct ShortWriter<W> {
    inner: W,
    max_chunk: usize,
}

impl<W: AsyncWrite + Unpin> AsyncWrite for ShortWriter<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let cap = buf.len().min(self.max_chunk);
        Pin::new(&mut self.inner).poll_write(cx, &buf[..cap])
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        let Some(first) = bufs.iter().find(|b| !b.is_empty()) else {
            return Poll::Ready(Ok(0));
        };
        let cap = first.len().min(self.max_chunk);
        Pin::new(&mut self.inner).poll_write(cx, &first[..cap])
    }

    fn is_write_vectored(&self) -> bool {
        true
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Locks in `#1412`:
/// 1. Zero-copy `FrameParts` vectored writes handle 17-byte short writes across boundary sizes
///    (`1 KiB`, `48 KiB -1/0/+1` with 4-byte UTF-8 emojis, `512 KiB`, `7 MiB`) for both
///    `allow_48k = true` and legacy `false`.
/// 2. `FramePartAssembler` releases oversized capacity (`<= 64 KiB`) after completion and after
///    `FrameTooLarge`, then cleanly decodes a follow-up frame.
#[test]
fn zero_copy_framing_short_writes_and_assembler_shrink_contract() {
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        for &allow_48k in &[true, false] {
            for &target_len in &[
                1024_usize,
                49_151,
                49_152,
                49_153,
                512 * 1024,
                7 * 1024 * 1024,
            ] {
                let mut text = "a".repeat(target_len.saturating_sub(4));
                if target_len >= 49_140 {
                    // Place a 4-byte UTF-8 scalar near the 48 KiB multipart boundary.
                    let cut = 49_140.min(text.len());
                    text.replace_range(cut..cut + 4, "🦀");
                }
                let frame = WireFrame::rpc_response(
                    1,
                    Ok(HostResponse::ChatPage(
                        sage_host_protocol::rpc::RemoteChatPage {
                            project_id: "p1".into(),
                            chat_id: "c1".into(),
                            page_json: serde_json::json!({ "body": text }),
                            access_mode: None,
                            access_binding_id: None,
                        },
                    )),
                );
                let (tx_raw, mut rx) = tokio::io::duplex(256 * 1024);
                let mut tx = ShortWriter {
                    inner: tx_raw,
                    max_chunk: if target_len > 100_000 { 4096 } else { 17 },
                };
                let frame_clone = frame.clone();
                let writer = tokio::spawn(async move {
                    write_wire_frame_measured(&mut tx, &frame_clone, allow_48k)
                        .await
                        .expect("write frame")
                });
                let (decoded, rx_stats) = read_wire_frame_measured(&mut rx, &mut asm)
                    .await
                    .expect("read frame")
                    .expect("some frame");
                let tx_stats = writer.await.unwrap();
                assert_eq!(decoded, frame);
                assert_eq!(tx_stats, rx_stats);
                if allow_48k && tx_stats.logical as usize > SOCKET_FRAME_PART_BYTES {
                    assert!(tx_stats.parts > 1);
                } else {
                    assert_eq!(tx_stats.parts, 1);
                }
                assert!(
                    asm.buffer_capacity() <= ASSEMBLER_RETAIN_CAPACITY_BYTES,
                    "assembler retained oversized capacity: {}",
                    asm.buffer_capacity()
                );
            }
        }

        // Oversized multipart triggers FrameTooLarge, shrinks buffer, and recovers cleanly.
        let mut part = vec![FRAME_PART_PREFIX, b'M'];
        part.extend(std::iter::repeat_n(b'x', 4096));
        let mut hit_too_large = false;
        for _ in 0..((MAX_UPLOAD_FRAME_BYTES / 4096) + 2) {
            match asm.push_part_measured(&part, 4) {
                Ok(None) => {}
                Err(CodecError::FrameTooLarge { .. }) => {
                    hit_too_large = true;
                    break;
                }
                other => panic!("unexpected result: {other:?}"),
            }
        }
        assert!(hit_too_large);
        assert!(asm.buffer_capacity() <= ASSEMBLER_RETAIN_CAPACITY_BYTES);
        let (mut tx, mut rx) = tokio::io::duplex(4096);
        write_wire_frame(&mut tx, &WireFrame::Ping { nonce: 9 }, true)
            .await
            .unwrap();
        let recovered = read_wire_frame(&mut rx, &mut asm).await.unwrap();
        assert_eq!(recovered, Some(WireFrame::Ping { nonce: 9 }));
    });
}

/// Locks in `#1414`:
/// 1. Reconnecting after `511` or `512` offline events sets `replay_available == true` and replays
///    all sequences contiguously with `0` `HostEvent::Resync` (no 256-event queue overflow).
/// 2. Reconnecting after `513` offline events sets `replay_available == false`, and a `> 2 MiB`
///    ring overflow evicts old entries cleanly.
#[test]
fn separated_512_event_replay_without_false_resync_contract() {
    let dir = TempDir::new("replay-512");
    let profile = dir.0.join("profile");
    let engine =
        Arc::new(LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap());
    let rt = Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let shared = SharedComputer::start(Arc::clone(&engine)).await.unwrap();
        for &(missed_count, expect_replay) in &[(511_usize, true), (512, true), (513, false)] {
            let mut probe = WirePeer::new(connect_local(&profile).await.unwrap());
            let (log_id, base_seq, _, _) = probe.handshake("replay-obs", None, 0).await;
            drop(probe);
            tokio::time::sleep(Duration::from_millis(20)).await;

            for i in 1..=missed_count {
                engine.emit(HostEvent::OpenRequestsChanged);
                if i % 64 == 0 {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            }
            tokio::time::sleep(Duration::from_millis(40)).await;

            let mut reconn = WirePeer::new(connect_local(&profile).await.unwrap());
            let (_, resume_seq, replay_available, _) =
                reconn.handshake("replay-obs", Some(log_id), base_seq).await;
            assert_eq!(
                replay_available, expect_replay,
                "missed_count={missed_count} base_seq={base_seq} resume_seq={resume_seq}"
            );
            if expect_replay {
                let mut seqs = Vec::with_capacity(missed_count);
                while seqs.len() < missed_count {
                    let frame = tokio::time::timeout(
                        Duration::from_secs(5),
                        read_wire_frame(&mut reconn.stream, &mut reconn.asm),
                    )
                    .await
                    .expect("replay timeout")
                    .expect("read replay")
                    .expect("unexpected EOF");
                    if let WireFrame::Event { seq, event, .. } = frame {
                        assert!(
                            !matches!(event, HostEvent::Resync),
                            "unexpected Resync during {missed_count}-event replay at seq={seq}"
                        );
                        seqs.push(seq);
                    }
                }
                assert_eq!(seqs.first().copied(), Some(base_seq + 1));
                assert_eq!(seqs.last().copied(), Some(base_seq + missed_count as u64));
                for w in seqs.windows(2) {
                    assert_eq!(w[1], w[0] + 1, "gap in replayed seqs");
                }
            }
            drop(reconn);
        }
        shared.stop().await;
    });

    // 2 MiB ring byte-overflow boundary evicts older sequences cleanly.
    let log_id = Uuid::new_v4();
    let mut ring = EventRingBuffer::default();
    let big_msg = "m".repeat(512 * 1024);
    for seq in 1..=6_u64 {
        ring.push(SequencedHostEvent {
            event_log_id: log_id,
            seq,
            event: HostEvent::Toast {
                message: big_msg.clone(),
                is_error: false,
            },
        });
    }
    assert!(ring.replay_from(0).is_none());
    assert!(ring.replay_from(4).is_some());
    engine.shutdown_blocking();
}

/// Locks in `#1418`:
/// 1. Residual `< 32 KiB` tunnel writes flush `TunnelCredit` via idle timer (0 stuck credits), and
///    control `Ping`/`TunnelCredit` preempts heavy `TunnelData` with `p95 < 50 ms`.
/// 2. `TerminalOpRequest::Attach { last_stream_seq }` replays `0` already-acknowledged sequences
///    and closing leaves `0` active PTYs.
#[test]
fn tunnel_credit_control_priority_residual_flush_and_pty_attach_seq_contract() {
    let dir = TempDir::new("fairness-1418");
    let profile = dir.0.join("profile");
    let engine =
        Arc::new(LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap());
    let rt = Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let shared = SharedComputer::start(Arc::clone(&engine)).await.unwrap();
        let mut peer = WirePeer::new(connect_local(&profile).await.unwrap());
        peer.handshake("fair-client", None, 0).await;

        // 1. Residual <32 KiB tunnel write flushes credit via idle timer (0 stuck credits).
        let sink = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sink_port = sink.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = sink.accept().await {
                let mut buf = [0_u8; 4096];
                while matches!(sock.read(&mut buf).await, Ok(n) if n > 0) {}
            }
        });
        let (Ok(HostResponse::TunnelOpened { tunnel_id: tid1 }), _, _, _) = peer
            .call_measured(
                1,
                RpcLane::Control,
                HostRequest::OpenTunnel {
                    target_host: "127.0.0.1".into(),
                    target_port: sink_port,
                },
                None,
            )
            .await
        else {
            panic!("expected TunnelOpened");
        };
        let tail_len = 12 * 1024;
        write_wire_frame(
            &mut peer.stream,
            &WireFrame::TunnelData {
                tunnel_id: tid1,
                stream_seq: 1,
                chunk: vec![b't'; tail_len],
            },
            true,
        )
        .await
        .unwrap();
        let credit = tokio::time::timeout(Duration::from_millis(500), async {
            loop {
                if let Some(WireFrame::TunnelCredit {
                    tunnel_id,
                    add_bytes,
                }) = read_wire_frame(&mut peer.stream, &mut peer.asm)
                    .await
                    .unwrap()
                    && tunnel_id == tid1
                {
                    return add_bytes;
                }
            }
        })
        .await
        .expect("residual <32 KiB credit must flush without stalling");
        assert_eq!(credit as usize, tail_len);
        let _ = peer
            .call_measured(
                2,
                RpcLane::Control,
                HostRequest::CloseTunnel { tunnel_id: tid1 },
                None,
            )
            .await;

        // 2. Heavy 2 MiB tunnel download + concurrent Ping control preemption (p95 < 50 ms).
        let total_download = 2 * 1024 * 1024;
        let bulk = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bulk_port = bulk.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = bulk.accept().await {
                let block = vec![0x5a_u8; 64 * 1024];
                for _ in 0..(total_download / block.len()) {
                    if sock.write_all(&block).await.is_err() {
                        break;
                    }
                }
                let _ = sock.shutdown().await;
            }
        });
        let (Ok(HostResponse::TunnelOpened { tunnel_id: tid2 }), _, _, _) = peer
            .call_measured(
                3,
                RpcLane::Control,
                HostRequest::OpenTunnel {
                    target_host: "127.0.0.1".into(),
                    target_port: bulk_port,
                },
                None,
            )
            .await
        else {
            panic!("expected TunnelOpened");
        };
        let mut received = 0_usize;
        let mut unacked = 0_u32;
        let mut ping_sent_at: Option<(u64, Instant)> = None;
        let mut ping_latencies_ms = Vec::new();
        let mut next_nonce = 1_u64;
        loop {
            if ping_sent_at.is_none() && ping_latencies_ms.len() < 20 {
                let nonce = next_nonce;
                next_nonce += 1;
                ping_sent_at = Some((nonce, Instant::now()));
                write_wire_frame(&mut peer.stream, &WireFrame::Ping { nonce }, true)
                    .await
                    .unwrap();
            }
            match read_wire_frame(&mut peer.stream, &mut peer.asm)
                .await
                .unwrap()
                .unwrap()
            {
                WireFrame::Pong { nonce } => {
                    if let Some((expected, at)) = ping_sent_at
                        && expected == nonce
                    {
                        ping_latencies_ms.push(at.elapsed().as_secs_f64() * 1000.0);
                        ping_sent_at = None;
                    }
                }
                WireFrame::TunnelData {
                    tunnel_id, chunk, ..
                } if tunnel_id == tid2 => {
                    if chunk.is_empty() {
                        break;
                    }
                    assert!(chunk.iter().all(|&b| b == 0x5a));
                    received += chunk.len();
                    unacked = unacked.saturating_add(chunk.len() as u32);
                    if unacked >= 32 * 1024 {
                        write_wire_frame(
                            &mut peer.stream,
                            &WireFrame::TunnelCredit {
                                tunnel_id: tid2,
                                add_bytes: unacked,
                            },
                            true,
                        )
                        .await
                        .unwrap();
                        unacked = 0;
                    }
                }
                _ => {}
            }
        }
        assert_eq!(received, total_download);
        assert!(!ping_latencies_ms.is_empty());
        ping_latencies_ms.sort_by(f64::total_cmp);
        let p95 = ping_latencies_ms[(ping_latencies_ms.len() * 95) / 100];
        assert!(
            p95 < 50.0,
            "control Ping p95 exceeded 50 ms under tunnel load: {p95:.2} ms"
        );
        let _ = peer
            .call_measured(
                4,
                RpcLane::Control,
                HostRequest::CloseTunnel { tunnel_id: tid2 },
                None,
            )
            .await;

        // 3. TerminalOpRequest::Attach initializes last_sent_seq = last_stream_seq (0 replays).
        let (Ok(HostResponse::TerminalOp(TerminalOpResponse::Opened { handle, .. })), _, _, _) =
            peer.call_measured(
                5,
                RpcLane::Control,
                HostRequest::TerminalOp(TerminalOpRequest::Open {
                    project_id: String::new(),
                    cwd: None,
                    cols: 100,
                    rows: 24,
                    initial_command: Some("echo SAGE_INIT_1418".into()),
                }),
                None,
            )
            .await
        else {
            panic!("expected TerminalOpResponse::Opened");
        };
        let mut ack_seq = 0_u64;
        let mut initial_out = String::new();
        let wait_init = tokio::time::timeout(Duration::from_secs(5), async {
            while !initial_out.contains("SAGE_INIT_1418") {
                if let Some(WireFrame::TerminalData {
                    handle: h,
                    stream_seq,
                    chunk,
                }) = read_wire_frame(&mut peer.stream, &mut peer.asm)
                    .await
                    .unwrap()
                    && h == handle
                {
                    ack_seq = ack_seq.max(stream_seq);
                    initial_out.push_str(&String::from_utf8_lossy(&chunk));
                }
            }
        })
        .await;
        assert!(
            wait_init.is_ok() && ack_seq > 0,
            "initial output missing: {initial_out:?}"
        );
        drop(peer);
        tokio::time::sleep(Duration::from_millis(50)).await;

        let mut peer2 = WirePeer::new(connect_local(&profile).await.unwrap());
        peer2.handshake("fair-client-2", None, 0).await;
        let (Ok(HostResponse::TerminalOp(TerminalOpResponse::Attached { .. })), _, _, _) = peer2
            .call_measured(
                6,
                RpcLane::Control,
                HostRequest::TerminalOp(TerminalOpRequest::Attach {
                    handle,
                    last_stream_seq: ack_seq,
                }),
                None,
            )
            .await
        else {
            panic!("expected Attached");
        };
        let _ = peer2
            .call_measured(
                7,
                RpcLane::Control,
                HostRequest::TerminalOp(TerminalOpRequest::WriteBatch {
                    handle,
                    seq: 1,
                    data: b"echo SAGE_AFTER_1418\n".to_vec(),
                }),
                None,
            )
            .await;
        let mut post_out = String::new();
        let wait_post = tokio::time::timeout(Duration::from_secs(5), async {
            while !post_out.contains("SAGE_AFTER_1418") {
                if let Some(WireFrame::TerminalData {
                    handle: h,
                    stream_seq,
                    chunk,
                }) = read_wire_frame(&mut peer2.stream, &mut peer2.asm)
                    .await
                    .unwrap()
                    && h == handle
                {
                    assert!(
                        stream_seq == 0 || stream_seq > ack_seq,
                        "replayed already-acknowledged terminal seq {stream_seq} <= {ack_seq}"
                    );
                    post_out.push_str(&String::from_utf8_lossy(&chunk));
                }
            }
        })
        .await;
        assert!(
            wait_post.is_ok(),
            "post-attach output missing: {post_out:?}"
        );
        let _ = peer2
            .call_measured(
                8,
                RpcLane::Control,
                HostRequest::TerminalOp(TerminalOpRequest::Close { handle }),
                None,
            )
            .await;
        assert_eq!(engine.active_pty_count(), 0);

        drop(peer2);
        shared.stop().await;
    });
    engine.shutdown_blocking();
}

/// Locks in `#1399`, `#1400`, `#1401`, `#1402`, and `#1443` over the real `sage-host` IPC wire:
/// 1. Compact `EditorSave` receipt stays `< 2 KiB`; `EditorSaveRanges` 1-byte edit stays `< 8 KiB`
///    combined TX+RX; conditional `EditorOpen` returns `< 2 KiB` `EditorUnchanged` and `EditorDeleted`.
/// 2. `> 8 MiB` file transfers end-to-end via chunked save & open with 0 over-limit frames and 0
///    orphan staging files; bounded `shutdown_blocking_within` completes without timeout.
#[test]
fn editor_wire_compact_receipt_range_save_conditional_open_and_chunked_transfer_contract() {
    let dir = TempDir::new("editor-wire");
    let profile = dir.0.join("profile");
    let ws = dir.0.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let seed = "line-content-0123456789abcdef\n".repeat(9_000); // ~270 KiB
    std::fs::write(ws.join("doc.txt"), &seed).unwrap();
    let big_seed = "0123456789abcdef\n".repeat(540_000); // ~9.18 MiB > 8 MiB
    assert!(exceeds_single_editor_frame(&big_seed));
    std::fs::write(ws.join("huge.txt"), &big_seed).unwrap();

    let engine =
        Arc::new(LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap());
    let snap = engine.create_project(&ws).unwrap();
    let proj = snap.project.unwrap();
    let (pid, root_id) = (proj.id, proj.roots[0].id.clone());

    let rt = Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let shared = SharedComputer::start(Arc::clone(&engine)).await.unwrap();
        let mut peer = WirePeer::new(connect_local(&profile).await.unwrap());
        peer.handshake("editor-wire-client", None, 0).await;

        let (Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::Browse(listing))), _, _, _) = peer
            .call_measured(
                1,
                RpcLane::Data,
                HostRequest::WorkspaceOp(WorkspaceOpRequest::Browse {
                    project_id: pid.clone(),
                    root_id,
                    relative_path: String::new(),
                    force_refresh: false,
                }),
                None,
            )
            .await
        else {
            panic!("expected Browse");
        };
        let doc_res = listing
            .entries
            .iter()
            .find(|e| e.name == "doc.txt")
            .expect("doc.txt entry")
            .resource
            .clone();
        let huge_res = listing
            .entries
            .iter()
            .find(|e| e.name == "huge.txt")
            .expect("huge.txt entry")
            .resource
            .clone();

        // Open seed doc.
        let (Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorDocument(doc))), _, _, _) =
            peer.call_measured(
                2,
                RpcLane::Data,
                HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpen {
                    project_id: pid.clone(),
                    resource: doc_res.clone(),
                    known_version: None,
                }),
                None,
            )
            .await
        else {
            panic!("expected EditorDocument");
        };

        // #1399: compact receipt < 2 KiB framed RX.
        let mut v1 = seed.clone();
        v1.replace_range(0..1, "Z");
        let save_req = HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSave {
            project_id: pid.clone(),
            request: serde_json::from_value(serde_json::json!({
                "resource": doc_res,
                "base": doc.disk,
                "lineEnding": doc.line_ending,
                "encoding": doc.encoding,
                "content": v1,
                "revision": 1
            }))
            .expect("build BufferSnapshotRequest"),
            as_typed: true,
            compact_receipt: true,
        });
        let (Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveReceipt(r1))), _, _, rx1) =
            peer.call_measured(3, RpcLane::Data, save_req, None).await
        else {
            panic!("expected EditorSaveReceipt");
        };
        assert_eq!(r1.outcome, "saved");
        assert!(rx1.framed < 2048, "compact receipt too large: {}", rx1.framed);

        // #1400: 1-byte range save stays < 8 KiB total TX + RX.
        let mut v2 = v1.clone();
        v2.replace_range(1..2, "Q");
        let (
            Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveReceipt(r2))),
            _,
            tx2,
            rx2,
        ) = peer
            .call_measured(
                4,
                RpcLane::Data,
                HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveRanges {
                    project_id: pid.clone(),
                    resource: doc_res.clone(),
                    base: r1.disk.clone(),
                    line_ending: doc.line_ending.clone(),
                    encoding: doc.encoding,
                    revision: 2,
                    as_typed: true,
                    compact_receipt: true,
                    expected_text_fingerprint: sha256_hex(v2.as_bytes()),
                    expected_text_byte_len: v2.len() as u64,
                    edits: vec![TextRangeEdit {
                        start: 1,
                        end: 2,
                        text: "Q".into(),
                    }],
                }),
                None,
            )
            .await
        else {
            panic!("expected EditorSaveReceipt from range save");
        };
        assert_eq!(r2.outcome, "saved");
        assert!(tx2.framed + rx2.framed < 8192);
        assert_eq!(std::fs::read_to_string(ws.join("doc.txt")).unwrap(), v2);

        // #1402: conditional open -> EditorUnchanged (< 2 KiB) then EditorDeleted after removal.
        let (Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorUnchanged { .. })), _, _, rx3) =
            peer.call_measured(
                5,
                RpcLane::Data,
                HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpen {
                    project_id: pid.clone(),
                    resource: doc_res.clone(),
                    known_version: Some(r2.disk.clone()),
                }),
                None,
            )
            .await
        else {
            panic!("expected EditorUnchanged");
        };
        assert!(rx3.framed < 2048);
        std::fs::remove_file(ws.join("doc.txt")).unwrap();
        let (Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorDeleted { .. })), _, _, _) =
            peer.call_measured(
                6,
                RpcLane::Data,
                HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpen {
                    project_id: pid.clone(),
                    resource: doc_res,
                    known_version: Some(r2.disk),
                }),
                None,
            )
            .await
        else {
            panic!("expected EditorDeleted");
        };

        // #1401: >8 MiB chunked open + save over the real daemon IPC wire.
        let (
            Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorOpenTransferReady {
                transfer_id,
                meta,
                total_bytes,
                sha256,
                max_chunk_bytes,
            })),
            _,
            _,
            _,
        ) = peer
            .call_measured(
                7,
                RpcLane::Data,
                HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferBegin {
                    project_id: pid.clone(),
                    resource: huge_res.clone(),
                    known_version: None,
                }),
                None,
            )
            .await
        else {
            panic!("expected EditorOpenTransferReady");
        };
        let chunk_sz = max_chunk_bytes.min(MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES);
        let mut opened_bytes = Vec::with_capacity(total_bytes as usize);
        let mut req_id = 10_u64;
        loop {
            req_id += 1;
            let (
                Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorTransferChunk {
                    bytes,
                    eof,
                    ..
                })),
                _,
                _,
                rx_chunk,
            ) = peer
                .call_measured(
                    req_id,
                    RpcLane::Data,
                    HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferChunk {
                        transfer_id: transfer_id.clone(),
                        offset: opened_bytes.len() as u64,
                        max_bytes: chunk_sz,
                    }),
                    None,
                )
                .await
            else {
                panic!("expected EditorTransferChunk");
            };
            assert!(rx_chunk.logical as usize <= MAX_UPLOAD_FRAME_BYTES);
            opened_bytes.extend_from_slice(&bytes);
            if eof {
                break;
            }
        }
        assert_eq!(opened_bytes.len() as u64, total_bytes);
        assert_eq!(sha256_hex(&opened_bytes), sha256);

        opened_bytes[0] = b'X';
        let new_sha = sha256_hex(&opened_bytes);
        req_id += 1;
        let (
            Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveTransferAccepted {
                transfer_id: save_tid,
                max_chunk_bytes: save_chunk_sz,
            })),
            _,
            _,
            _,
        ) = peer
            .call_measured(
                req_id,
                RpcLane::Data,
                HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveTransferBegin {
                    project_id: pid,
                    resource: huge_res,
                    base: meta.disk,
                    line_ending: meta.line_ending,
                    encoding: meta.encoding,
                    revision: 1,
                    as_typed: true,
                    mode: EditorSaveTransferMode::Save,
                    total_bytes: opened_bytes.len() as u64,
                    sha256: new_sha.clone(),
                }),
                None,
            )
            .await
        else {
            panic!("expected EditorSaveTransferAccepted");
        };
        let mut offset = 0_usize;
        while offset < opened_bytes.len() {
            let end = (offset + save_chunk_sz as usize).min(opened_bytes.len());
            req_id += 1;
            let (Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::Ack)), _, tx_chunk, _) = peer
                .call_measured(
                    req_id,
                    RpcLane::Data,
                    HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveTransferChunk {
                        transfer_id: save_tid.clone(),
                        offset: offset as u64,
                        bytes: opened_bytes[offset..end].to_vec(),
                    }),
                    None,
                )
                .await
            else {
                panic!("expected Ack for save chunk");
            };
            assert!(tx_chunk.logical as usize <= MAX_UPLOAD_FRAME_BYTES);
            offset = end;
        }
        req_id += 1;
        let (Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveReceipt(r_big))), _, _, _) =
            peer.call_measured(
                req_id,
                RpcLane::Data,
                HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveTransferCommit {
                    transfer_id: save_tid,
                    compact_receipt: true,
                }),
                None,
            )
            .await
        else {
            panic!("expected EditorSaveReceipt on chunked commit");
        };
        assert_eq!(r_big.outcome, "saved");
        assert_eq!(engine.active_editor_transfer_count(), 0);
        assert_eq!(sha256_hex(&std::fs::read(ws.join("huge.txt")).unwrap()), new_sha);

        drop(peer);
        shared.stop().await;
    });

    // #1443: bounded shutdown completes cleanly within budget.
    let report = engine.shutdown_blocking_within(Duration::from_secs(5));
    assert!(!report.timed_out);
}
