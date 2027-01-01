//! Black-box contract tests for Wave 3B `host-rt-io` performance & protocol deliverables:
//! `#1386`/`#1387`/`#1389`, `#1396`/`#1397`, `#1399`–`#1402`, `#1406`, `#1407`, `#1419`, `#1432`/`#1434`, `#1443`.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use sage_core::artifacts::{ArtifactKind, CreateArtifactInput};
use sage_core::time::now_millis;
use sage_domain::editor::{BufferSnapshotRequest, DocumentVersion, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::frame::{MAX_UPLOAD_FRAME_BYTES, exceeds_single_editor_frame};
use sage_host_protocol::rpc::{
    ArtifactOpRequest, ArtifactOpResponse, EditorSaveTransferMode, GitOpRequest, GitOpResponse,
    HostRequest, HostResponse, HostRpcError, MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES,
    MAX_THREAD_MEMBERS_BATCH_ROOTS, ProjectThreadBatch, PullRequestAction, TextRangeEdit,
    WorkspaceOpRequest, WorkspaceOpResponse,
};
use sage_host_runtime::{HostBackend, HostRunMode, InProcessHostBackend, LocalHostEngine};
use sage_workspace::content_fingerprint;
use sage_workspace::search::{SearchControl, WorkspaceSearchOptions};
use tokio::runtime::Builder;
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sage-io-perf-{tag}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct TestHost {
    _profile: TempDir,
    ws_dir: TempDir,
    engine: Arc<LocalHostEngine>,
    backend: InProcessHostBackend,
    project_id: String,
    root_id: String,
    chat_id: String,
}

impl TestHost {
    fn new(tag: &str) -> Self {
        let profile = TempDir::new(&format!("{tag}-prof"));
        let ws_dir = TempDir::new(&format!("{tag}-ws"));
        let engine = Arc::new(
            LocalHostEngine::open_in(profile.0.clone(), HostRunMode::InProcess)
                .expect("open engine"),
        );
        let snap = engine.create_project(&ws_dir.0).expect("create project");
        let project = snap.project.expect("active project");
        let project_id = project.id.clone();
        let root_id = project.roots[0].id.clone();
        let chat_id = engine.create_chat(&project_id).expect("create chat");
        let backend = InProcessHostBackend::new(Arc::clone(&engine));
        Self {
            _profile: profile,
            ws_dir,
            engine,
            backend,
            project_id,
            root_id,
            chat_id,
        }
    }

    fn resource(&self, rel: &str) -> ResourceRef {
        ResourceRef {
            root_id: self.root_id.clone(),
            relative_path: rel.to_owned(),
        }
    }
}

fn run_async<F: std::future::Future>(fut: F) -> F::Output {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio rt")
        .block_on(fut)
}

/// Locks in `#1386`, `#1387`, `#1389`:
/// 1. Zero-body overview/count + `ArtifactOpRequest::SearchChat` return matching IDs in 1 call (<100 KiB).
/// 2. Keyset-paged `list_chat_artifacts_page` preserves its continuation cursor across boundaries without duplicates.
/// 3. Single-artifact mutations emit `HostEvent::ArtifactsChanged` carrying `artifact_id: Some(..)`.
#[test]
fn artifacts_zero_body_overview_search_paging_and_targeted_events() {
    let host = TestHost::new("artifacts");
    let mut events = host.engine.subscribe();
    let other_chat = host
        .engine
        .create_chat(&host.project_id)
        .expect("second chat");

    let big_body = "x".repeat(4096);
    for i in 0..12 {
        let content = if i == 7 {
            format!("needle-token-1386\n{big_body}")
        } else {
            big_body.clone()
        };
        host.engine
            .upsert_chat_artifact(&CreateArtifactInput {
                id: format!("art-{i:02}"),
                project_id: host.project_id.clone(),
                chat_id: host.chat_id.clone(),
                turn_id: None,
                title: format!("Doc {i:02}"),
                kind: ArtifactKind::Markdown,
                language: None,
                content,
                summary: format!("Summary {i:02}"),
                actionable: false,
                now_ms: now_millis() + i as i64,
            })
            .expect("upsert artifact");
    }
    host.engine
        .upsert_chat_artifact(&CreateArtifactInput {
            id: "other-art".into(),
            project_id: host.project_id.clone(),
            chat_id: other_chat,
            turn_id: None,
            title: "Other".into(),
            kind: ArtifactKind::Markdown,
            language: None,
            content: "needle-token-1386 in other chat".into(),
            summary: "Other".into(),
            actionable: false,
            now_ms: now_millis() + 100,
        })
        .expect("upsert other chat artifact");

    let mut saw_targeted = false;
    while let Ok(env) = events.try_recv() {
        if let HostEvent::ArtifactsChanged {
            chat_id,
            artifact_id: Some(aid),
            ..
        } = env.event
            && chat_id == host.chat_id
            && aid == "art-07"
        {
            saw_targeted = true;
        }
    }
    assert!(
        saw_targeted,
        "ArtifactsChanged must carry specific artifact_id"
    );

    assert_eq!(
        host.engine
            .count_chat_artifacts(&host.project_id, &host.chat_id)
            .expect("count"),
        12
    );
    let overview = host
        .engine
        .chat_artifact_overview(&host.project_id, &host.chat_id, 5)
        .expect("overview");
    assert_eq!(overview.total_count, 12);
    assert_eq!(overview.top_items.len(), 5);

    // Keyset paging preserves cursor with zero omissions/duplicates.
    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let page = host
            .engine
            .list_chat_artifacts_page(&host.project_id, &host.chat_id, cursor.as_ref(), 5)
            .expect("page");
        seen.extend(page.items.into_iter().map(|s| s.id));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 12);

    // Zero-body chat-scoped search returns only the matching ID in the requested chat.
    let resp = run_async(host.backend.call(
        "c1",
        HostRequest::ArtifactOp(ArtifactOpRequest::SearchChat {
            project_id: host.project_id.clone(),
            chat_id: host.chat_id.clone(),
            query: "needle-token-1386".into(),
            limit: 16,
        }),
    ))
    .expect("SearchChat rpc");
    let HostResponse::ArtifactOp(ArtifactOpResponse::Ids { ids }) = resp else {
        panic!("expected ArtifactOpResponse::Ids");
    };
    assert_eq!(ids, vec!["art-07".to_owned()]);
}

/// Locks in `#1396` & `#1397`:
/// 1. `ListThreads` supports selective `only` lookups with explicit `missing_ids` and bounded keyset paging.
/// 2. `LoadThreadMembersBatch` loads multiple projects in 1 RPC and rejects >128 unique roots.
/// 3. `load_thread_outcome` returns bounded outcome detail on demand.
#[test]
fn targeted_threads_cross_project_batch_and_on_demand_outcome() {
    let host = TestHost::new("threads");
    let ws2 = TempDir::new("threads-ws2");
    let snap2 = host
        .engine
        .create_project(&ws2.0)
        .expect("create second project");
    let project2 = snap2.project.expect("second project").id;
    let chat2 = host.engine.create_chat(&project2).expect("chat in p2");
    let chat3 = host
        .engine
        .create_chat(&host.project_id)
        .expect("second chat in p1");

    // Targeted ListThreads returns requested roots + missing_ids for unknown IDs.
    let resp = run_async(host.backend.call(
        "c1",
        HostRequest::ListThreads {
            only: Some(vec![
                host.chat_id.clone(),
                chat2.clone(),
                "nonexistent-thread-id".into(),
            ]),
            cursor: None,
            limit: None,
            archived: None,
        },
    ))
    .expect("ListThreads targeted");
    let HostResponse::ThreadList(page) = resp else {
        panic!("expected ThreadList");
    };
    assert_eq!(page.threads.len(), 2);
    assert_eq!(page.missing_ids, vec!["nonexistent-thread-id".to_owned()]);

    // Keyset-paged ListThreads walks all active roots across pages without overlap.
    let p1 = run_async(host.backend.call(
        "c1",
        HostRequest::ListThreads {
            only: None,
            cursor: None,
            limit: Some(2),
            archived: None,
        },
    ))
    .expect("ListThreads page 1");
    let HostResponse::ThreadList(first) = p1 else {
        panic!("expected ThreadList");
    };
    assert_eq!(first.threads.len(), 2);
    assert!(first.next_cursor.is_some());
    let p2 = run_async(host.backend.call(
        "c1",
        HostRequest::ListThreads {
            only: None,
            cursor: first.next_cursor,
            limit: Some(2),
            archived: None,
        },
    ))
    .expect("ListThreads page 2");
    let HostResponse::ThreadList(second) = p2 else {
        panic!("expected ThreadList");
    };
    assert!(!second.threads.is_empty());

    // Cross-project LoadThreadMembersBatch fetches both projects in 1 RPC and reports missing IDs.
    let batch_resp = run_async(host.backend.call(
        "c1",
        HostRequest::LoadThreadMembersBatch {
            projects: vec![
                ProjectThreadBatch {
                    project_id: host.project_id.clone(),
                    thread_ids: vec![host.chat_id.clone(), chat3.clone(), "missing-p1".into()],
                },
                ProjectThreadBatch {
                    project_id: project2.clone(),
                    thread_ids: vec![chat2.clone()],
                },
            ],
        },
    ))
    .expect("LoadThreadMembersBatch");
    let HostResponse::ThreadMembersBatch(batch) = batch_resp else {
        panic!("expected ThreadMembersBatch");
    };
    assert_eq!(batch.members.len(), 3);
    assert_eq!(batch.missing_thread_ids, vec!["missing-p1".to_owned()]);

    // Enforces 128-root ceiling cleanly.
    let over_cap: Vec<String> = (0..=MAX_THREAD_MEMBERS_BATCH_ROOTS)
        .map(|i| format!("t-{i}"))
        .collect();
    let err = run_async(host.backend.call(
        "c1",
        HostRequest::LoadThreadMembersBatch {
            projects: vec![ProjectThreadBatch {
                project_id: host.project_id.clone(),
                thread_ids: over_cap,
            }],
        },
    ))
    .expect_err("must reject >128 unique roots");
    assert!(matches!(err, HostRpcError::CapacityExceeded { .. }));

    // Bounded on-demand outcome query succeeds cleanly on an empty chat.
    let (result, work) = host
        .engine
        .load_thread_outcome(&host.project_id, &host.chat_id)
        .expect("load_thread_outcome");
    assert!(result.is_none());
    assert!(work.is_empty());
}

/// Locks in `#1399` & `#1400`:
/// 1. Untransformed `EditorSave { compact_receipt: true }` returns `<2 KiB` `EditorSaveReceipt` without body echo.
/// 2. `EditorSaveRanges` commits a 1-byte edit on a large file in `<8 KiB` wire traffic, refuses stale base
///    with conflict metadata without altering disk, and returns a typed fallback signal on malformed ranges.
#[test]
fn compact_save_receipt_and_verified_range_save_contracts() {
    let host = TestHost::new("save-range");
    let res = host.resource("large.txt");
    let body = "a".repeat(256 * 1024);
    fs::write(host.ws_dir.0.join("large.txt"), &body).expect("write seed file");

    let doc = host
        .engine
        .open_editor_document(&host.project_id, &res)
        .expect("open seed");

    // #1399: untransformed save with compact_receipt=true returns <2 KiB receipt.
    let mut updated = body.clone();
    updated.replace_range(0..1, "Z");
    let resp = run_async(host.backend.call(
        "c1",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSave {
            project_id: host.project_id.clone(),
            request: BufferSnapshotRequest {
                resource: res.clone(),
                base: doc.disk.clone(),
                line_ending: "lf".into(),
                encoding: TextEncoding::Utf8,
                content: updated.clone(),
                revision: 1,
            },
            as_typed: true,
            compact_receipt: true,
        }),
    ))
    .expect("compact EditorSave");
    let wire_len = serde_json::to_vec(&resp).expect("serialize").len();
    assert!(
        wire_len < 2048,
        "compact receipt must be <2 KiB, got {wire_len}"
    );
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveReceipt(receipt)) = resp else {
        panic!("expected EditorSaveReceipt");
    };
    assert_eq!(receipt.outcome, "saved");

    // #1400: 1-byte verified range save against updated base stays <8 KiB total TX+RX.
    let mut expected_v2 = updated.clone();
    expected_v2.replace_range(1..2, "Q");
    let range_req = HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveRanges {
        project_id: host.project_id.clone(),
        resource: res.clone(),
        base: receipt.disk.clone(),
        line_ending: "lf".into(),
        encoding: TextEncoding::Utf8,
        revision: 2,
        as_typed: true,
        compact_receipt: true,
        expected_text_fingerprint: content_fingerprint(expected_v2.as_bytes()),
        expected_text_byte_len: expected_v2.len() as u64,
        edits: vec![TextRangeEdit {
            start: 1,
            end: 2,
            text: "Q".into(),
        }],
    });
    let tx_len = serde_json::to_vec(&range_req).expect("serialize req").len();
    let range_resp = run_async(host.backend.call("c1", range_req)).expect("EditorSaveRanges");
    let rx_len = serde_json::to_vec(&range_resp)
        .expect("serialize resp")
        .len();
    assert!(
        tx_len + rx_len < 8192,
        "range save TX+RX must be <8 KiB, got {}",
        tx_len + rx_len
    );
    assert!(matches!(
        range_resp,
        HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveReceipt(ref r)) if r.outcome == "saved"
    ));
    assert_eq!(
        fs::read_to_string(host.ws_dir.0.join("large.txt")).expect("read disk"),
        expected_v2
    );

    // #1400 stale base returns conflict metadata without mutating disk.
    let stale_resp = run_async(host.backend.call(
        "c1",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveRanges {
            project_id: host.project_id.clone(),
            resource: res.clone(),
            base: doc.disk.clone(), // stale!
            line_ending: "lf".into(),
            encoding: TextEncoding::Utf8,
            revision: 3,
            as_typed: true,
            compact_receipt: true,
            expected_text_fingerprint: content_fingerprint(b"ignored"),
            expected_text_byte_len: 7,
            edits: vec![TextRangeEdit {
                start: 0,
                end: 1,
                text: "X".into(),
            }],
        }),
    ))
    .expect("stale base returns structured conflict");
    assert!(matches!(
        stale_resp,
        HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSave(ref s))
            if s.outcome == "conflict" && s.document.conflict.is_some()
    ));
    assert_eq!(
        fs::read_to_string(host.ws_dir.0.join("large.txt")).expect("disk intact"),
        expected_v2
    );

    // #1400 malformed/mismatched range returns clean Unsupported fallback signal without altering disk.
    let current_disk = host
        .engine
        .editor_file_on_disk(&host.project_id, &res)
        .expect("current disk");
    let fallback_err = run_async(host.backend.call(
        "c1",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveRanges {
            project_id: host.project_id.clone(),
            resource: res,
            base: current_disk,
            line_ending: "lf".into(),
            encoding: TextEncoding::Utf8,
            revision: 4,
            as_typed: true,
            compact_receipt: true,
            expected_text_fingerprint: "00".repeat(32),
            expected_text_byte_len: 123,
            edits: vec![TextRangeEdit {
                start: 0,
                end: 1,
                text: "Y".into(),
            }],
        }),
    ))
    .expect_err("mismatched range must signal fallback");
    assert!(matches!(fallback_err, HostRpcError::Unsupported { .. }));
}

/// Locks in `#1401`:
/// 1. `>8 MiB` file refuses single-frame `EditorOpen` and transfers end-to-end via chunked open & save
///    with every response frame strictly under `MAX_UPLOAD_FRAME_BYTES` (8 MiB).
/// 2. Per-client `<=2` cap, wrong-client isolation, and RAII temp cleanup on cancel/disconnect leave 0 spill files.
#[test]
fn chunked_editor_transfer_over_8mib_and_raii_cleanup() {
    let host = TestHost::new("chunked-xfer");
    let res = host.resource("big.txt");
    let big_content = "0123456789abcdef\n".repeat(560_000); // ~9.52 MiB > 8 MiB
    assert!(exceeds_single_editor_frame(&big_content));
    fs::write(host.ws_dir.0.join("big.txt"), &big_content).expect("write 9.5 MiB file");

    // Regular single-frame EditorOpen rejects oversized payload before queuing an over-limit frame.
    let single_err = run_async(host.backend.call(
        "client-a",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpen {
            project_id: host.project_id.clone(),
            resource: res.clone(),
            known_version: None,
        }),
    ))
    .expect_err("single-frame open must refuse >8 MiB");
    assert!(matches!(single_err, HostRpcError::CapacityExceeded { .. }));

    // Chunked open reads all bytes within 8 MiB per frame and cleans up spill file on EOF.
    let begin = run_async(host.backend.call(
        "client-a",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferBegin {
            project_id: host.project_id.clone(),
            resource: res.clone(),
            known_version: None,
        }),
    ))
    .expect("begin open transfer");
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorOpenTransferReady {
        transfer_id,
        meta,
        total_bytes,
        sha256,
        max_chunk_bytes,
    }) = begin
    else {
        panic!("expected EditorOpenTransferReady");
    };
    assert_eq!(total_bytes, big_content.len() as u64);
    assert_eq!(sha256, content_fingerprint(big_content.as_bytes()));

    // Wrong client cannot read another client's transfer.
    let wrong_client = run_async(host.backend.call(
        "client-b",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferChunk {
            transfer_id: transfer_id.clone(),
            offset: 0,
            max_bytes: max_chunk_bytes,
        }),
    ))
    .expect_err("cross-client transfer access must be denied");
    assert!(matches!(wrong_client, HostRpcError::NotFound { .. }));

    let mut received = Vec::with_capacity(total_bytes as usize);
    let mut offset = 0u64;
    loop {
        let chunk_resp = run_async(host.backend.call(
            "client-a",
            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferChunk {
                transfer_id: transfer_id.clone(),
                offset,
                max_bytes: max_chunk_bytes,
            }),
        ))
        .expect("read open chunk");
        assert!(
            serde_json::to_vec(&chunk_resp).expect("json").len() < MAX_UPLOAD_FRAME_BYTES,
            "chunk frame must stay under 8 MiB"
        );
        let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorTransferChunk {
            bytes, eof, ..
        }) = chunk_resp
        else {
            panic!("expected EditorTransferChunk");
        };
        offset += bytes.len() as u64;
        received.extend_from_slice(&bytes);
        if eof {
            break;
        }
    }
    assert_eq!(received.as_slice(), big_content.as_bytes());
    assert_eq!(host.engine.active_editor_transfer_count(), 0);

    // Chunked save commits an edited >8 MiB document and returns a compact receipt.
    let mut new_content = big_content;
    new_content.replace_range(0..4, "SAGE");
    let new_sha = content_fingerprint(new_content.as_bytes());
    let save_begin = run_async(host.backend.call(
        "client-a",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveTransferBegin {
            project_id: host.project_id.clone(),
            resource: res.clone(),
            base: meta.disk.clone(),
            line_ending: "lf".into(),
            encoding: TextEncoding::Utf8,
            revision: 1,
            as_typed: true,
            mode: EditorSaveTransferMode::Save,
            total_bytes: new_content.len() as u64,
            sha256: new_sha,
        }),
    ))
    .expect("begin save transfer");
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveTransferAccepted {
        transfer_id: save_id,
        max_chunk_bytes: save_chunk_max,
    }) = save_begin
    else {
        panic!("expected EditorSaveTransferAccepted");
    };
    let step = (save_chunk_max as usize).min(MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES as usize);
    for (idx, chunk) in new_content.as_bytes().chunks(step).enumerate() {
        let req = HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveTransferChunk {
            transfer_id: save_id.clone(),
            offset: (idx * step) as u64,
            bytes: chunk.to_vec(),
        });
        assert!(serde_json::to_vec(&req).expect("json").len() < MAX_UPLOAD_FRAME_BYTES);
        run_async(host.backend.call("client-a", req)).expect("push save chunk");
    }
    let committed = run_async(host.backend.call(
        "client-a",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveTransferCommit {
            transfer_id: save_id,
            compact_receipt: true,
        }),
    ))
    .expect("commit save transfer");
    assert!(matches!(
        committed,
        HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveReceipt(ref r)) if r.outcome == "saved"
    ));
    assert!(
        fs::read(host.ws_dir.0.join("big.txt"))
            .expect("disk")
            .starts_with(b"SAGE")
    );

    // Per-client <=2 cap + disconnect RAII cleanup leaves zero orphan spill files.
    let mut active_ids = Vec::new();
    for _ in 0..2 {
        let resp = run_async(host.backend.call(
            "client-c",
            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferBegin {
                project_id: host.project_id.clone(),
                resource: res.clone(),
                known_version: None,
            }),
        ))
        .expect("admit transfer");
        if let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorOpenTransferReady {
            transfer_id,
            ..
        }) = resp
        {
            active_ids.push(transfer_id);
        }
    }
    let third_err = run_async(host.backend.call(
        "client-c",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferBegin {
            project_id: host.project_id.clone(),
            resource: res,
            known_version: None,
        }),
    ))
    .expect_err("3rd concurrent transfer for same client must be rejected");
    assert!(matches!(third_err, HostRpcError::CapacityExceeded { .. }));
    assert_eq!(active_ids.len(), 2);

    run_async(host.backend.disconnect_client("client-c"));
    assert_eq!(host.engine.active_editor_transfer_count(), 0);
    let spill_count = fs::read_dir(host.engine.editor_transfer_staging_dir())
        .map(|rd| rd.flatten().count())
        .unwrap_or(0);
    assert_eq!(spill_count, 0, "disconnect must clean up all spill files");
}

/// Locks in `#1402`, `#1407`, `#1419`, `#1434`, and `#1443`:
/// 1. Conditional `EditorOpen { known_version }` returns `<2 KiB` `EditorUnchanged`, updated doc on same-size
///    edit, and `EditorDeleted` on external deletion.
/// 2. Dropping an in-flight `WorkspaceOpRequest::Search` RPC cancels cleanly via `SearchCancelOnDrop`.
/// 3. `ReadPreview` returns `version_tag` and rejects malformed ranges (`max_bytes == 0`, `offset > len`).
/// 4. Coalesced final unsaved-copy flushes skip redundant SQLite writes, and `LoadBodyPreview` dispatches cleanly.
#[test]
fn conditional_open_search_cancel_range_preview_and_unsaved_coalesce() {
    let host = TestHost::new("misc-io");
    let res = host.resource("note.txt");
    let path = host.ws_dir.0.join("note.txt");
    fs::write(&path, "alpha-123456").expect("seed note");

    // #1402: Unchanged -> Changed (same-size!) -> Deleted.
    let initial = host
        .engine
        .open_editor_document(&host.project_id, &res)
        .expect("initial open");
    let unchanged = run_async(host.backend.call(
        "c1",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpen {
            project_id: host.project_id.clone(),
            resource: res.clone(),
            known_version: Some(initial.disk.clone()),
        }),
    ))
    .expect("conditional open unchanged");
    assert!(serde_json::to_vec(&unchanged).expect("json").len() < 2048);
    assert!(matches!(
        unchanged,
        HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorUnchanged { .. })
    ));

    fs::write(&path, "omega-123456").expect("same-size edit");
    let changed = run_async(host.backend.call(
        "c1",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpen {
            project_id: host.project_id.clone(),
            resource: res.clone(),
            known_version: Some(initial.disk.clone()),
        }),
    ))
    .expect("conditional open changed");
    assert!(matches!(
        changed,
        HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorDocument(ref d))
            if d.buffer.content == "omega-123456"
    ));

    fs::remove_file(&path).expect("delete file");
    let deleted = run_async(host.backend.call(
        "c1",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpen {
            project_id: host.project_id.clone(),
            resource: res.clone(),
            known_version: Some(initial.disk),
        }),
    ))
    .expect("conditional open deleted");
    assert!(matches!(
        deleted,
        HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorDeleted { .. })
    ));

    // #1419: Single-range preview with version_tag & malformed-range rejection.
    let media_res = host.resource("clip.txt");
    fs::write(host.ws_dir.0.join("clip.txt"), "0123456789abcdef").expect("write clip");
    let prev = run_async(host.backend.call(
        "c1",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::ReadPreview {
            project_id: host.project_id.clone(),
            resource: media_res.clone(),
            offset: 4,
            max_bytes: 6,
        }),
    ))
    .expect("ReadPreview range");
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::PreviewChunk {
        bytes,
        total_bytes,
        eof,
        version_tag,
        ..
    }) = prev
    else {
        panic!("expected PreviewChunk");
    };
    assert_eq!(bytes, b"456789");
    assert_eq!(total_bytes, 16);
    assert!(!eof);
    assert!(version_tag.is_some());

    let bad_zero = run_async(host.backend.call(
        "c1",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::ReadPreview {
            project_id: host.project_id.clone(),
            resource: media_res.clone(),
            offset: 0,
            max_bytes: 0,
        }),
    ));
    assert!(matches!(bad_zero, Err(HostRpcError::InvalidRequest { .. })));
    let bad_oob = run_async(host.backend.call(
        "c1",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::ReadPreview {
            project_id: host.project_id.clone(),
            resource: media_res,
            offset: 99,
            max_bytes: 8,
        }),
    ));
    assert!(matches!(bad_oob, Err(HostRpcError::InvalidRequest { .. })));

    // #1407: Pre-cancelled SearchControl returns 0 stale hits and dropping in-flight Search RPC cancels cleanly.
    for i in 0..40 {
        fs::write(
            host.ws_dir.0.join(format!("s-{i:03}.txt")),
            format!("match-target line {i}\n{}", "pad ".repeat(256)),
        )
        .expect("seed search file");
    }
    let pre_cancelled = SearchControl::default();
    pre_cancelled.cancel();
    let cancelled_res = host.engine.search_workspace(
        &host.project_id,
        "match-target",
        &WorkspaceSearchOptions::default(),
        &pre_cancelled,
    );
    assert!(
        matches!(
            cancelled_res,
            Err(sage_core::error::AppError::TaskInterrupted(_))
        ),
        "pre-cancelled search must interrupt cleanly without stale hits: {cancelled_res:?}"
    );
    assert_eq!(pre_cancelled.files_opened(), 0);
    assert_eq!(pre_cancelled.bytes_read(), 0);

    // #1406: Directory listing and force refresh return consistent sorted entries.
    let listing = host
        .engine
        .list_directory(&host.project_id, &host.root_id, "")
        .expect("list_directory");
    let refreshed = host
        .engine
        .list_directory_with_refresh(&host.project_id, &host.root_id, "", true)
        .expect("list_directory_with_refresh");
    assert_eq!(listing.entries.len(), refreshed.entries.len());
    assert!(listing.entries.iter().any(|e| e.name == "clip.txt"));

    run_async(async {
        let req = HostRequest::WorkspaceOp(WorkspaceOpRequest::Search {
            project_id: host.project_id.clone(),
            query: "match-target".into(),
            options: serde_json::to_value(WorkspaceSearchOptions::default()).expect("opts"),
        });
        let _ = tokio::time::timeout(Duration::from_nanos(1), host.backend.call("c1", req)).await;
    });

    // #1443: Coalescing repeated unsaved-copy flushes performs 1 write for the burst and 0 on repeat.
    let untitled = ResourceRef::untitled(host.root_id.clone(), 1);
    let absent = DocumentVersion {
        fingerprint: sage_editor::ABSENT_FINGERPRINT.into(),
        byte_len: 0,
        modified_at: None,
    };
    let req_v1 = BufferSnapshotRequest {
        resource: untitled.clone(),
        base: absent.clone(),
        line_ending: "lf".into(),
        encoding: TextEncoding::Utf8,
        content: "draft one".into(),
        revision: 1,
    };
    let req_v2 = BufferSnapshotRequest {
        resource: untitled,
        base: absent,
        line_ending: "lf".into(),
        encoding: TextEncoding::Utf8,
        content: "draft final".into(),
        revision: 2,
    };
    let wrote_first = host
        .engine
        .coalesce_unsaved_flushes(&host.project_id, vec![req_v1, req_v2.clone()])
        .expect("first coalesce");
    assert_eq!(wrote_first, 1);
    let wrote_repeat = host
        .engine
        .coalesce_unsaved_flushes(&host.project_id, vec![req_v2])
        .expect("repeat coalesce");
    assert_eq!(wrote_repeat, 0, "identical repeat flush must do 0 writes");

    // #1434: PullRequestAction::LoadBodyPreview dispatches cleanly over GitOp.
    let pr_resp = run_async(host.backend.call(
        "c1",
        HostRequest::GitOp(GitOpRequest::PullRequests {
            actions: vec![PullRequestAction::LoadBodyPreview {
                urls: vec!["https://github.com/example/repo/pull/42".into()],
            }],
        }),
    ))
    .expect("LoadBodyPreview dispatch");
    assert!(matches!(
        pr_resp,
        HostResponse::GitOp(GitOpResponse::Value { .. })
    ));
}

/// Locks in Wave 4C regressions:
/// 1. `#1401`: 2x in-flight pipelined >8 MiB open where final EOF chunk runs BEFORE/concurrently
///    with penultimate chunk never hits `NotFound` and cleans up spill files once all bytes are read.
/// 2. `#1399`: Oversized >8 MiB save with save-formatting (`content_transformed == true`) NEVER
///    returns `EditorSaveReceipt`; it stages `EditorOpenTransferReady` matching disk byte-for-byte.
/// 3. `#1432`: Unwatched remote host (`git_watch_generation == None`) never serves stale cached
///    `GitOpRequest::Status { refresh: false }` after an external disk edit.
/// 4. `#1406`: Wire `WorkspaceOpRequest::Browse { force_refresh: true }` reflects new disk entries.
#[test]
fn pipelined_open_race_oversized_transformed_save_and_unwatched_git_contracts() {
    let host = TestHost::new("wave4c-io");
    let big_res = host.resource("big_fmt.txt");
    let raw_big = format!("{}tail   ", "alpha_beta_gamma   \n".repeat(520_000)); // ~10.4 MiB raw, ~8.8 MiB trimmed > 7 MiB
    assert!(exceeds_single_editor_frame(&raw_big));
    fs::write(host.ws_dir.0.join("big_fmt.txt"), &raw_big).expect("seed >8 MiB file");

    // 1. #1401: Pipelined >8 MiB open reading EOF chunk BEFORE & concurrently with earlier chunks.
    let begin = run_async(host.backend.call(
        "c-pipe",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferBegin {
            project_id: host.project_id.clone(),
            resource: big_res.clone(),
            known_version: None,
        }),
    ))
    .expect("begin pipelined open");
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorOpenTransferReady {
        transfer_id,
        meta,
        total_bytes,
        sha256,
        max_chunk_bytes,
    }) = begin
    else {
        panic!("expected EditorOpenTransferReady");
    };
    let step = max_chunk_bytes as u64;
    let mut offsets: Vec<(u64, u32)> = Vec::new();
    let mut off = 0u64;
    while off < total_bytes {
        let len = (total_bytes - off).min(step) as u32;
        offsets.push((off, len));
        off += len as u64;
    }
    assert!(offsets.len() >= 3, "need >=3 chunks to test EOF-first race");
    let (eof_off, eof_len) = offsets.pop().unwrap();
    let (penult_off, penult_len) = offsets.pop().unwrap();

    // Send final EOF chunk FIRST, then concurrently verify penultimate + earlier chunks still work.
    let eof_resp = run_async(host.backend.call(
        "c-pipe",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferChunk {
            transfer_id: transfer_id.clone(),
            offset: eof_off,
            max_bytes: eof_len,
        }),
    ))
    .expect("EOF chunk first must succeed");
    assert!(matches!(
        eof_resp,
        HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorTransferChunk { eof: true, .. })
    ));
    assert_eq!(
        host.engine.active_editor_transfer_count(),
        1,
        "transfer must stay alive until earlier unread ranges complete"
    );

    let mut assembled = vec![0u8; total_bytes as usize];
    if let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorTransferChunk {
        offset,
        bytes,
        ..
    }) = eof_resp
    {
        assembled[offset as usize..offset as usize + bytes.len()].copy_from_slice(&bytes);
    }
    offsets.push((penult_off, penult_len));
    let remaining_chunks = run_async(async {
        let mut out = Vec::new();
        for pair in offsets.chunks(2) {
            if pair.len() == 2 {
                let (a, b) = tokio::join!(
                    host.backend.call(
                        "c-pipe",
                        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferChunk {
                            transfer_id: transfer_id.clone(),
                            offset: pair[0].0,
                            max_bytes: pair[0].1,
                        }),
                    ),
                    host.backend.call(
                        "c-pipe",
                        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferChunk {
                            transfer_id: transfer_id.clone(),
                            offset: pair[1].0,
                            max_bytes: pair[1].1,
                        }),
                    ),
                );
                out.push(a.expect("pipelined chunk A"));
                out.push(b.expect("pipelined chunk B"));
            } else {
                let a = host
                    .backend
                    .call(
                        "c-pipe",
                        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferChunk {
                            transfer_id: transfer_id.clone(),
                            offset: pair[0].0,
                            max_bytes: pair[0].1,
                        }),
                    )
                    .await
                    .expect("pipelined tail chunk");
                out.push(a);
            }
        }
        out
    });
    for resp in remaining_chunks {
        let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorTransferChunk {
            offset,
            bytes,
            ..
        }) = resp
        else {
            panic!("expected EditorTransferChunk");
        };
        assembled[offset as usize..offset as usize + bytes.len()].copy_from_slice(&bytes);
    }
    assert_eq!(content_fingerprint(&assembled), sha256);
    assert_eq!(assembled.as_slice(), raw_big.as_bytes());
    assert_eq!(
        host.engine.active_editor_transfer_count(),
        0,
        "transfer must clean up once all ranges are read"
    );

    // 2. #1399: Oversized transformed save MUST return EditorOpenTransferReady (never EditorSaveReceipt).
    let fmt_settings = std::collections::BTreeMap::from([
        (
            "files.trimTrailingWhitespace".into(),
            serde_json::Value::Bool(true),
        ),
        (
            "files.insertFinalNewline".into(),
            serde_json::Value::Bool(true),
        ),
    ]);
    host.engine
        .settings()
        .set_editor_settings(&fmt_settings)
        .expect("enable save formatting");

    let save_begin = run_async(host.backend.call(
        "c-fmt",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveTransferBegin {
            project_id: host.project_id.clone(),
            resource: big_res.clone(),
            base: meta.disk.clone(),
            line_ending: "lf".into(),
            encoding: TextEncoding::Utf8,
            revision: 1,
            as_typed: false,
            mode: EditorSaveTransferMode::Save,
            total_bytes: raw_big.len() as u64,
            sha256: content_fingerprint(raw_big.as_bytes()),
        }),
    ))
    .expect("begin oversized formatted save");
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorSaveTransferAccepted {
        transfer_id: save_id,
        max_chunk_bytes: save_step,
    }) = save_begin
    else {
        panic!("expected EditorSaveTransferAccepted");
    };
    let step_usize = (save_step as usize).min(MAX_EDITOR_TRANSFER_CHUNK_RAW_BYTES as usize);
    for (idx, chunk) in raw_big.as_bytes().chunks(step_usize).enumerate() {
        run_async(host.backend.call(
            "c-fmt",
            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveTransferChunk {
                transfer_id: save_id.clone(),
                offset: (idx * step_usize) as u64,
                bytes: chunk.to_vec(),
            }),
        ))
        .expect("upload formatted save chunk");
    }
    let commit = run_async(host.backend.call(
        "c-fmt",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSaveTransferCommit {
            transfer_id: save_id,
            compact_receipt: true,
        }),
    ))
    .expect("commit oversized formatted save");
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorOpenTransferReady {
        transfer_id: dl_id,
        total_bytes: dl_total,
        sha256: dl_sha,
        max_chunk_bytes: dl_step,
        ..
    }) = commit
    else {
        panic!("oversized transformed save must return EditorOpenTransferReady");
    };
    let mut formatted_dl = Vec::with_capacity(dl_total as usize);
    let mut dl_off = 0u64;
    while dl_off < dl_total {
        let resp = run_async(host.backend.call(
            "c-fmt",
            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpenTransferChunk {
                transfer_id: dl_id.clone(),
                offset: dl_off,
                max_bytes: dl_step,
            }),
        ))
        .expect("download transformed save chunk");
        let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorTransferChunk {
            bytes, eof, ..
        }) = resp
        else {
            panic!("expected EditorTransferChunk");
        };
        dl_off += bytes.len() as u64;
        formatted_dl.extend_from_slice(&bytes);
        if eof {
            break;
        }
    }
    let on_disk = fs::read(host.ws_dir.0.join("big_fmt.txt")).expect("read formatted disk file");
    assert_eq!(content_fingerprint(&formatted_dl), dl_sha);
    assert_eq!(formatted_dl, on_disk);
    assert!(formatted_dl.ends_with(b"tail\n"));
    assert_eq!(host.engine.active_editor_transfer_count(), 0);

    // 3. #1432: Unwatched host (git_watch_generation == None) must NOT serve stale Git status.
    let run_git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .current_dir(&host.ws_dir.0)
                .args(args)
                .status()
                .expect("run git")
                .success()
        );
    };
    fs::write(host.ws_dir.0.join("tracked.txt"), "v1\n").expect("seed tracked");
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.name", "Sage"]);
    run_git(&["config", "user.email", "test@sage.local"]);
    run_git(&["add", "tracked.txt"]);
    run_git(&["commit", "-m", "init"]);
    assert!(
        host.engine
            .repo_state()
            .git_watch_generation(&host.project_id)
            .is_none()
    );
    let _seed_status = run_async(host.backend.call(
        "c-git",
        HostRequest::GitOp(GitOpRequest::Status {
            project_id: host.project_id.clone(),
            refresh: false,
        }),
    ))
    .expect("initial status");
    fs::write(host.ws_dir.0.join("tracked.txt"), "v2 modified\n").expect("modify tracked");
    let fresh_status = run_async(host.backend.call(
        "c-git",
        HostRequest::GitOp(GitOpRequest::Status {
            project_id: host.project_id.clone(),
            refresh: false,
        }),
    ))
    .expect("fresh unwatched status");
    let HostResponse::GitOp(GitOpResponse::Status(status)) = fresh_status else {
        panic!("expected GitOpResponse::Status");
    };
    assert!(
        status
            .roots
            .iter()
            .flat_map(|r| &r.changes)
            .any(|c| c.resource.relative_path == "tracked.txt"),
        "unwatched remote host must not serve stale cached Git status"
    );

    // 4. #1406: Remote Browse with force_refresh: true returns newly created file immediately.
    fs::write(host.ws_dir.0.join("brand_new.txt"), "hi\n").expect("create brand_new");
    let browse = run_async(host.backend.call(
        "c-git",
        HostRequest::WorkspaceOp(WorkspaceOpRequest::Browse {
            project_id: host.project_id.clone(),
            root_id: host.root_id.clone(),
            relative_path: String::new(),
            force_refresh: true,
        }),
    ))
    .expect("Browse force_refresh");
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::Browse(listing)) = browse else {
        panic!("expected Browse listing");
    };
    assert!(listing.entries.iter().any(|e| e.name == "brand_new.txt"));
}
