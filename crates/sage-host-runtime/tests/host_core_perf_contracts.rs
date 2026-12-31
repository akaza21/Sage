//! Black-box contract tests for Wave 3B `sage-host-runtime` core performance
//! and lifecycle invariants (`#1383`, `#1385`, `#1408`–`#1410`, `#1415`–`#1418`,
//! `#1435`–`#1438`, `#1440`, `#1443`).

use std::fs;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sage_acp_core::Prompt;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, RuntimeEpoch, SafeText, SageChatId, SageProjectId,
};
use sage_acp_protocol::intent::{BindingId, ExternalId, NormalizedPayload};
use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::{
    AcpChatPage, ActivateSessionCommand, AdapterInboundBatchCommand, AdapterInboundEvent,
    AdapterStoreOwner, CompleteActivationCommand, EncodedItemPayload, ItemIngressCommand,
    PrepareTurnCommand, PrepareTurnStore as _, StartSessionCommand, TurnMutationCommand,
    activate_session, apply_adapter_inbound_batch, begin_send, complete_activation, hex_digest,
    start_session,
};
use sage_core::limits::REMOTE_STAGE_CHUNK_BYTES;
use sage_core::perf_trace::TraceStage;
use sage_core::time::now_millis;
use sage_domain::project::BootstrapSnapshot;
use sage_host_protocol::json_patch::JsonPatch;
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, HostRpcError, MAX_REMOTE_WRITE_BATCH_BYTES, RemoteChatPage,
    TerminalOpRequest, TerminalOpResponse,
};
use sage_host_runtime::{
    HostBackend, HostRunMode, InProcessHostBackend, LocalHostEngine, TerminalStreamEvent,
    advertised_host_capabilities,
};
use sage_test_support::temp_dir::TestTempDir;

fn open_engine(profile: &TestTempDir, mode: HostRunMode) -> Arc<LocalHostEngine> {
    Arc::new(LocalHostEngine::open_in(profile.path().to_path_buf(), mode).expect("open engine"))
}

fn call(
    engine: &Arc<LocalHostEngine>,
    client: &str,
    req: HostRequest,
) -> Result<HostResponse, HostRpcError> {
    let eng = Arc::clone(engine);
    let cid = client.to_owned();
    engine
        .tokio_handle()
        .block_on(async move { eng.dispatch(&cid, req).await })
}

fn apply_read_changes(prev: &mut serde_json::Value, resp: HostResponse) -> (u64, usize) {
    let HostResponse::ChangedSince(changed) = resp else {
        panic!("expected ChangedSince");
    };
    let wire_bytes = serde_json::to_vec(&changed)
        .expect("encode ChangedRead")
        .len();
    changed.changes.apply(prev).expect("apply json patch");
    (changed.version, wire_bytes)
}

fn bootstrap_json(snap: &BootstrapSnapshot) -> serde_json::Value {
    serde_json::to_value(snap).expect("encode BootstrapSnapshot")
}

fn decode_bootstrap(val: &serde_json::Value) -> BootstrapSnapshot {
    let HostResponse::Bootstrap(snap) =
        serde_json::from_value(val.clone()).expect("decode HostResponse::Bootstrap")
    else {
        panic!("expected Bootstrap");
    };
    *snap
}

fn decode_chat_page(val: &serde_json::Value) -> AcpChatPage {
    let HostResponse::ChatPage(RemoteChatPage { page_json, .. }) =
        serde_json::from_value(val.clone()).expect("decode HostResponse::ChatPage")
    else {
        panic!("expected ChatPage");
    };
    serde_json::from_value(page_json).expect("decode AcpChatPage")
}

fn text_item_event(
    owner: &RuntimeOwner,
    turn_id: &sage_acp_protocol::contract::SageTurnId,
    ext_id: &str,
    body: &str,
    lifecycle: ItemLifecycle,
    ts: i64,
) -> AdapterInboundEvent {
    let payload = NormalizedPayload::Text {
        text: SafeText::new("text", body).unwrap(),
        phase: None,
    };
    let encoded = EncodedItemPayload::encode(&payload).unwrap();
    let payload_digest = hex_digest(serde_json::to_string(&payload).unwrap().as_bytes());
    AdapterInboundEvent::Item(ItemIngressCommand {
        owner: owner.clone(),
        turn_id: turn_id.clone(),
        external_item_id: ExternalId::new("item", ext_id).unwrap(),
        activity_id: None,
        payload,
        payload_digest,
        lifecycle,
        tool_state: None,
        now_millis: ts,
        encoded_payload: Some(encoded),
    })
}

fn seed_streaming_chat(
    engine: &LocalHostEngine,
    project_id: &str,
    chat_id: &str,
) -> AdapterStoreOwner {
    let pid = SageProjectId::parse(project_id).unwrap();
    let cid = SageChatId::parse(chat_id).unwrap();
    let now = now_millis();
    let binding_digest = "42".repeat(32);
    let ext_session = ExternalId::new("session", "ext-stream").unwrap();
    let rev = engine
        .load_chat_page(project_id, chat_id)
        .unwrap()
        .projection_revision;
    let owner = {
        let mut conn = engine.database().write_connection().unwrap();
        let started = start_session(
            &mut conn,
            StartSessionCommand {
                project_id: pid.clone(),
                chat_id: cid.clone(),
                expected_projection_revision: rev,
                client_intent_id: ClientIntentId::new(),
                binding_id: BindingId::new("bindingId", "test-harness").unwrap(),
                binding_digest: binding_digest.clone(),
                harness_version: None,
                model_id: None,
                now_millis: now,
            },
        )
        .unwrap();
        let owner = RuntimeOwner {
            project_id: pid,
            chat_id: cid,
            session_id: started.session_id,
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        };
        activate_session(
            &mut conn,
            ActivateSessionCommand {
                owner: owner.clone(),
                expected_projection_revision: started.projection_revision,
                client_intent_id: ClientIntentId::new(),
                artifact_digest: "43".repeat(32),
                now_millis: now + 1,
            },
        )
        .unwrap();
        complete_activation(
            &mut conn,
            CompleteActivationCommand {
                owner: owner.clone(),
                binding_digest: binding_digest.clone(),
                artifact_digest: "43".repeat(32),
                external_session_id: ext_session.clone(),
                capabilities_json: serde_json::to_string(
                    &sage_acp_core::test_support::default_capabilities(),
                )
                .unwrap(),
                now_millis: now + 2,
            },
        )
        .unwrap();
        owner
    };

    // Seed 2 completed (settled) turns first.
    for idx in 0..2_i64 {
        let page = engine.load_chat_page(project_id, chat_id).unwrap();
        let prepared = engine
            .database()
            .acp_prepare_turn(PrepareTurnCommand {
                owner: owner.clone(),
                project_generation: ProjectGeneration::ZERO,
                expected_projection_revision: page.projection_revision,
                client_intent_id: ClientIntentId::new(),
                prompt: Prompt::new("prompt", format!("settled prompt {idx}")).unwrap(),
                now_millis: now + 10 + idx * 10,
            })
            .unwrap();
        let mut conn = engine.database().write_connection().unwrap();
        begin_send(
            &mut conn,
            TurnMutationCommand {
                owner: owner.clone(),
                turn_id: prepared.turn_id.clone(),
                expected_revision: prepared.turn_revision,
                now_millis: now + 10 + idx * 10,
            },
        )
        .unwrap();
        let store_owner = AdapterStoreOwner {
            owner: owner.clone(),
            turn_id: prepared.turn_id.clone(),
            binding_digest: binding_digest.clone(),
            external_session_id: ext_session.clone(),
        };
        let events = vec![
            AdapterInboundEvent::Turn {
                state: TurnState::Running,
                native_turn_id: None,
                now_millis: now + 11 + idx * 10,
            },
            text_item_event(
                &owner,
                &prepared.turn_id,
                &format!("item-settled-{idx}"),
                &format!("settled reply body {idx} {}", "x".repeat(512)),
                ItemLifecycle::Completed,
                now + 12 + idx * 10,
            ),
            AdapterInboundEvent::Turn {
                state: TurnState::Completed,
                native_turn_id: None,
                now_millis: now + 15 + idx * 10,
            },
        ];
        let batch = AdapterInboundBatchCommand::new(store_owner, 512, 512, events).unwrap();
        apply_adapter_inbound_batch(&mut conn, batch).unwrap();
    }

    // Start a 3rd live streaming turn.
    let page = engine.load_chat_page(project_id, chat_id).unwrap();
    let live = engine
        .database()
        .acp_prepare_turn(PrepareTurnCommand {
            owner: owner.clone(),
            project_generation: ProjectGeneration::ZERO,
            expected_projection_revision: page.projection_revision,
            client_intent_id: ClientIntentId::new(),
            prompt: Prompt::new("prompt", "live prompt").unwrap(),
            now_millis: now + 40,
        })
        .unwrap();
    let live_owner = AdapterStoreOwner {
        owner: owner.clone(),
        turn_id: live.turn_id.clone(),
        binding_digest,
        external_session_id: ext_session,
    };
    let events = vec![
        AdapterInboundEvent::Turn {
            state: TurnState::Running,
            native_turn_id: None,
            now_millis: now + 41,
        },
        text_item_event(
            &owner,
            &live.turn_id,
            "item-live",
            "chunk-0 ",
            ItemLifecycle::Streaming,
            now + 42,
        ),
    ];
    let batch = AdapterInboundBatchCommand::new(live_owner.clone(), 512, 512, events).unwrap();
    let mut conn = engine.database().write_connection().unwrap();
    begin_send(
        &mut conn,
        TurnMutationCommand {
            owner,
            turn_id: live.turn_id,
            expected_revision: live.turn_revision,
            now_millis: now + 40,
        },
    )
    .unwrap();
    apply_adapter_inbound_batch(&mut conn, batch).unwrap();
    live_owner
}

/// Contracts:
/// 1. `#1408`: Unchanged remote `Bootstrap` hits the validity fast-path (0 rebuilds, <150 B),
///    and every mutator (chat ops, project switch, access cap, catalog bump, deleted worktree)
///    invalidates cleanly to match fresh `bootstrap()`.
/// 2. `#1409`: `KeptReads` enforces per-client/global byte caps and client isolation/disconnect cleanup.
/// 3. `#1410`: Streaming `ReadChanges(LoadChatPage)` reuses settled turns & turn JSON with exact
///    equality to full loads and drops hidden chat predecessors on `SetShownChats`.
#[test]
fn bootstrap_fast_path_kept_reads_caps_and_streaming_chat_reuse_contract() {
    let profile = TestTempDir::new("hr-core-boot-profile");
    let ws_a = TestTempDir::new("hr-core-boot-a");
    let ws_b = TestTempDir::new("hr-core-boot-b");
    let engine = open_engine(&profile, HostRunMode::InProcess);
    let snap_a = engine.create_project(ws_a.path()).unwrap();
    let pid_a = snap_a.project.unwrap().id;
    let snap_b = engine.create_project(ws_b.path()).unwrap();
    let pid_b = snap_b.project.unwrap().id;
    engine.switch_project(&pid_a).unwrap();

    let expected_initial = engine.bootstrap().unwrap();

    // Cold Bootstrap read_changes -> 1 full build.
    let mut state = serde_json::Value::Null;
    let first = call(
        &engine,
        "c1",
        HostRequest::ReadChanges {
            read: Box::new(HostRequest::Bootstrap),
            since: None,
        },
    )
    .unwrap();
    let (mut ver, _) = apply_read_changes(&mut state, first);
    assert_eq!(engine.bootstrap_full_build_count(), 1);
    assert_eq!(
        bootstrap_json(&decode_bootstrap(&state)),
        bootstrap_json(&expected_initial)
    );

    // 25 warm unchanged reads -> 0 additional full builds, <150 B empty patches.
    for _ in 0..25 {
        let resp = call(
            &engine,
            "c1",
            HostRequest::ReadChanges {
                read: Box::new(HostRequest::Bootstrap),
                since: Some(ver),
            },
        )
        .unwrap();
        let HostResponse::ChangedSince(ref changed) = resp else {
            panic!("expected ChangedSince");
        };
        assert_eq!(changed.changes, JsonPatch::empty());
        let (next_ver, bytes) = apply_read_changes(&mut state, resp);
        assert_eq!(next_ver, ver);
        assert!(bytes < 150, "unchanged Bootstrap reply was {bytes} B");
        ver = next_ver;
    }
    assert_eq!(engine.bootstrap_full_build_count(), 1);
    assert_eq!(engine.bootstrap_fast_path_hits(), 25);

    // Every mutator invalidates and reconstructs a snapshot strictly equal to fresh `bootstrap()`.
    let chat_id = engine.create_chat(&pid_a).unwrap();
    type MutatorEntry<'a> = (&'a str, Box<dyn FnOnce()>);
    let mutators: Vec<MutatorEntry<'_>> = vec![
        ("create_chat", Box::new(|| {})),
        (
            "rename_chat",
            Box::new({
                let (e, p, c) = (Arc::clone(&engine), pid_a.clone(), chat_id.clone());
                move || e.rename_chat(&p, &c, "Renamed").unwrap()
            }),
        ),
        (
            "pin_chat",
            Box::new({
                let (e, p, c) = (Arc::clone(&engine), pid_a.clone(), chat_id.clone());
                move || e.toggle_pin_chat(&p, &c).unwrap()
            }),
        ),
        (
            "archive_chat",
            Box::new({
                let (e, p, c) = (Arc::clone(&engine), pid_a.clone(), chat_id.clone());
                move || {
                    e.archive_chat(&p, &c).unwrap();
                }
            }),
        ),
        (
            "restore_chat",
            Box::new({
                let (e, p, c) = (Arc::clone(&engine), pid_a.clone(), chat_id.clone());
                move || e.restore_chat(&p, &c).unwrap()
            }),
        ),
        (
            "switch_project",
            Box::new({
                let (e, p) = (Arc::clone(&engine), pid_b.clone());
                move || {
                    call(
                        &e,
                        "c1",
                        HostRequest::SwitchProject {
                            target_project_id: p,
                        },
                    )
                    .unwrap();
                }
            }),
        ),
        (
            "set_max_access_mode",
            Box::new({
                let e = Arc::clone(&engine);
                move || {
                    call(
                        &e,
                        "c1",
                        HostRequest::SetMaxAccessMode {
                            max_access_mode: Some(SessionAccessMode::ReadOnly),
                        },
                    )
                    .unwrap();
                }
            }),
        ),
        (
            "catalog_revision",
            Box::new({
                let e = Arc::clone(&engine);
                move || {
                    e.harnesses().bump_revision();
                }
            }),
        ),
    ];
    for (label, mutate) in mutators {
        let before_builds = engine.bootstrap_full_build_count();
        mutate();
        let resp = call(
            &engine,
            "c1",
            HostRequest::ReadChanges {
                read: Box::new(HostRequest::Bootstrap),
                since: Some(ver),
            },
        )
        .unwrap();
        let (next_ver, _) = apply_read_changes(&mut state, resp);
        ver = next_ver;
        assert_eq!(
            engine.bootstrap_full_build_count(),
            before_builds + 1,
            "mutator {label} must invalidate fast path"
        );
        let fresh_resp = call(&engine, "c1", HostRequest::Bootstrap).unwrap();
        let HostResponse::Bootstrap(fresh_snap) = fresh_resp else {
            panic!("expected Bootstrap");
        };
        assert_eq!(
            bootstrap_json(&decode_bootstrap(&state)),
            bootstrap_json(&fresh_snap),
            "reconstructed Bootstrap mismatch after {label}"
        );
    }

    // Deleted-worktree presence fails closed (forces authoritative rebuild even when unchanged).
    engine.settings().remember_deleted_worktree(&pid_b).unwrap();
    let builds_before_wt = engine.bootstrap_full_build_count();
    let resp = call(
        &engine,
        "c1",
        HostRequest::ReadChanges {
            read: Box::new(HostRequest::Bootstrap),
            since: Some(ver),
        },
    )
    .unwrap();
    let (next_ver, _) = apply_read_changes(&mut state, resp);
    ver = next_ver;
    let resp2 = call(
        &engine,
        "c1",
        HostRequest::ReadChanges {
            read: Box::new(HostRequest::Bootstrap),
            since: Some(ver),
        },
    )
    .unwrap();
    let _ = apply_read_changes(&mut state, resp2);
    assert_eq!(engine.bootstrap_full_build_count(), builds_before_wt + 2);
    engine.settings().forget_deleted_worktree(&pid_b).unwrap();

    // `#1410`: Streaming remote chat page reuses settled turns & turn JSON across delta chunks.
    let live_owner = seed_streaming_chat(&engine, &pid_a, &chat_id);
    let mut page_val = serde_json::Value::Null;
    let initial_page = call(
        &engine,
        "c1",
        HostRequest::ReadChanges {
            read: Box::new(HostRequest::LoadChatPage {
                project_id: pid_a.clone(),
                chat_id: chat_id.clone(),
                cursor: None,
            }),
            since: None,
        },
    )
    .unwrap();
    let (mut page_ver, _) = apply_read_changes(&mut page_val, initial_page);
    let mut live_body = String::from("chunk-0 ");
    for chunk_idx in 1..=12_i64 {
        live_body.push_str(&format!("chunk-{chunk_idx} "));
        {
            let events = vec![text_item_event(
                &live_owner.owner,
                &live_owner.turn_id,
                "item-live",
                &live_body,
                ItemLifecycle::Streaming,
                now_millis() + chunk_idx,
            )];
            let batch =
                AdapterInboundBatchCommand::new(live_owner.clone(), 512, 512, events).unwrap();
            let mut conn = engine.database().write_connection().unwrap();
            apply_adapter_inbound_batch(&mut conn, batch).unwrap();
        }
        let resp = call(
            &engine,
            "c1",
            HostRequest::ReadChanges {
                read: Box::new(HostRequest::LoadChatPage {
                    project_id: pid_a.clone(),
                    chat_id: chat_id.clone(),
                    cursor: None,
                }),
                since: Some(page_ver),
            },
        )
        .unwrap();
        let (next_ver, _) = apply_read_changes(&mut page_val, resp);
        page_ver = next_ver;
    }
    let (reused_turns, reused_json, _reused_live) = engine.chat_refresh_reuse_counts();
    assert!(
        reused_turns >= 24,
        "expected >=24 reused terminal turns, got {reused_turns}"
    );
    assert!(
        reused_json >= 24,
        "expected >=24 reused settled turn JSONs, got {reused_json}"
    );
    assert_eq!(
        decode_chat_page(&page_val),
        engine.load_chat_page(&pid_a, &chat_id).unwrap()
    );

    // `#1410`: SetShownChats hiding the chat immediately drops its cached predecessor.
    call(
        &engine,
        "c1",
        HostRequest::SetShownChats {
            chat_ids: vec!["other-chat".into()],
        },
    )
    .unwrap();
    let stats_after_hide = engine.kept_reads_stats();
    assert!(stats_after_hide.entry_count <= 1);

    // `#1409`: Byte caps bound multi-client KeptReads and disconnect reclaims client bytes.
    engine.set_kept_reads_byte_caps(4 * 1024, 6 * 1024);
    for client in ["c1", "c2"] {
        let _ = call(
            &engine,
            client,
            HostRequest::ReadChanges {
                read: Box::new(HostRequest::Bootstrap),
                since: None,
            },
        )
        .unwrap();
    }
    assert!(engine.kept_reads_stats().total_bytes <= 6 * 1024);
    engine.disconnect_client("c1");
    engine.disconnect_client("c2");
    assert_eq!(engine.kept_reads_stats().total_bytes, 0);
    assert_eq!(engine.kept_reads_stats().entry_count, 0);
    engine.shutdown_blocking();
}

/// Contracts:
/// 1. `#1383`: All v3 `HostCapabilities` are advertised; `dispatch_traced` emits `None` when
///    untraced and redacted `HostWorker` + `SqliteRead` spans when `action_id` is supplied.
/// 2. `#1415`: `HostStatus` bursts cache self-RSS within TTL while keeping `active_ptys` live.
/// 3. `#1440`: Concurrent + rapid `ListDevPorts` RPCs coalesce to 1 probe within TTL and detect
///    new listeners after invalidation.
#[test]
fn trace_capabilities_self_memory_and_dev_port_coalescing_contract() {
    let caps = advertised_host_capabilities(true);
    assert!(caps.action_trace);
    assert!(caps.chat_artifact_search);
    assert!(caps.targeted_thread_queries);
    assert!(caps.compact_editor_save);
    assert!(caps.editor_range_save);
    assert!(caps.chunked_editor_transfer);
    assert!(caps.conditional_editor_open);
    assert!(caps.prompt_attachment_batch);
    assert!(caps.terminal_write_batch);
    assert!(caps.pull_request_body_preview);

    let profile = TestTempDir::new("hr-core-trace-profile");
    let engine = open_engine(&profile, HostRunMode::InProcess);

    // Untraced dispatch returns None spans.
    let (res, spans) =
        engine
            .tokio_handle()
            .block_on(engine.dispatch_traced("c1", HostRequest::Bootstrap, None));
    assert!(res.is_ok());
    assert!(spans.is_none());

    // Traced dispatch records SqliteRead + HostWorker spans with positive logical bytes.
    let (res, spans) = engine.tokio_handle().block_on(engine.dispatch_traced(
        "c1",
        HostRequest::Bootstrap,
        Some(99),
    ));
    assert!(res.is_ok());
    let spans = spans.expect("expected wire spans");
    assert!(spans.iter().any(|s| s.stage == TraceStage::SqliteRead));
    let worker = spans
        .iter()
        .find(|s| s.stage == TraceStage::HostWorker)
        .expect("HostWorker span");
    assert!(worker.logical_bytes > 0);

    // `#1415`: 50 rapid HostStatus calls refresh memory sampler once while active_ptys stays live.
    engine.set_self_memory_ttl(Duration::from_secs(30));
    let first_status = engine.status_snapshot(1);
    assert_eq!(engine.self_memory_refresh_count(), 1);
    assert_eq!(first_status.memory_sample_age_ms, Some(0));
    assert_eq!(first_status.active_ptys, 0);
    for _ in 0..49 {
        let s = engine.status_snapshot(2);
        assert_eq!(s.connected_clients, 2);
        assert!(s.memory_sample_age_ms.is_some());
    }
    assert_eq!(engine.self_memory_refresh_count(), 1);

    // Open a PTY -> live active_ptys jumps to 1 immediately without invalidating memory cache.
    let HostResponse::TerminalOp(TerminalOpResponse::Opened { handle, .. }) = call(
        &engine,
        "c1",
        HostRequest::TerminalOp(TerminalOpRequest::Open {
            project_id: String::new(),
            cwd: None,
            cols: 80,
            rows: 24,
            initial_command: None,
        }),
    )
    .unwrap() else {
        panic!("expected Opened");
    };
    assert_eq!(engine.status_snapshot(1).active_ptys, 1);
    assert_eq!(engine.self_memory_refresh_count(), 1);
    call(
        &engine,
        "c1",
        HostRequest::TerminalOp(TerminalOpRequest::Close { handle }),
    )
    .unwrap();
    assert_eq!(engine.status_snapshot(1).active_ptys, 0);

    // `#1440`: 10 concurrent + sequential ListDevPorts calls execute exactly 1 probe within TTL.
    engine.set_dev_ports_cache_ttl(Duration::from_secs(30));
    let results = engine.tokio_handle().block_on(async {
        let mut futs = Vec::new();
        for _ in 0..10 {
            let eng = Arc::clone(&engine);
            futs.push(tokio::spawn(async move {
                eng.dispatch("c1", HostRequest::ListDevPorts).await.unwrap()
            }));
        }
        let mut out = Vec::new();
        for f in futs {
            out.push(f.await.unwrap());
        }
        out
    });
    assert_eq!(results.len(), 10);
    assert_eq!(engine.dev_ports_probe_count(), 1);

    // Invalidating cache detects a freshly bound loopback listener.
    let listener = [7777_u16, 8787, 9001, 4321, 6006]
        .into_iter()
        .find_map(|p| TcpListener::bind(("127.0.0.1", p)).ok().map(|l| (p, l)));
    engine.invalidate_dev_ports_cache();
    let HostResponse::DevPorts(ports) = call(&engine, "c1", HostRequest::ListDevPorts).unwrap()
    else {
        panic!("expected DevPorts");
    };
    assert_eq!(engine.dev_ports_probe_count(), 2);
    if let Some((bound_port, _guard)) = listener {
        assert!(ports.iter().any(|p| p.port == bound_port));
    }
    engine.shutdown_blocking();
}

/// Contracts:
/// 1. `#1416`: 512 KiB out-of-order + duplicate chunks assemble cleanly, cross-client access is
///    refused with `PermissionDenied`, and `disconnect_client` removes pending/ready uploads.
/// 2. `#1417`: `WriteBatch` accepts up to 64 KiB, deduplicates replayed `seq`, rejects oversized
///    batches, and decoupled coalesced `Resize` completes cleanly across isolated handles.
/// 3. `#1438` & `#1418`: Exited remote shell releases its `TerminalSessionPort` session and
///    clears replay ring bytes immediately.
#[test]
fn staged_uploads_ownership_and_remote_terminal_batch_resize_exit_contract() {
    let profile = TestTempDir::new("hr-core-upload-term-profile");
    let ws = TestTempDir::new("hr-core-upload-term-ws");
    let engine = open_engine(&profile, HostRunMode::InProcess);
    let backend = InProcessHostBackend::new(Arc::clone(&engine));
    let pid = engine
        .create_project(ws.path())
        .unwrap()
        .project
        .unwrap()
        .id;
    let cid = engine.create_chat(&pid).unwrap();

    // `#1416`: Out-of-order 512 KiB chunks + duplicate chunk 1 assemble byte-identically.
    let chunk0 = vec![0xAB_u8; REMOTE_STAGE_CHUNK_BYTES];
    let chunk1 = vec![0xCD_u8; 4096];
    let r1 = call(
        &engine,
        "client-a",
        HostRequest::StagePromptAttachment {
            upload_id: "batch-up".into(),
            chunk_index: 1,
            total_chunks: 2,
            media_type: "image/png".into(),
            data: chunk1.clone(),
        },
    )
    .unwrap();
    assert!(matches!(
        r1,
        HostResponse::AttachmentStaged {
            complete: false,
            ..
        }
    ));
    let r1_dup = call(
        &engine,
        "client-a",
        HostRequest::StagePromptAttachment {
            upload_id: "batch-up".into(),
            chunk_index: 1,
            total_chunks: 2,
            media_type: "image/png".into(),
            data: chunk1.clone(),
        },
    )
    .unwrap();
    assert!(matches!(
        r1_dup,
        HostResponse::AttachmentStaged {
            complete: false,
            ..
        }
    ));
    // Cross-client staging onto client-a's pending upload is refused.
    let stolen_pending = call(
        &engine,
        "client-b",
        HostRequest::StagePromptAttachment {
            upload_id: "batch-up".into(),
            chunk_index: 0,
            total_chunks: 2,
            media_type: "image/png".into(),
            data: chunk0.clone(),
        },
    );
    assert!(matches!(
        stolen_pending,
        Err(HostRpcError::PermissionDenied { .. })
    ));
    let r0 = call(
        &engine,
        "client-a",
        HostRequest::StagePromptAttachment {
            upload_id: "batch-up".into(),
            chunk_index: 0,
            total_chunks: 2,
            media_type: "image/png".into(),
            data: chunk0.clone(),
        },
    )
    .unwrap();
    assert!(matches!(
        r0,
        HostResponse::AttachmentStaged { complete: true, .. }
    ));
    let staged_path = engine
        .database()
        .image_artifact_root()
        .unwrap()
        .join("batch-up.png");
    let persisted = fs::read(&staged_path).unwrap();
    assert_eq!(persisted.len(), chunk0.len() + chunk1.len());
    assert_eq!(&persisted[..chunk0.len()], chunk0.as_slice());
    assert_eq!(&persisted[chunk0.len()..], chunk1.as_slice());

    // Cross-client SteerTurn using client-a's staged upload is refused.
    let stolen_steer = call(
        &engine,
        "client-b",
        HostRequest::SteerTurn {
            project_id: pid.clone(),
            chat_id: cid.clone(),
            session_id: String::new(),
            turn_id: String::new(),
            binding_id: String::new(),
            queue_id: 1,
            prompt_text: "steal".into(),
            staged_attachment_ids: vec!["batch-up".into()],
            plans_under: None,
        },
    );
    assert!(matches!(
        stolen_steer,
        Err(HostRpcError::PermissionDenied { .. })
    ));

    // Disconnecting client-a purges both ready and pending staged uploads & temp file.
    engine.disconnect_client("client-a");
    assert!(!staged_path.exists());
    assert_eq!(engine.staged_upload_counts(), (0, 0));

    // `#1417`, `#1418`, `#1438`: WriteBatch, coalesced Resize, and exited shell cleanup.
    let (TerminalOpResponse::Opened { handle, .. }, mut rx, _guard) = engine
        .tokio_handle()
        .block_on(engine.open_remote_terminal_with_rx(pid.clone(), None, 80, 24, None, None))
        .unwrap()
    else {
        panic!("expected Opened");
    };

    let oversized = call(
        &engine,
        "c1",
        HostRequest::TerminalOp(TerminalOpRequest::WriteBatch {
            handle,
            seq: 1,
            data: vec![b'a'; MAX_REMOTE_WRITE_BATCH_BYTES + 1],
        }),
    );
    assert!(matches!(
        oversized,
        Err(HostRpcError::InvalidRequest { .. })
    ));

    engine.tokio_handle().block_on(async {
        let write_req = backend.call(
            "c1",
            HostRequest::TerminalOp(TerminalOpRequest::WriteBatch {
                handle,
                seq: 1,
                data: b"echo SAGE_BATCH_MARKER_42\n".to_vec(),
            }),
        );
        let resize_a = backend.call(
            "c1",
            HostRequest::TerminalOp(TerminalOpRequest::Resize {
                handle,
                cols: 100,
                rows: 30,
            }),
        );
        let resize_b = backend.call(
            "c1",
            HostRequest::TerminalOp(TerminalOpRequest::Resize {
                handle,
                cols: 120,
                rows: 40,
            }),
        );
        let (w, ra, rb) = tokio::join!(write_req, resize_a, resize_b);
        w.expect("WriteBatch");
        ra.expect("Resize A");
        rb.expect("Resize B");
        backend
            .call(
                "c1",
                HostRequest::TerminalOp(TerminalOpRequest::WriteBatch {
                    handle,
                    seq: 1,
                    data: b"echo SHOULD_NOT_REPEAT\n".to_vec(),
                }),
            )
            .await
            .expect("replayed seq ack");
        backend
            .call(
                "c1",
                HostRequest::TerminalOp(TerminalOpRequest::WriteBatch {
                    handle,
                    seq: 2,
                    data: b"exit 0\n".to_vec(),
                }),
            )
            .await
            .expect("exit write");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_marker = false;
        let mut saw_ended = false;
        let mut captured = String::new();
        while Instant::now() < deadline && !saw_ended {
            match tokio::time::timeout(Duration::from_millis(250), rx.recv()).await {
                Ok(Ok(TerminalStreamEvent::Data { chunk, .. })) => {
                    captured.push_str(&String::from_utf8_lossy(&chunk));
                    if captured.contains("SAGE_BATCH_MARKER_42") {
                        saw_marker = true;
                    }
                }
                Ok(Ok(TerminalStreamEvent::Ended)) => {
                    saw_ended = true;
                }
                _ => {}
            }
        }
        assert!(saw_marker, "expected marker in output: {captured:?}");
        assert!(!captured.contains("SHOULD_NOT_REPEAT"));
        assert!(saw_ended, "expected remote shell exit event");
    });

    let settle_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < settle_deadline
        && (engine.active_pty_count() > 0 || engine.remote_terminal_replay_bytes() > 0)
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(engine.active_pty_count(), 0, "exited remote shell leaked");
    assert_eq!(engine.remote_terminal_replay_bytes(), 0);
    assert_eq!(engine.acp_resource_stats().active_terminal_sessions, 0);
    engine.shutdown_blocking();
}

/// Contracts:
/// 1. `#1435`: In-process open defers optional startup cleanup until `run_deferred_startup_maintenance`.
/// 2. `#1385` & `#1443`: `host_resource_stats` reflects attached ACP/terminal state and
///    `shutdown_blocking_within` drains ACP + truncates workbench WAL cleanly for reopen.
#[test]
fn deferred_startup_resource_stats_and_bounded_shutdown_contract() {
    let profile = TestTempDir::new("hr-core-lifecycle-profile");
    let ws = TestTempDir::new("hr-core-lifecycle-ws");
    let engine = open_engine(&profile, HostRunMode::InProcess);
    assert!(!engine.deferred_startup_maintenance_completed());
    engine.run_deferred_startup_maintenance();
    assert!(engine.deferred_startup_maintenance_completed());
    engine.run_deferred_startup_maintenance();

    let _ = engine.create_project(ws.path()).unwrap();
    let stats = engine.host_resource_stats();
    assert_eq!(stats.acp.active_terminal_sessions, 0);
    assert_eq!(stats.remote_terminal_streams, 0);

    let report = engine.shutdown_blocking_within(Duration::from_secs(5));
    assert!(!report.timed_out);
    assert!(report.acp.is_some());
    assert!(report.workbench.is_some());
    let wb = report.workbench.unwrap();
    assert!(wb.settings.readers_drained);
    assert!(!wb.settings.wal_busy);
    assert!(wb.database.readers_drained);
    assert!(!wb.database.main_wal_busy);
    assert!(!wb.database.chat_search_wal_busy);
    assert!(!wb.database.provider_usage_wal_busy);
    assert!(!wb.database.artifacts_wal_busy);

    let reopened = open_engine(&profile, HostRunMode::InProcess);
    assert_eq!(reopened.bootstrap().unwrap().projects.len(), 1);
    reopened.shutdown_blocking();
}
