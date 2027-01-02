use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use sage_acp_core::Prompt;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    BoundedVec, ClientIntentId, ProjectGeneration, RequiredText, RuntimeEpoch, SafeText,
    SageChatId, SageProjectId, SageServerRequestId,
};
use sage_acp_protocol::intent::{
    AlwaysAllowScopes, BindingId, ExternalId, NormalizedPayload, ToolCategory,
    user_input::UserInputRequest,
};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_protocol::permissions::PermissionIntent;
use sage_acp_protocol::session_config::{ConfigId, ConfigMutation, ConfigValue};
use sage_acp_store::{
    ActivateSessionCommand, AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner,
    CompleteActivationCommand, PrepareTurnCommand, PrepareTurnStore as _, RequestStateCommand,
    StartSessionCommand, activate_session, apply_adapter_inbound_batch, apply_request_state,
    complete_activation, hex_digest, start_session,
};
use sage_core::time::now_millis;
use sage_domain::editor::{BufferRebaseRequest, DocumentVersion, TextEncoding};
use sage_domain::harness::ModelOption;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::id::{HostId, RemoteServerKind};
use sage_host_protocol::rpc::{
    GitOpRequest, GitOpResponse, HostRequest, HostResponse, HostRpcError, SessionOpRequest,
    TerminalOpRequest, TerminalOpResponse, WirePermissionDecision, WorkspaceOpRequest,
    WorkspaceOpResponse, WorkspacePathClass,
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
    let now = now_millis();
    let binding_digest = "31".repeat(32);
    let external_session_id = ExternalId::new("session", "test-external").unwrap();
    let rev = engine
        .load_chat_page(project_id, chat_id)
        .expect("chat page")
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
                binding_id: BindingId::new("bindingId", "test").unwrap(),
                binding_digest: binding_digest.clone(),
                harness_version: None,
                model_id: None,
                now_millis: now,
            },
        )
        .expect("start session");
        let owner = sage_acp_protocol::scheduler::RuntimeOwner {
            project_id: pid.clone(),
            chat_id: cid.clone(),
            session_id: started.session_id,
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        };
        let _ = activate_session(
            &mut conn,
            ActivateSessionCommand {
                owner: owner.clone(),
                expected_projection_revision: started.projection_revision,
                client_intent_id: ClientIntentId::new(),
                artifact_digest: "32".repeat(32),
                now_millis: now,
            },
        )
        .expect("activate session");
        complete_activation(
            &mut conn,
            CompleteActivationCommand {
                owner: owner.clone(),
                binding_digest: binding_digest.clone(),
                artifact_digest: "32".repeat(32),
                external_session_id: external_session_id.clone(),
                capabilities_json: serde_json::to_string(
                    &sage_acp_core::test_support::default_capabilities(),
                )
                .unwrap(),
                now_millis: now,
            },
        )
        .expect("complete activation");
        owner
    };
    let page = engine
        .load_chat_page(project_id, chat_id)
        .expect("chat page");
    let intent_id = ClientIntentId::new();
    let cmd = PrepareTurnCommand {
        owner: owner.clone(),
        project_generation: ProjectGeneration::ZERO,
        expected_projection_revision: page.projection_revision,
        client_intent_id: intent_id.clone(),
        prompt: Prompt::new("prompt", "hello").unwrap(),
        now_millis: now,
    };
    let prepared = engine
        .database()
        .acp_prepare_turn(cmd)
        .expect("prepare turn");
    let turn_id = prepared.turn_id.clone();
    let request_id = SageServerRequestId::new();
    let ext_req = ExternalId::new("extReq", request_id.as_str()).unwrap();
    let norm_json = permission_payload_json();
    let norm_digest = hex_digest(norm_json.as_bytes());
    let store_owner = AdapterStoreOwner {
        owner: owner.clone(),
        turn_id: turn_id.clone(),
        binding_digest: binding_digest.clone(),
        external_session_id,
    };
    let perm_intent = PermissionIntent {
        request_id: request_id.clone(),
        owner: owner.clone(),
        turn_id: turn_id.clone(),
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
    let chats = [&chat_a, &chat_b].map(|chat| SageChatId::parse(chat).unwrap());
    let statuses = engine.load_rail_statuses([(pid.clone(), chats.to_vec())]);
    assert!(statuses[&chat_a].is_some());
    assert!(
        statuses[&chat_b].is_none(),
        "a chat that never started has no status"
    );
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
        for state in [
            ServerRequestState::DeclinePending,
            ServerRequestState::DeclineCommitted,
            ServerRequestState::ResponseQueued,
            ServerRequestState::ResolvedDeclined,
        ] {
            apply_request_state(
                &mut conn,
                RequestStateCommand {
                    owner: owner.clone(),
                    turn_id: turn_id.clone(),
                    request_id: perm_intent.request_id.clone(),
                    state,
                    kept_answers: None,
                    user_deny_note: None,
                    now_millis: now_millis(),
                },
            )
            .expect("apply decline state");
        }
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
    assert!(sage_acp_core::visibility::is_window_minimized());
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
                    known_version: None,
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

        let (TerminalOpResponse::Opened { handle, .. }, mut rx, _attach_guard) = engine
            .open_remote_terminal_with_rx(
                pid,
                None,
                80,
                24,
                Some("echo sage_fast_pty_ok".into()),
                None,
            )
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
/// 1. `SetMaxAccessMode` limits one client and rejects escalating `SendPrompt`/`SteerTurn.plans_under` with `PermissionDenied`.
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
            let allow_writes = || {
                HostRequest::SessionOp(SessionOpRequest::SetAccessMode {
                    project_id: pid.clone(),
                    chat_id: cid.clone(),
                    binding_id: None,
                    access_mode: SessionAccessMode::WorkspaceWrite,
                })
            };
            let limited = backend.call("c1", allow_writes()).await;
            assert!(matches!(
                limited,
                Err(HostRpcError::PermissionDenied { .. })
            ));
            backend.call("c2", allow_writes()).await.unwrap();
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
                        owner: owner.clone(),
                        turn_id: turn_id.clone(),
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
                        owner: owner.clone(),
                        turn_id: turn_id.clone(),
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

#[cfg(unix)]
#[test]
fn a_profile_is_closed_to_other_users_also_when_it_was_open_before() {
    use std::os::unix::fs::PermissionsExt as _;

    let scratch = TempDir::new("private-profile");
    let profile = scratch.0.join("profile");
    let databases = ["sage.db", "settings.db"].map(|name| profile.join(name));
    let mode = |path: &PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    for _ in 0..2 {
        let engine = LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap();
        assert_eq!(mode(&profile), 0o700);
        for database in &databases {
            assert_eq!(mode(database), 0o600, "{}", database.display());
        }
        engine.shutdown_blocking();
        for (path, open) in [(&profile, 0o755), (&databases[0], 0o644)] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(open)).unwrap();
        }
    }
}

#[test]
fn asking_for_the_agents_own_model_leaves_a_named_one_or_says_that_it_cannot() {
    use sage_host_runtime::{ModelSelection, select_model_option};
    let config = |current: &str, default: Option<&str>| {
        let mut option = serde_json::json!({
            "id": "model", "name": "Model", "category": "model", "type": "select",
            "currentValue": current,
            "options": [{"value": "own", "name": "Own"}, {"value": "other", "name": "Other"}]
        });
        if let Some(default) = default {
            option["defaultValue"] = default.into();
        }
        serde_json::from_value(serde_json::json!({ "configOptions": [option] })).expect("config")
    };
    let select =
        |config| select_model_option(&config, Some(ModelOption::AGENTS_OWN), Some("other"));
    let expected = ConfigMutation::Option {
        config_id: ConfigId::new("id", "model").expect("id"),
        value: ConfigValue::Select {
            value: ConfigId::new("value", "own").expect("value"),
        },
    };
    let known = Some("own");
    assert_eq!(
        select(config("other", known)),
        ModelSelection::Change(expected)
    );
    assert_eq!(select(config("own", known)), ModelSelection::Current);
    assert_eq!(
        select(config("other", None)),
        ModelSelection::DefaultUnknown
    );
}

#[test]
fn harness_sign_in_formatting_and_post_sign_in_recheck_contracts() {
    use sage_acp_core::{DiscoverySource, InstalledHarness};
    use sage_host_runtime::HarnessSignInAction;

    let scratch = TempDir::new("sign-in-recheck");
    let engine =
        LocalHostEngine::open_in(scratch.0.join("profile"), HostRunMode::InProcess).unwrap();
    let cfg_dir = scratch.0.join("claude-cfg");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let claude_bin = scratch.0.join(if cfg!(windows) {
        "claude.cmd"
    } else {
        "claude"
    });
    let write_claude = |signed_in: bool| {
        let body = if cfg!(windows) {
            if signed_in {
                "@echo off\r\necho {\"loggedIn\":true}\r\nexit /b 0\r\n"
            } else {
                "@echo off\r\necho {\"loggedIn\":false}\r\nexit /b 1\r\n"
            }
        } else if signed_in {
            "#!/bin/sh\necho '{\"loggedIn\":true}'\nexit 0\n"
        } else {
            "#!/bin/sh\necho '{\"loggedIn\":false}'\nexit 1\n"
        };
        std::fs::write(&claude_bin, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut perms = std::fs::metadata(&claude_bin).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&claude_bin, perms).unwrap();
        }
    };
    write_claude(false);
    engine.harnesses().apply_overrides(
        [(
            "claude-code".to_owned(),
            cfg_dir.to_string_lossy().into_owned(),
        )]
        .into(),
    );
    engine.harnesses().apply_discovery_with_sources(vec![(
        InstalledHarness {
            id: "claude-code",
            executable: claude_bin.clone(),
            version: Some("2.1.320".into()),
        },
        DiscoverySource::Override,
    )]);

    let HarnessSignInAction::RunInTerminal { command, .. } =
        engine.start_harness_sign_in("claude-code").unwrap()
    else {
        panic!("expected RunInTerminal for claude-code");
    };
    assert!(!command.to_ascii_lowercase().contains("executionpolicy"));
    assert!(
        command.contains("CLAUDE_CONFIG_DIR"),
        "expected config_dir env prefix in sign-in command: {command}"
    );
    if cfg!(windows) {
        assert!(
            command.contains("claude.cmd") || command.contains("& '"),
            "expected Windows-safe PowerShell command: {command}"
        );
    }

    let mut events = engine.subscribe();
    assert!(!engine.recheck_harness_after_sign_in("unknown-harness"));
    assert!(
        !engine.recheck_harness_after_sign_in("claude-code"),
        "signed-out claude auth status must not claim sign-in succeeded"
    );

    write_claude(true);
    assert!(
        engine.recheck_harness_after_sign_in("claude-code"),
        "signed-in claude auth status must succeed and refresh harness state"
    );
    let mut saw_updated = false;
    while let Ok(seq) = events.try_recv() {
        if seq.event == HostEvent::HarnessesUpdated {
            saw_updated = true;
            break;
        }
    }
    assert!(saw_updated, "expected HostEvent::HarnessesUpdated");
    engine.shutdown_blocking();
}

#[test]
fn recheck_harness_binaries_refreshes_cached_models_when_installed_programs_change() {
    let scratch = TempDir::new("harness-recheck");
    let bin_dir = scratch.0.join("bin");
    std::fs::create_dir_all(&bin_dir).expect("bin dir");
    let src = bin_dir.join("fake_agy.rs");
    let fake_agy = bin_dir.join(format!("fake_agy{}", std::env::consts::EXE_SUFFIX));
    let sibling = bin_dir.join(format!("fake_opencode{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(
        &src,
        r#"
use std::{env, fs};
fn main() {
    let dir = env::current_exe().unwrap().parent().unwrap().to_path_buf();
    match env::args().nth(1).as_deref() {
        Some("--version") => println!("agy 1.99.0"),
        Some("models") => print!("{}", fs::read_to_string(dir.join("models.tsv")).unwrap_or_default()),
        _ => {}
    }
}
"#,
    )
    .expect("write fake_agy.rs");
    assert!(
        std::process::Command::new("rustc")
            .arg(&src)
            .arg("-o")
            .arg(&fake_agy)
            .status()
            .expect("invoke rustc")
            .success(),
        "fake_agy must compile"
    );
    std::fs::copy(&fake_agy, &sibling).expect("copy sibling binary");
    let models_file = bin_dir.join("models.tsv");
    std::fs::write(&models_file, "model-v1\tModel V1\n").expect("seed models v1");

    let engine =
        LocalHostEngine::open_in(scratch.0.join("profile"), HostRunMode::InProcess).unwrap();
    engine
        .save_harness_override("antigravity", Some(&fake_agy.to_string_lossy()), None)
        .expect("override antigravity");
    engine
        .save_harness_override("opencode", Some(&sibling.to_string_lossy()), None)
        .expect("override sibling");

    let model_ids = |e: &LocalHostEngine| -> Vec<String> {
        e.models_for_harness("antigravity")
            .into_iter()
            .map(|m| m.id)
            .collect()
    };
    engine.rediscover_harnesses_blocking();
    assert_eq!(model_ids(&engine), vec!["model-v1"]);

    std::fs::write(&models_file, "model-v2\tModel V2\n").expect("update models v2");
    assert_eq!(
        model_ids(&engine),
        vec!["model-v1"],
        "models must remain cached until installed binaries change"
    );

    let mut bytes = std::fs::read(&sibling).expect("read sibling");
    bytes.extend_from_slice(b"updated-binary-padding");
    std::fs::write(&sibling, bytes).expect("modify sibling binary on disk");
    let _ = engine.recheck_harness_binaries();

    assert_eq!(
        model_ids(&engine),
        vec!["model-v2"],
        "recheck_harness_binaries must invalidate probe caches and offer updated models"
    );
    engine.shutdown_blocking();
}
