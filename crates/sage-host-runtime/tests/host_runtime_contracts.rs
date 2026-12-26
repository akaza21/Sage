use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    BoundedVec, ClientIntentId, RequiredText, SafeText, SageChatId, SageProjectId,
    SageServerRequestId,
};
use sage_acp_protocol::intent::{
    AlwaysAllowScopes, ExternalId, NormalizedPayload, ToolCategory, user_input::UserInputRequest,
};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_protocol::permissions::{PermissionIntent, PermissionJournal as _};
use sage_acp_service::test_support::runtime::{prepare_turn, seat_ready_session};
use sage_acp_store::{
    AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, PermissionDecisionJournal,
    PrepareTurnStore as _, RequestStateCommand, apply_adapter_inbound_batch, apply_request_state,
    hex_digest,
};
use sage_core::time::now_millis;
use sage_domain::editor::{BufferRebaseRequest, DocumentVersion, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::id::{HostId, RemoteServerKind};
use sage_host_protocol::rpc::{
    GitOpRequest, GitOpResponse, HostRequest, HostResponse, HostRpcError, TerminalOpRequest,
    TerminalOpResponse, WirePermissionDecision, WorkspaceOpRequest, WorkspaceOpResponse,
    WorkspacePathClass,
};
use sage_host_runtime::{
    HostBackend, HostRunMode, InProcessHostBackend, LocalHostEngine, TerminalStreamEvent,
};
use tokio::runtime::Builder;
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sage-hr-contracts-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const TINY_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";

fn permission_payload_json() -> String {
    serde_json::to_string(&NormalizedPayload::PermissionRequest {
        category: ToolCategory::Execute,
        summary: SafeText::new("summary", "Run test").unwrap(),
        offered_option_kinds: None,
        always_allow_scopes: AlwaysAllowScopes::default(),
        accepts_deny_reason: false,
        reason: None,
        user_input: Some(Box::new(UserInputRequest {
            questions: BoundedVec::default(),
            auto_resolution_ms: Some(60_000),
            url: None,
        })),
        is_plan_approval: false,
    })
    .unwrap()
}

fn seed_session_turn_and_request(
    engine: &LocalHostEngine,
    project_id: &str,
    chat_id: &str,
) -> (
    sage_acp_protocol::scheduler::RuntimeOwner,
    ClientIntentId,
    sage_acp_protocol::contract::SageTurnId,
    SageServerRequestId,
    PermissionIntent,
) {
    let pid = SageProjectId::parse(project_id).unwrap();
    let cid = SageChatId::parse(chat_id).unwrap();
    let owner = engine.tokio_handle().block_on(seat_ready_session(
        engine.acp(),
        pid.clone(),
        cid.clone(),
        "test",
    ));
    let page = engine
        .load_chat_page(project_id, chat_id)
        .expect("chat page");
    let binding_digest = "31".repeat(32);
    let external_session_id = ExternalId::new("session", "test-external").unwrap();
    let mut cmd = prepare_turn(&owner);
    cmd.expected_projection_revision = page.projection_revision;
    let intent_id = cmd.client_intent_id.clone();
    let prepared = engine
        .database()
        .acp_prepare_turn(cmd)
        .expect("prepare turn");
    let turn_id = prepared.turn_id.clone();
    let request_id = SageServerRequestId::new();
    let ext_req = ExternalId::new("extReq", request_id.as_str()).unwrap();
    let norm_json = permission_payload_json();
    let norm_digest = hex_digest(norm_json.as_bytes());
    let now = now_millis();
    let store_owner = AdapterStoreOwner {
        project_id: pid.clone(),
        chat_id: cid.clone(),
        session_id: owner.session_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        turn_id: turn_id.clone(),
        binding_digest: binding_digest.clone(),
        external_session_id,
    };
    let perm_intent = PermissionIntent {
        request_id: request_id.clone(),
        project_id: pid.clone(),
        chat_id: cid.clone(),
        session_id: owner.session_id.clone(),
        turn_id: turn_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        binding_digest,
        external_request_id: ext_req,
        kind: RequiredText::new("kind", "permission").unwrap(),
        payload_digest: norm_digest.clone(),
        normalized_payload_digest: norm_digest,
        normalized_payload_json: norm_json,
    };
    let events = vec![AdapterInboundEvent::PermissionRequest {
        intent: perm_intent.clone(),
        now_millis: now,
    }];
    let batch = AdapterInboundBatchCommand::new(store_owner, 512, 512, events).unwrap();
    let mut conn = engine.database().write_connection().unwrap();
    apply_adapter_inbound_batch(&mut conn, batch).expect("apply permission batch");
    drop(conn);
    (owner, intent_id, turn_id, request_id, perm_intent)
}

#[test]
fn host_id_resync_client_intent_staging_and_ports_contract() {
    let dir = TempDir::new("main");
    let profile = dir.0.join("profile");
    let workspace = dir.0.join("repo");
    let foreign = dir.0.join("foreign.txt");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("a.txt"), "hello").unwrap();
    std::fs::write(&foreign, "outside").unwrap();

    let engine = Arc::new(
        LocalHostEngine::open_in(
            profile.clone(),
            HostRunMode::Daemon {
                idle_exit_secs: 0,
                started_by_us: false,
                server_kind: RemoteServerKind::Daemon,
            },
        )
        .expect("open engine"),
    );
    let first_id = engine.host_instance_id();
    let first_log = engine.event_log_id();
    let snap = engine.create_project(&workspace).expect("create project");
    let pid = snap.project.as_ref().unwrap().id.clone();
    let cid = snap
        .active_tab_id
        .clone()
        .unwrap_or_else(|| engine.create_chat(&pid).expect("create chat"));

    let (owner, intent_id, _turn_id, req_id, _) =
        seed_session_turn_and_request(&engine, &pid, &cid);
    let backend = InProcessHostBackend::new(Arc::clone(&engine));
    assert_eq!(backend.host_id(), HostId::Local);

    // ResyncSnapshot returns open permission request surviving disconnect + active session.
    let resync = engine
        .tokio_handle()
        .block_on(backend.call(
            "c1",
            HostRequest::ResyncSnapshot {
                active_project_id: Some(pid.clone()),
                visible_chat_ids: vec![cid.clone()],
            },
        ))
        .expect("resync");
    let HostResponse::ResyncSnapshot(snap) = resync else {
        panic!("expected ResyncSnapshot");
    };
    assert_eq!(snap.open_requests.len(), 1);
    assert_eq!(snap.open_requests[0].request_id, req_id);
    assert!(
        snap.open_requests[0]
            .remaining_ttl_ms
            .is_some_and(|ttl| ttl > 0)
    );

    // ClientIntentId deduplicates SendPrompt when turn already exists in SQLite.
    let dup = engine
        .tokio_handle()
        .block_on(backend.call(
            "c1",
            HostRequest::SendPrompt {
                client_intent_id: intent_id.clone(),
                project_id: pid.clone(),
                chat_id: cid.clone(),
                binding_id: "codex-acp".into(),
                model_id: None,
                effort: None,
                access_mode: SessionAccessMode::Ask,
                prompt_text: "hello".into(),
                staged_attachment_ids: Vec::new(),
            },
        ))
        .expect("duplicate send");
    assert!(matches!(
        dup,
        HostResponse::TurnDispatched {
            already_recorded: true,
            ..
        }
    ));

    // StagePromptAttachment validates & writes into image_artifact_root and rejects oversize.
    let staged = engine
        .tokio_handle()
        .block_on(backend.call(
            "c1",
            HostRequest::StagePromptAttachment {
                upload_id: "up-1".into(),
                chunk_index: 0,
                total_chunks: 1,
                media_type: "image/png".into(),
                data: TINY_PNG.to_vec(),
            },
        ))
        .expect("stage png");
    assert!(matches!(
        staged,
        HostResponse::AttachmentStaged { complete: true, .. }
    ));
    let staged_root = engine
        .database()
        .image_artifact_root()
        .expect("image artifact root");
    assert!(staged_root.join("up-1.png").exists());

    let oversize = engine.tokio_handle().block_on(backend.call(
        "c1",
        HostRequest::StagePromptAttachment {
            upload_id: "up-big".into(),
            chunk_index: 0,
            total_chunks: 1,
            media_type: "image/png".into(),
            data: vec![1_u8; 4 * 1024 * 1024 + 1],
        },
    ));
    assert!(matches!(
        oversize,
        Err(HostRpcError::CapacityExceeded { .. })
    ));

    // ClassifyWorkspacePaths classifies in-project vs foreign.
    let classified = engine
        .tokio_handle()
        .block_on(backend.call(
            "c1",
            HostRequest::WorkspaceOp(WorkspaceOpRequest::ClassifyWorkspacePaths {
                project_id: pid,
                paths: vec![
                    workspace.join("a.txt").to_string_lossy().into_owned(),
                    foreign.to_string_lossy().into_owned(),
                ],
            }),
        ))
        .expect("classify");
    let HostResponse::WorkspaceOp(WorkspaceOpResponse::ClassifiedPaths { results }) = classified
    else {
        panic!("expected ClassifiedPaths");
    };
    assert_eq!(results[0].class, WorkspacePathClass::File);
    assert_eq!(
        results[0]
            .resource
            .as_ref()
            .map(|r| r.relative_path.as_str()),
        Some("a.txt")
    );
    assert_eq!(results[1].class, WorkspacePathClass::Missing);
    assert!(results[1].resource.is_none());

    // ListDevPorts probes bounded candidate ports and detects an active listener.
    let listener = [7777_u16, 8787, 9001, 4321, 6006]
        .into_iter()
        .find_map(|p| TcpListener::bind(("127.0.0.1", p)).ok().map(|l| (p, l)));
    let ports_resp = engine
        .tokio_handle()
        .block_on(backend.call("c1", HostRequest::ListDevPorts))
        .expect("list ports");
    let HostResponse::DevPorts(ports) = ports_resp else {
        panic!("expected DevPorts");
    };
    assert!(ports.len() <= 32);
    if let Some((bound_port, _guard)) = listener {
        assert!(ports.iter().any(|p| p.port == bound_port));
    }

    drop(owner);
    engine.shutdown_blocking();
    drop(backend);
    drop(engine);

    // Reopen reads persisted host-id and mints a fresh event_log_id.
    let reopened = LocalHostEngine::open_in(
        profile,
        HostRunMode::Daemon {
            idle_exit_secs: 0,
            started_by_us: false,
            server_kind: RemoteServerKind::Daemon,
        },
    )
    .expect("reopen");
    assert_eq!(reopened.host_instance_id(), first_id);
    assert_ne!(reopened.event_log_id(), first_log);
    reopened.shutdown_blocking();
}

#[test]
fn resolve_permission_idempotency_conflict_and_multi_client_visibility_contract() {
    let dir = TempDir::new("perm");
    let profile = dir.0.join("profile");
    let workspace = dir.0.join("repo");
    std::fs::create_dir_all(&workspace).unwrap();

    let engine = Arc::new(
        LocalHostEngine::open_in(
            profile,
            HostRunMode::Daemon {
                idle_exit_secs: 0,
                started_by_us: false,
                server_kind: RemoteServerKind::Daemon,
            },
        )
        .expect("open engine"),
    );
    let snap = engine.create_project(&workspace).expect("create project");
    let pid = snap.project.as_ref().unwrap().id.clone();
    let chat_a = snap
        .active_tab_id
        .clone()
        .unwrap_or_else(|| engine.create_chat(&pid).expect("chat_a"));
    let chat_b = engine.create_chat(&pid).expect("chat_b");

    // Seed open request for stale-revision check, then decline via PermissionDecisionJournal for idempotency/conflict.
    let (owner, _intent, turn_id, req_id, perm_intent) =
        seed_session_turn_and_request(&engine, &pid, &chat_a);
    let rev_mismatch = engine.resolve_permission_wire(
        owner.project_id.clone(),
        owner.chat_id.clone(),
        owner.session_id.clone(),
        turn_id.clone(),
        owner.runtime_epoch,
        req_id.clone(),
        Some(999_u64),
        WirePermissionDecision::AllowOnce,
    );
    assert!(matches!(rev_mismatch, Err(HostRpcError::Conflict { .. })));

    {
        let mut conn = engine.database().write_connection().unwrap();
        let mut journal = PermissionDecisionJournal::new(&mut conn, now_millis());
        journal
            .commit_decline(&perm_intent)
            .expect("commit decline");
        journal
            .response_queued(&perm_intent)
            .expect("response queued");
        journal
            .resolved_declined(&perm_intent)
            .expect("resolved declined");
    }
    let cases = [
        (
            "same_decision_idempotent",
            req_id.clone(),
            WirePermissionDecision::Deny { reason: None },
            Ok(true),
        ),
        (
            "different_decision_conflict",
            req_id,
            WirePermissionDecision::AllowOnce,
            Err("conflict"),
        ),
        (
            "unknown_request",
            SageServerRequestId::new(),
            WirePermissionDecision::AllowOnce,
            Err("not_found"),
        ),
    ];
    for (label, request_id, decision, expected) in cases {
        let res = engine.resolve_permission_wire(
            owner.project_id.clone(),
            owner.chat_id.clone(),
            owner.session_id.clone(),
            turn_id.clone(),
            owner.runtime_epoch,
            request_id,
            None,
            decision,
        );
        match (expected, res) {
            (Ok(exp), Ok(got)) => assert_eq!(got, exp, "case {label}"),
            (Err("conflict"), Err(HostRpcError::Conflict { .. })) => {}
            (Err("not_found"), Err(HostRpcError::NotFound { .. })) => {}
            other => panic!("unexpected result for {label}: {other:?}"),
        }
    }

    // Multi-client set_shown_chats maintains union & evicts only when disconnecting client leaves.
    let backend = InProcessHostBackend::new(Arc::clone(&engine));
    engine
        .tokio_handle()
        .block_on(backend.call(
            "c1",
            HostRequest::SetShownChats {
                chat_ids: vec![chat_a.clone()],
            },
        ))
        .unwrap();
    engine
        .tokio_handle()
        .block_on(backend.call(
            "c2",
            HostRequest::SetShownChats {
                chat_ids: vec![chat_b.clone()],
            },
        ))
        .unwrap();
    assert!(sage_acp_core::visibility::is_chat_visible(&chat_a));
    assert!(sage_acp_core::visibility::is_chat_visible(&chat_b));

    engine
        .tokio_handle()
        .block_on(backend.disconnect_client("c1"));
    assert!(!sage_acp_core::visibility::is_chat_visible(&chat_a));
    assert!(sage_acp_core::visibility::is_chat_visible(&chat_b));

    // Subagent/projection notice emitted with zero clients attached still advances event_seq.
    engine
        .tokio_handle()
        .block_on(backend.disconnect_client("c2"));
    assert!(!sage_acp_core::visibility::has_active_clients());
    let before_seq = engine.event_seq();
    engine.emit(HostEvent::SubthreadsChanged {
        project_id: pid,
        parent_chat_id: chat_a,
    });
    assert!(engine.event_seq() > before_seq);

    engine.shutdown_blocking();
}

/// Contracts locked in:
/// 1. `InProcessHostBackend::call` inside a Tokio runtime runs `DeleteChat` and `GitOp` without nested `block_on` panics.
/// 2. `WorkspaceOpRequest::EditorRebase` returns `EditorSaveResult`, and `open_remote_terminal_with_rx` captures fast `initial_command` output.
#[test]
fn dispatch_async_git_delete_editor_rebase_and_terminal_open_contract() {
    let dir = TempDir::new("gate1");
    let workspace = dir.0.join("repo");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("a.txt"), "one\n").unwrap();
    let _ = std::process::Command::new("git")
        .args(["init"])
        .current_dir(&workspace)
        .output();
    let mode = HostRunMode::Daemon {
        idle_exit_secs: 0,
        started_by_us: false,
        server_kind: RemoteServerKind::Daemon,
    };
    let engine =
        Arc::new(LocalHostEngine::open_in(dir.0.join("profile"), mode).expect("open engine"));
    let project = engine
        .create_project(&workspace)
        .expect("create project")
        .project
        .unwrap();
    let (pid, root_id) = (project.id, project.roots[0].id.clone());
    let _chat_keep = engine.create_chat(&pid).expect("create keep chat");
    let chat_del = engine.create_chat(&pid).expect("create chat");
    let backend = InProcessHostBackend::new(Arc::clone(&engine));

    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        backend
            .call(
                "c1",
                HostRequest::ArchiveChat {
                    project_id: pid.clone(),
                    chat_id: chat_del.clone(),
                },
            )
            .await
            .expect("archive");
        let deleted = backend
            .call(
                "c1",
                HostRequest::DeleteChat {
                    project_id: pid.clone(),
                    chat_id: chat_del,
                },
            )
            .await
            .expect("DeleteChat");
        assert!(matches!(deleted, HostResponse::ChatIds { .. }));

        let branches = backend
            .call(
                "c1",
                HostRequest::GitOp(GitOpRequest::Branches {
                    project_id: pid.clone(),
                    root_id: root_id.clone(),
                }),
            )
            .await
            .expect("GitOp");
        assert!(matches!(
            branches,
            HostResponse::GitOp(GitOpResponse::Branches { .. })
        ));

        let resource = ResourceRef {
            root_id,
            relative_path: "a.txt".into(),
        };
        let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorDocument(doc)) = backend
            .call(
                "c1",
                HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorOpen {
                    project_id: pid.clone(),
                    resource: resource.clone(),
                }),
            )
            .await
            .expect("open")
        else {
            panic!("expected EditorDocument")
        };
        let req = BufferRebaseRequest {
            resource,
            expected_disk: DocumentVersion {
                fingerprint: doc.disk.fingerprint,
                byte_len: doc.disk.byte_len,
                modified_at: doc.disk.modified_at,
            },
            line_ending: doc.line_ending,
            encoding: TextEncoding::Utf8,
            content: "two\n".into(),
            revision: 1,
        };
        let HostResponse::WorkspaceOp(WorkspaceOpResponse::EditorRebase(rebased)) = backend
            .call(
                "c1",
                HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorRebase {
                    project_id: pid.clone(),
                    request: req,
                }),
            )
            .await
            .expect("EditorRebase")
        else {
            panic!("expected EditorRebase")
        };
        assert_eq!(rebased.outcome, "saved");

        let (TerminalOpResponse::Opened { handle, .. }, mut rx) = engine
            .open_remote_terminal_with_rx(pid, None, 80, 24, Some("echo sage_fast_pty_ok".into()))
            .await
            .expect("open terminal with rx")
        else {
            panic!("expected Opened")
        };
        let mut out = String::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && !out.contains("sage_fast_pty_ok") {
            if let Ok(Ok(TerminalStreamEvent::Data { chunk, .. })) =
                tokio::time::timeout(std::time::Duration::from_millis(250), rx.recv()).await
            {
                out.push_str(&String::from_utf8_lossy(&chunk));
            }
        }
        assert!(
            out.contains("sage_fast_pty_ok"),
            "missing initial PTY output: {out:?}"
        );
        let _ = backend
            .call(
                "c1",
                HostRequest::TerminalOp(TerminalOpRequest::Close { handle }),
            )
            .await;

        backend
            .call(
                "c1",
                HostRequest::StagePromptAttachment {
                    upload_id: "up-clean".into(),
                    chunk_index: 0,
                    total_chunks: 1,
                    media_type: "image/png".into(),
                    data: TINY_PNG.to_vec(),
                },
            )
            .await
            .expect("stage up-clean");
        let staged_file = engine
            .database()
            .image_artifact_root()
            .unwrap()
            .join("up-clean.png");
        assert!(staged_file.exists());
        let _ = backend
            .call(
                "c1",
                HostRequest::SteerTurn {
                    project_id: String::new(),
                    chat_id: String::new(),
                    session_id: String::new(),
                    turn_id: String::new(),
                    binding_id: String::new(),
                    queue_id: 0,
                    prompt_text: String::new(),
                    staged_attachment_ids: vec!["up-clean".into()],
                    plans_under: None,
                },
            )
            .await;
        assert!(!staged_file.exists());
    });
    engine.shutdown_blocking();
}

/// Contracts locked in:
/// 1. `SetMaxAccessMode` rejects escalating `SendPrompt`/`SteerTurn.plans_under` with `PermissionDenied`.
/// 2. Abandoned uploads expire by TTL and evict oldest at 16; missing staged IDs fail atomically with `NotFound`.
/// 3. `Ask` does not block a later `AllowOnce`; `ResyncSnapshot` captures `event_seq` before reads; multi-root classify, `ProjectRootPaths`, and `LoadThreadMembers` return expected wire structs.
#[test]
fn shard1_runtime_contracts_max_access_uploads_ask_resync_and_roots() {
    let dir = TempDir::new("shard1");
    let (root1, root2) = (dir.0.join("root1"), dir.0.join("root2"));
    std::fs::create_dir_all(root1.join("src")).unwrap();
    std::fs::create_dir_all(root2.join("nested")).unwrap();
    std::fs::write(root1.join("src").join("a.rs"), "fn a() {}").unwrap();
    std::fs::write(root2.join("nested").join("b.rs"), "fn b() {}").unwrap();
    let mode = HostRunMode::Daemon {
        idle_exit_secs: 0,
        started_by_us: false,
        server_kind: RemoteServerKind::Daemon,
    };
    let engine = Arc::new(LocalHostEngine::open_in(dir.0.join("profile"), mode).expect("open"));
    let snap = engine.create_project(&root1).expect("create project");
    let pid = snap.project.as_ref().unwrap().id.clone();
    let r1 = snap.project.as_ref().unwrap().roots[0].id.clone();
    let r2 = engine
        .add_project_root(&pid, &root2)
        .unwrap()
        .roots
        .into_iter()
        .find(|r| r.id != r1)
        .unwrap()
        .id;
    let cid = snap
        .active_tab_id
        .unwrap_or_else(|| engine.create_chat(&pid).unwrap());
    let backend = InProcessHostBackend::new(Arc::clone(&engine));

    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            backend
                .call(
                    "c1",
                    HostRequest::SetMaxAccessMode {
                        max_access_mode: Some(SessionAccessMode::Ask),
                    },
                )
                .await
                .unwrap();
            let send_denied = backend
                .call(
                    "c1",
                    HostRequest::SendPrompt {
                        client_intent_id: ClientIntentId::new(),
                        project_id: pid.clone(),
                        chat_id: cid.clone(),
                        binding_id: "codex-acp".into(),
                        model_id: None,
                        effort: None,
                        access_mode: SessionAccessMode::Auto,
                        prompt_text: "hi".into(),
                        staged_attachment_ids: vec![],
                    },
                )
                .await;
            assert!(matches!(
                send_denied,
                Err(HostRpcError::PermissionDenied { .. })
            ));
            let steer_denied = backend
                .call(
                    "c1",
                    HostRequest::SteerTurn {
                        project_id: pid.clone(),
                        chat_id: cid.clone(),
                        session_id: String::new(),
                        turn_id: String::new(),
                        binding_id: String::new(),
                        queue_id: 1,
                        prompt_text: "hi".into(),
                        staged_attachment_ids: vec![],
                        plans_under: Some(SessionAccessMode::WorkspaceWrite),
                    },
                )
                .await;
            assert!(matches!(
                steer_denied,
                Err(HostRpcError::PermissionDenied { .. })
            ));
            backend
                .call(
                    "c1",
                    HostRequest::SetMaxAccessMode {
                        max_access_mode: None,
                    },
                )
                .await
                .unwrap();

            engine.set_staged_upload_ttl(Duration::from_millis(30));
            backend
                .call(
                    "c1",
                    HostRequest::StagePromptAttachment {
                        upload_id: "ttl-up".into(),
                        chunk_index: 0,
                        total_chunks: 2,
                        media_type: "image/png".into(),
                        data: TINY_PNG[..4].to_vec(),
                    },
                )
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            let expired = backend
                .call(
                    "c1",
                    HostRequest::StagePromptAttachment {
                        upload_id: "ttl-up".into(),
                        chunk_index: 1,
                        total_chunks: 2,
                        media_type: "image/png".into(),
                        data: TINY_PNG[4..].to_vec(),
                    },
                )
                .await
                .unwrap();
            assert!(matches!(
                expired,
                HostResponse::AttachmentStaged {
                    complete: false,
                    ..
                }
            ));
            engine.set_staged_upload_ttl(Duration::from_secs(300));
            for i in 0..16_u32 {
                backend
                    .call(
                        "c1",
                        HostRequest::StagePromptAttachment {
                            upload_id: format!("ab-{i}"),
                            chunk_index: 0,
                            total_chunks: 2,
                            media_type: "image/png".into(),
                            data: b"p".to_vec(),
                        },
                    )
                    .await
                    .unwrap();
            }
            let evicted = backend
                .call(
                    "c1",
                    HostRequest::StagePromptAttachment {
                        upload_id: "ready-16".into(),
                        chunk_index: 0,
                        total_chunks: 1,
                        media_type: "image/png".into(),
                        data: TINY_PNG.to_vec(),
                    },
                )
                .await
                .unwrap();
            assert!(matches!(
                evicted,
                HostResponse::AttachmentStaged { complete: true, .. }
            ));
            let staged_file = engine
                .database()
                .image_artifact_root()
                .unwrap()
                .join("ready-16.png");
            let missing = backend
                .call(
                    "c1",
                    HostRequest::SteerTurn {
                        project_id: pid.clone(),
                        chat_id: cid.clone(),
                        session_id: String::new(),
                        turn_id: String::new(),
                        binding_id: String::new(),
                        queue_id: 1,
                        prompt_text: "hi".into(),
                        staged_attachment_ids: vec!["ready-16".into(), "missing-id".into()],
                        plans_under: None,
                    },
                )
                .await;
            assert!(matches!(missing, Err(HostRpcError::NotFound { .. })));
            assert!(staged_file.exists());

            let (owner, _, turn_id, req_id, _) = {
                let eng = engine.clone();
                let p = pid.clone();
                let c = cid.clone();
                tokio::task::spawn_blocking(move || seed_session_turn_and_request(&eng, &p, &c))
                    .await
                    .unwrap()
            };
            {
                let mut conn = engine.database().write_connection().unwrap();
                apply_request_state(
                    &mut conn,
                    RequestStateCommand {
                        project_id: owner.project_id.clone(),
                        chat_id: owner.chat_id.clone(),
                        session_id: owner.session_id.clone(),
                        turn_id: turn_id.clone(),
                        runtime_epoch: owner.runtime_epoch,
                        request_id: req_id.clone(),
                        state: ServerRequestState::Asked,
                        kept_answers: None,
                        user_deny_note: None,
                        now_millis: now_millis(),
                    },
                )
                .unwrap();
            }
            assert!(
                engine
                    .resolve_permission_wire(
                        owner.project_id.clone(),
                        owner.chat_id.clone(),
                        owner.session_id.clone(),
                        turn_id.clone(),
                        owner.runtime_epoch,
                        req_id.clone(),
                        None,
                        WirePermissionDecision::Ask,
                    )
                    .unwrap()
            );
            {
                let mut conn = engine.database().write_connection().unwrap();
                apply_request_state(
                    &mut conn,
                    RequestStateCommand {
                        project_id: owner.project_id.clone(),
                        chat_id: owner.chat_id.clone(),
                        session_id: owner.session_id.clone(),
                        turn_id: turn_id.clone(),
                        runtime_epoch: owner.runtime_epoch,
                        request_id: req_id.clone(),
                        state: ServerRequestState::AllowPending,
                        kept_answers: None,
                        user_deny_note: None,
                        now_millis: now_millis(),
                    },
                )
                .unwrap();
            }
            assert!(
                engine
                    .resolve_permission_wire(
                        owner.project_id,
                        owner.chat_id,
                        owner.session_id,
                        turn_id,
                        owner.runtime_epoch,
                        req_id,
                        None,
                        WirePermissionDecision::AllowOnce,
                    )
                    .unwrap()
            );

            engine.set_chat_page_load_delay(Some(Duration::from_millis(80)));
            let emitter = Arc::clone(&engine);
            let emit_task = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(25)).await;
                emitter.emit(HostEvent::OpenRequestsChanged);
            });
            let HostResponse::ResyncSnapshot(resync) = backend
                .call(
                    "c1",
                    HostRequest::ResyncSnapshot {
                        active_project_id: Some(pid.clone()),
                        visible_chat_ids: vec![cid.clone()],
                    },
                )
                .await
                .unwrap()
            else {
                panic!("expected ResyncSnapshot")
            };
            emit_task.await.unwrap();
            engine.set_chat_page_load_delay(None);
            assert!(resync.event_seq < engine.event_seq());

            let HostResponse::WorkspaceOp(WorkspaceOpResponse::RootPaths { roots }) = backend
                .call(
                    "c1",
                    HostRequest::WorkspaceOp(WorkspaceOpRequest::ProjectRootPaths {
                        project_id: pid.clone(),
                    }),
                )
                .await
                .unwrap()
            else {
                panic!("expected RootPaths")
            };
            assert_eq!(roots.len(), 2);
            let HostResponse::WorkspaceOp(WorkspaceOpResponse::ClassifiedPaths { results }) =
                backend
                    .call(
                        "c1",
                        HostRequest::WorkspaceOp(WorkspaceOpRequest::ClassifyWorkspacePaths {
                            project_id: pid.clone(),
                            paths: vec![
                                root1
                                    .join("src")
                                    .join("a.rs")
                                    .to_string_lossy()
                                    .into_owned(),
                                "nested/b.rs".into(),
                                "../escape.txt".into(),
                            ],
                        }),
                    )
                    .await
                    .unwrap()
            else {
                panic!("expected ClassifiedPaths")
            };
            assert_eq!(results[0].class, WorkspacePathClass::File);
            assert_eq!(
                results[0].resource,
                Some(ResourceRef {
                    root_id: r1,
                    relative_path: "src/a.rs".into()
                })
            );
            assert_eq!(results[1].class, WorkspacePathClass::File);
            assert_eq!(
                results[1].resource,
                Some(ResourceRef {
                    root_id: r2,
                    relative_path: "nested/b.rs".into()
                })
            );
            assert_eq!(results[2].class, WorkspacePathClass::Missing);
            assert!(results[2].resource.is_none());

            let HostResponse::ThreadMembers(members) = backend
                .call(
                    "c1",
                    HostRequest::LoadThreadMembers {
                        project_id: pid,
                        thread_ids: vec![cid.clone()],
                    },
                )
                .await
                .unwrap()
            else {
                panic!("expected ThreadMembers")
            };
            assert!(members.iter().any(|m| m.chat_id.as_str() == cid));
        });
    engine.shutdown_blocking();
}
