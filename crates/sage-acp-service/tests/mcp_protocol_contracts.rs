//! Black-box MCP protocol and sage-agents/2 delegation contracts:
//! 1. Standard MCP lifecycle, `_meta`/null-args, `sage-agents/2` envelope, closed
//!    `DelegationErrorCode`, and Codex `sage-agents` timeout/approval tuning.
//! 2. Real SQLite + `DelegationSupervisor` + `ServiceAgentsPort` spawn, idempotency,
//!    caps, access-mode clamp (H5), ownership hiding (`not_found`), and read receipts.
//! 3. One-shot wake batching (2s), steer/defer (H3), 50-wake root cap, lost re-offer,
//!    zero-polling `wait` + disconnect cancellation (H4), F7 cancel cascade, stall
//!    watchdog (H2), startup reconcile (H1), and 9 sequential TCP reconnects.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use sage_acp_core::{AGENTS_MCP_SERVER_NAME, McpAdmission, McpEnv, McpServerDescriptor};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, ProjectionRevision, RuntimeEpoch, SageAgentSessionId,
    SageChatId, SageProjectId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{
    HostPromptIntent, NotificationSink, NotificationSinkFuture, ProjectionNotifier,
};
use sage_acp_service::{
    AGENTS_PROTOCOL_VERSION, AcpService, AdmittedHarness, AdmittedModel, AgentsMcpServer,
    AgentsMcpTcpHost, AgentsOrchestrationPort, ArtifactsMcpServer, BindingRegistry, CallerInfo,
    CancelArgs, CancelResult, CapabilitiesResult, ChildOwnerRef, ChildRunner, ChildSteerRequest,
    ChildTurnRequest, DelegationError, DelegationHandle, DelegationLimitsView, DelegationObserver,
    DelegationSupervisor, DeliveryOutcome, DeliveryReceipt, DispatchMode, DispatchReceipt,
    HarnessCapabilityEntry, HarnessModelEntry, HarnessRuntimeCapabilities, ListSubthreadsArgs,
    ListSubthreadsResult, MessageArgs, MessageResult, ReadArgs, ReadReceiptView, ReadResult,
    RunnerError, SPAWN_NEXT_GUIDANCE, ServiceAgentsPort, ServiceHostConfig, SpawnArgs, SpawnResult,
    StoreArtifactsPort, SubthreadDeliveryView, SubthreadIdentityView, SubthreadView,
    WAKE_BATCH_WINDOW, WaitArgs, WaitCancelToken, WaitResult, WatchdogActionKind, WatchdogTracker,
    execute_parent_delivery, prepare_pending_subagent_updates,
};
use sage_acp_store::{PrepareTurnCommand, open_migrated_database};
use sage_browser::{BrowserMcpServer, BrowserScope, FakeBrowserCapability};
use sage_db::artifacts::ArtifactStore;
use sage_db::database::{Database, DatabaseOptions};
use sage_db::physical_storage::StorageLimits;
use sage_domain::chat::{ChatDeleteRequest, ChatLifecycleRequest, ProjectLayoutRequest};
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_workbench_store::{
    ArchivedChatDeleteStore, ChatArchiveStore, CreateSubthreadInput, DeliveryState,
    HarnessCatalogRestore, MAX_WAKES_PER_ROOT_LIFETIME, ProjectCreateStore, SubthreadState,
    TransitionRequest, WaitReason, WakeDeliveryMode, WakeMode, WorkbenchStore, WorkspaceMode,
    create_delegated_subthread, encode_cursor, get_delegated_subthread, insert_new_chat,
    offer_wake, transition_subthread_state,
};
use serde_json::{Value, json};

struct RecordingRunner {
    harnesses: Vec<AdmittedHarness>,
    started: Mutex<Vec<ChildTurnRequest>>,
    steered: Mutex<Vec<ChildSteerRequest>>,
    queued: Mutex<Vec<ChildTurnRequest>>,
    cancelled: Mutex<Vec<ChildOwnerRef>>,
    fail_start_once: AtomicBool,
}

impl RecordingRunner {
    fn new() -> Self {
        Self {
            harnesses: vec![
                AdmittedHarness {
                    harness_id: "codex".into(),
                    brand: Some(HarnessBrand::Codex),
                    display_name: "Codex".into(),
                    default_model_id: Some("gpt-6.1-sol".into()),
                    models: vec![AdmittedModel {
                        model_id: "gpt-6.1-sol".into(),
                        display_name: "GPT-6.1 Sol".into(),
                        efforts: vec!["low".into(), "medium".into(), "high".into()],
                        is_default: true,
                    }],
                    active_turn_steer: false,
                    images: true,
                },
                AdmittedHarness {
                    harness_id: "antigravity".into(),
                    brand: Some(HarnessBrand::Antigravity),
                    display_name: "Antigravity".into(),
                    default_model_id: Some("gemini-4-neon".into()),
                    models: vec![AdmittedModel {
                        model_id: "gemini-4-neon".into(),
                        display_name: "Gemini 4 Neon".into(),
                        efforts: vec!["low".into(), "medium".into(), "high".into()],
                        is_default: true,
                    }],
                    active_turn_steer: false,
                    images: true,
                },
                AdmittedHarness {
                    harness_id: "claude-code".into(),
                    brand: Some(HarnessBrand::Claude),
                    display_name: "Claude Code".into(),
                    default_model_id: Some("claude-opus-5-5".into()),
                    models: vec![AdmittedModel {
                        model_id: "claude-opus-5-5".into(),
                        display_name: "Claude Opus 5.5".into(),
                        efforts: vec!["low".into(), "medium".into(), "high".into()],
                        is_default: true,
                    }],
                    active_turn_steer: true,
                    images: true,
                },
            ],
            started: Mutex::new(Vec::new()),
            steered: Mutex::new(Vec::new()),
            queued: Mutex::new(Vec::new()),
            cancelled: Mutex::new(Vec::new()),
            fail_start_once: AtomicBool::new(false),
        }
    }
}

impl ChildRunner for RecordingRunner {
    fn start_turn(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError> {
        if self.fail_start_once.swap(false, Ordering::AcqRel) {
            return Err(RunnerError::LaunchFailed("simulated".into()));
        }
        let id = req.client_intent_id.clone();
        self.started.lock().unwrap().push(req);
        Ok(DispatchReceipt {
            receipt_id: id,
            mode: DispatchMode::StartedTurn,
            queue_position: None,
        })
    }

    fn steer(&self, req: ChildSteerRequest) -> Result<DispatchReceipt, RunnerError> {
        let id = req.client_message_id.clone();
        self.steered.lock().unwrap().push(req);
        Ok(DispatchReceipt {
            receipt_id: id,
            mode: DispatchMode::Steered,
            queue_position: None,
        })
    }

    fn enqueue(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError> {
        let id = req.client_intent_id.clone();
        let mut q = self.queued.lock().unwrap();
        q.push(req);
        Ok(DispatchReceipt {
            receipt_id: id,
            mode: DispatchMode::Queued,
            queue_position: Some(q.len()),
        })
    }

    fn cancel(&self, owner: ChildOwnerRef) -> Result<(), RunnerError> {
        self.cancelled.lock().unwrap().push(owner);
        Ok(())
    }

    fn admitted_harnesses(&self) -> Vec<AdmittedHarness> {
        self.harnesses.clone()
    }
}

struct StubAgentsPort;

fn stub_view(id: &str, title: &str, state: SubthreadState) -> SubthreadView {
    SubthreadView {
        subthread_id: id.into(),
        parent_chat_id: "chat-1".into(),
        root_chat_id: "chat-1".into(),
        depth: 1,
        title: title.into(),
        role: "review".into(),
        origin: "sageRun".into(),
        identity: SubthreadIdentityView {
            harness_id: Some("antigravity".into()),
            brand: Some(HarnessBrand::Antigravity),
            model_id: Some("gemini-4-neon".into()),
            model_display_name: Some("Gemini 4 Neon".into()),
            effort: Some("high".into()),
            identity_source: "requested".into(),
        },
        access_mode: "readOnly".into(),
        workspace_mode: "readOnly".into(),
        state,
        state_reason: None,
        wait_reason: None,
        stalled: false,
        turn_count: 1,
        changed_files_count: 0,
        last_progress_at: Some(200),
        settle_generation: 1,
        delivery: SubthreadDeliveryView {
            state: DeliveryState::Acknowledged,
            notified_generation: 1,
            acknowledged_generation: 1,
        },
        created_at: 100,
        updated_at: 200,
    }
}

impl AgentsOrchestrationPort for StubAgentsPort {
    fn list_harnesses(&self) -> Result<CapabilitiesResult, DelegationError> {
        Ok(CapabilitiesResult {
            caller: CallerInfo {
                chat_id: "chat-1".into(),
                depth: 0,
                harness_id: Some("claude-code".into()),
                brand: Some(HarnessBrand::Claude),
                model_id: Some("claude-opus-5-5".into()),
                access_mode: "acceptEdits".into(),
            },
            limits: DelegationLimitsView {
                max_depth: 1,
                max_active_per_parent: 3,
                max_active_global: 4,
                max_lifetime_per_parent: 32,
                active_for_caller: 0,
                active_global: 0,
                read_max_bytes: 32_768,
                wait_max_secs: 30,
                prompt_max_bytes: 16_384,
            },
            access_modes: vec![
                "readOnly".into(),
                "plan".into(),
                "ask".into(),
                "acceptEdits".into(),
            ],
            workspace_modes: vec!["readOnly".into(), "shared".into()],
            harnesses: vec![HarnessCapabilityEntry {
                harness_id: "antigravity".into(),
                brand: Some(HarnessBrand::Antigravity),
                display_name: "Antigravity".into(),
                status: "ready".into(),
                default_model_id: Some("gemini-4-neon".into()),
                models: vec![HarnessModelEntry {
                    model_id: "gemini-4-neon".into(),
                    display_name: "Gemini 4 Neon".into(),
                    efforts: vec!["high".into()],
                    is_default: true,
                }],
                capabilities: HarnessRuntimeCapabilities {
                    active_turn_steer: false,
                    images: true,
                },
            }],
        })
    }

    fn spawn_subthread(&self, args: SpawnArgs) -> Result<SpawnResult, DelegationError> {
        Ok(SpawnResult {
            replayed: false,
            subthread: stub_view("sub-1", &args.title, SubthreadState::Queued),
            next: SPAWN_NEXT_GUIDANCE.into(),
        })
    }

    fn message_subthread(&self, args: MessageArgs) -> Result<MessageResult, DelegationError> {
        Ok(MessageResult {
            replayed: false,
            subthread: stub_view(&args.subthread_id, "Follow-up", SubthreadState::Running),
            receipt: DeliveryReceipt {
                receipt_id: "rcpt-1".into(),
                mode: "startedTurn".into(),
                queue_position: None,
            },
        })
    }

    fn list_subthreads(
        &self,
        _args: ListSubthreadsArgs,
    ) -> Result<ListSubthreadsResult, DelegationError> {
        Ok(ListSubthreadsResult {
            subthreads: vec![stub_view("sub-1", "Audit", SubthreadState::Completed)],
        })
    }

    fn read_subthread(&self, args: ReadArgs) -> Result<ReadResult, DelegationError> {
        Ok(ReadResult {
            subthread: stub_view(&args.subthread_id, "Audit", SubthreadState::Completed),
            answer: None,
            events: vec![],
            next_cursor: Some(encode_cursor(0, 0)),
            has_more: false,
            changed_files: vec![],
            artifacts: vec![],
            provenance: "peerAgentOutput".into(),
            receipt: ReadReceiptView {
                acknowledged_generation: 1,
            },
        })
    }

    fn wait_subthread(
        &self,
        _args: WaitArgs,
        _disconnect: Arc<WaitCancelToken>,
    ) -> Result<WaitResult, DelegationError> {
        Ok(WaitResult {
            timed_out: false,
            subthreads: vec![stub_view("sub-1", "Audit", SubthreadState::Completed)],
        })
    }

    fn cancel_subthread(&self, args: CancelArgs) -> Result<CancelResult, DelegationError> {
        Ok(CancelResult {
            replayed: false,
            already_settled: false,
            cancelled: vec![args.subthread_id.clone()],
            subthread: stub_view(&args.subthread_id, "Audit", SubthreadState::Cancelled),
        })
    }
}

fn rpc_artifacts(server: &ArtifactsMcpServer<StoreArtifactsPort>, req: &Value) -> Option<Value> {
    server
        .handle(serde_json::to_string(req).unwrap().as_bytes())
        .map(|raw| serde_json::from_slice(&raw).unwrap())
}

fn rpc_agents<P: AgentsOrchestrationPort>(
    server: &AgentsMcpServer<P>,
    req: &Value,
) -> Option<Value> {
    server
        .handle(serde_json::to_string(req).unwrap().as_bytes())
        .map(|raw| serde_json::from_slice(&raw).unwrap())
}

fn rpc_browser(server: &mut BrowserMcpServer<FakeBrowserCapability>, req: &Value) -> Option<Value> {
    let raw = server
        .handle(serde_json::to_string(req).unwrap().as_bytes())
        .expect("browser handle ok");
    (!raw.is_empty()).then(|| serde_json::from_slice(&raw).unwrap())
}

fn call_agent_tool<P: AgentsOrchestrationPort>(
    server: &AgentsMcpServer<P>,
    name: &str,
    args: Value,
) -> Value {
    rpc_agents(
        server,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }),
    )
    .unwrap()
}

fn waits_for_subthread(handle: &DelegationHandle) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while handle.waiter_count() != 1 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    handle.waiter_count() == 1
}

fn new_chat(db: &Database, project: &str) -> String {
    let mut conn = db.write_connection().unwrap();
    let tx = conn.transaction().unwrap();
    let id = insert_new_chat(&tx, project, false, None).unwrap();
    tx.commit().unwrap();
    id
}

fn open_test_db(tag: &str) -> (sage_test_support::temp_dir::TestTempDir, Database, String) {
    let dir = sage_test_support::temp_dir::TestTempDir::new(tag);
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let options = DatabaseOptions {
        reader_busy_timeout: Duration::from_millis(500),
        storage_limits: StorageLimits::production(),
    };
    let db = open_migrated_database(&dir.join("sage.db"), options).unwrap();
    let project = db.create_project_from_root(&repo).unwrap().id;
    (dir, db, project)
}

fn seed_session(
    db: &Database,
    project: &str,
    chat: &str,
    session_id: &str,
    binding_id: &str,
    model_id: &str,
    active_turn_steer: bool,
) {
    let caps = json!({
        "schemaVersion": 1, "protocolVersion": "acp-1", "newSession": true,
        "resumeSession": false, "loadSession": false, "closeSession": true,
        "prompt": true, "cancel": true, "nativeSessionFork": false,
        "activeTurnSteer": active_turn_steer, "childConversationProjection": false,
        "childTranscriptRead": false, "collaborationEventProjection": false,
        "multiRootExtensionSchemaId": null, "modelCount": 1, "configCount": 0
    })
    .to_string();
    let conn = db.write_connection().unwrap();
    conn.execute(
        "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
           model_id,external_session_id,capabilities_json,state,residency,legacy,revision,
           projection_revision,created_at,updated_at)
         VALUES(?1,?2,?3,0,?4,?5,?6,'ext-1',?7,'active','hot',0,0,0,1,1)",
        rusqlite::params![
            session_id,
            project,
            chat,
            binding_id,
            "a".repeat(64),
            model_id,
            caps
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,
           item_bytes,fact_count,fact_bytes,payload_bytes,revision)
         VALUES(?1,?2,?3,0,0,0,0,0,0,0)",
        rusqlite::params![project, chat, session_id],
    )
    .unwrap();
    conn.execute(
        "UPDATE acp_project_usage SET session_count=session_count+1, revision=revision+1 WHERE project_id=?1",
        rusqlite::params![project],
    )
    .unwrap();
    conn.execute(
        "UPDATE acp_store_usage SET session_count=session_count+1, revision=revision+1",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at)
         VALUES(?1,?2,?3,0,1)",
        rusqlite::params![project, chat, session_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
         VALUES(?1,?2,?3,1,'running',?4,1)",
        rusqlite::params![project, chat, session_id, "b".repeat(64)],
    )
    .unwrap();
}

#[expect(clippy::too_many_arguments, reason = "test fixture helper")]
fn seed_turn(
    db: &Database,
    project: &str,
    chat: &str,
    session_id: &str,
    turn_id: &str,
    ordinal: i64,
    client_intent_id: &str,
    state: &str,
) {
    let terminal_at: Option<i64> = matches!(
        state,
        "completed" | "interrupted" | "cancelled" | "failed" | "deliveryUnknown"
    )
    .then_some(10);
    let conn = db.write_connection().unwrap();
    conn.execute(
        "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,
           state,delivery_state,revision,created_at,updated_at,terminal_at)
         VALUES(?1,?2,?3,?4,1,?5,?6,?7,'correlated',0,?8,?8,?9)",
        rusqlite::params![
            turn_id,
            project,
            chat,
            session_id,
            ordinal,
            client_intent_id,
            state,
            10 + ordinal,
            terminal_at
        ],
    )
    .unwrap();
}

#[expect(clippy::too_many_arguments, reason = "test fixture helper")]
fn seed_text_item(
    db: &Database,
    project: &str,
    chat: &str,
    session_id: &str,
    turn_id: &str,
    item_id: &str,
    ordinal: i64,
    text: &str,
) {
    use sha2::{Digest, Sha256};
    let payload =
        json!({ "kind": "text", "payload": { "text": text, "role": "assistant" } }).to_string();
    let digest = format!("{:x}", Sha256::digest(payload.as_bytes()));
    let conn = db.write_connection().unwrap();
    conn.execute(
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,
           kind,lifecycle,external_item_id,payload_json,payload_bytes,payload_digest,revision,
           created_at,updated_at,terminal_at)
         VALUES(?1,?2,?3,?4,?5,1,?6,'primary','text','completed',?1,?7,?8,?9,0,20,20,20)",
        rusqlite::params![
            item_id,
            project,
            chat,
            session_id,
            turn_id,
            ordinal,
            payload,
            payload.len() as i64,
            digest
        ],
    )
    .unwrap();
}

fn make_owner(project: &str, chat: &str, session: &str) -> RuntimeOwner {
    RuntimeOwner {
        project_id: SageProjectId::parse(project).unwrap(),
        chat_id: SageChatId::parse(chat).unwrap(),
        session_id: SageAgentSessionId::parse(session).unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    }
}

fn assert_standard_lifecycle(mut send: impl FnMut(&Value) -> Option<Value>) {
    let init = send(&json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "agy" } },
        "_meta": { "traceId": "t-1" }
    }))
    .unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");

    let fallback = send(&json!({
        "jsonrpc": "2.0", "id": 2, "method": "initialize",
        "params": { "protocolVersion": "2099-01-01" }
    }))
    .unwrap();
    assert_eq!(fallback["result"]["protocolVersion"], "2025-06-18");
    assert!(send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
    assert_eq!(
        send(&json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" })).unwrap()["result"],
        json!({})
    );
    assert_eq!(
        send(&json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" })).unwrap()["result"],
        json!({ "resources": [] })
    );
    assert_eq!(
        send(&json!({ "jsonrpc": "2.0", "id": 5, "method": "prompts/list" })).unwrap()["result"],
        json!({ "prompts": [] })
    );
}

#[test]
fn all_three_mcp_servers_support_standard_lifecycle_meta_and_null_arguments() {
    let store = ArtifactStore::open_in_memory().unwrap();
    let artifacts = ArtifactsMcpServer::new(Arc::new(StoreArtifactsPort::new(
        store,
        "proj-1",
        "chat-1",
        Arc::new(Mutex::new(None)),
    )));
    assert_standard_lifecycle(|req| rpc_artifacts(&artifacts, req));

    let agents = AgentsMcpServer::new(Arc::new(StubAgentsPort));
    assert_standard_lifecycle(|req| rpc_agents(&agents, req));
    let init = rpc_agents(
        &agents,
        &json!({ "jsonrpc": "2.0", "id": 99, "method": "initialize", "params": {} }),
    )
    .unwrap();
    assert_eq!(
        init["result"]["serverInfo"]["version"],
        AGENTS_PROTOCOL_VERSION
    );
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("Completion wakes this chat. Do not poll.")
    );

    let scope = BrowserScope {
        session_id: "sess-1".into(),
        tab_id: 1,
    };
    let mut fake = FakeBrowserCapability::default();
    fake.open_tab(scope.clone());
    let (mut browser, token) = BrowserMcpServer::issue(fake, scope, 1000);
    browser.connect(&token, "sess-1", 1000).unwrap();
    assert_standard_lifecycle(|req| rpc_browser(&mut browser, req));

    for variant in [
        json!({ "name": "sage_list_harnesses", "_meta": { "progressToken": "tok-2" }, "task": { "ttl": 30 } }),
        json!({ "name": "sage_list_subthreads", "arguments": null, "_meta": { "progressToken": 8 } }),
    ] {
        let resp = rpc_agents(
            &agents,
            &json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": variant }),
        )
        .unwrap();
        assert_eq!(resp["result"]["isError"], false, "{resp}");
        assert_eq!(resp["result"]["structuredContent"]["ok"], true);
        assert_eq!(
            resp["result"]["structuredContent"]["protocol"],
            AGENTS_PROTOCOL_VERSION
        );
    }

    // Codex tuning contract for sage-agents (approve / 15s / 45s).
    let mut admission = McpAdmission::default();
    admission
        .push_server(McpServerDescriptor::stdio_for_test(
            AGENTS_MCP_SERVER_NAME,
            "C:\\sage\\sage-gpui.exe",
            &["--agents-mcp-bridge"],
            vec![McpEnv::for_test("SAGE_AGENTS_MCP_TOKEN", "tok")],
        ))
        .unwrap();
    let cfg = admission.codex_config().unwrap().unwrap();
    let ag_cfg = &cfg["mcp_servers"][AGENTS_MCP_SERVER_NAME];
    assert_eq!(ag_cfg["default_tools_approval_mode"], "approve");
    assert_eq!(ag_cfg["startup_timeout_sec"], 15);
    assert_eq!(ag_cfg["tool_timeout_sec"], 45);
}

#[test]
fn all_mcp_tools_roundtrip_and_preserve_argument_error_details() {
    let agents = AgentsMcpServer::new(Arc::new(StubAgentsPort));
    for (tool, args, expected_key) in [
        ("sage_list_harnesses", json!({}), "harnesses"),
        (
            "sage_spawn_subthread",
            json!({ "title": "Audit", "prompt": "Check MCP" }),
            "subthread",
        ),
        (
            "sage_message_subthread",
            json!({ "subthreadId": "sub-1", "prompt": "More" }),
            "receipt",
        ),
        ("sage_list_subthreads", json!({}), "subthreads"),
        (
            "sage_read_subthread",
            json!({ "subthreadId": "sub-1" }),
            "receipt",
        ),
        (
            "sage_wait_subthread",
            json!({ "timeoutSecs": 5 }),
            "subthreads",
        ),
        (
            "sage_cancel_subthread",
            json!({ "subthreadId": "sub-1" }),
            "cancelled",
        ),
    ] {
        let resp = call_agent_tool(&agents, tool, args);
        assert_eq!(resp["result"]["isError"], false, "{tool}: {resp}");
        let sc = &resp["result"]["structuredContent"];
        assert_eq!(sc["ok"], true);
        assert_eq!(sc["protocol"], AGENTS_PROTOCOL_VERSION);
        assert!(
            sc.get(expected_key).is_some(),
            "{tool} missing {expected_key}: {resp}"
        );
    }

    // Snake-case aliases are deleted; unknown fields and unknown tools emit typed codes.
    let bad_alias = call_agent_tool(
        &agents,
        "sage_spawn_subthread",
        json!({ "title": "T", "prompt": "P", "harness_id": "codex" }),
    );
    assert_eq!(bad_alias["result"]["isError"], true);
    assert_eq!(bad_alias["result"]["structuredContent"]["ok"], false);
    assert_eq!(
        bad_alias["result"]["structuredContent"]["error"]["code"],
        "invalid_arguments"
    );
    assert!(
        bad_alias["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("harness_id")
    );

    let unknown = call_agent_tool(&agents, "sage_unknown_tool", json!({}));
    assert_eq!(unknown["result"]["isError"], true);
    assert_eq!(
        unknown["result"]["structuredContent"]["error"]["code"],
        "unknown_tool"
    );
}

#[test]
fn sage_agents_v2_spawn_idempotency_caps_and_ownership_contracts() {
    let (_dir, db, project) = open_test_db("sage-agents-v2-caps");
    let p1 = new_chat(&db, &project);
    let p2 = new_chat(&db, &project);
    seed_session(
        &db,
        &project,
        &p1,
        "sess-p1",
        "claude-code",
        "claude-opus-5-5",
        true,
    );
    seed_session(&db, &project, &p2, "sess-p2", "codex", "gpt-6.1-sol", false);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let runner = Arc::new(RecordingRunner::new());
    let (supervisor, handle) = DelegationSupervisor::new(db.clone(), Some(runner.clone()), None);
    handle.set_spawn_approval_required(false);
    let _task = rt.spawn(supervisor.run());

    let p1_active = Arc::new(AtomicBool::new(true));
    let p1_flag = Arc::clone(&p1_active);
    let p1_access = Arc::new(Mutex::new(SessionAccessMode::FullAccess)); // H5: clamped below FullAccess!
    let p1_access_fn = Arc::clone(&p1_access);
    let port1 = Arc::new(ServiceAgentsPort::new(
        db.clone(),
        make_owner(&project, &p1, "sess-p1"),
        handle.clone(),
        Arc::new(move || *p1_access_fn.lock().unwrap()),
        Arc::new(move || p1_flag.load(Ordering::Acquire)),
        rt.handle().clone(),
    ));
    let server1 = AgentsMcpServer::new(port1);

    // 1. Capabilities enforce H5 (no fullAccess) and F5 (no worktree).
    let caps = call_agent_tool(&server1, "sage_list_harnesses", json!({}));
    let modes: Vec<&str> = caps["result"]["structuredContent"]["accessModes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(!modes.contains(&"fullAccess"), "H5 violated: {modes:?}");
    assert!(modes.contains(&"auto"));
    assert_eq!(
        caps["result"]["structuredContent"]["workspaceModes"],
        json!(["readOnly", "shared"])
    );

    // 2. Spawn + idempotent replay + conflict.
    let spawn_args = json!({
        "clientRequestId": "req-1",
        "title": "Audit parser",
        "prompt": "Inspect parser",
        "role": "review",
        "harnessId": "codex",
        "modelId": "gpt-6.1-sol",
        "effort": "high",
        "accessMode": "fullAccess",
        "workspaceMode": "shared"
    });
    let s1 = call_agent_tool(&server1, "sage_spawn_subthread", spawn_args.clone());
    assert_eq!(s1["result"]["isError"], false, "{s1}");
    let sc1 = &s1["result"]["structuredContent"];
    assert_eq!(sc1["replayed"], false);
    assert_eq!(sc1["subthread"]["accessMode"], "auto"); // H5 clamp!
    assert_eq!(sc1["subthread"]["identity"]["brand"], "codex");
    assert_eq!(
        sc1["subthread"]["identity"]["modelDisplayName"],
        "GPT-6.1 Sol"
    );
    let sub1 = sc1["subthread"]["subthreadId"].as_str().unwrap().to_owned();

    // Replay returns identical subthread with replayed: true and no second dispatch.
    let replay = call_agent_tool(&server1, "sage_spawn_subthread", spawn_args);
    assert_eq!(replay["result"]["isError"], false);
    assert_eq!(replay["result"]["structuredContent"]["replayed"], true);
    assert_eq!(
        replay["result"]["structuredContent"]["subthread"]["subthreadId"],
        sub1
    );

    // Same clientRequestId with changed args -> request_id_conflict.
    let conflict = call_agent_tool(
        &server1,
        "sage_spawn_subthread",
        json!({ "clientRequestId": "req-1", "title": "Different", "prompt": "Other", "harnessId": "codex" }),
    );
    assert_eq!(
        conflict["result"]["structuredContent"]["error"]["code"],
        "request_id_conflict"
    );

    // Sync supervisor deterministically (zero wall-clock sleep) to verify single first-turn dispatch.
    rt.block_on(handle.sync());
    assert_eq!(runner.started.lock().unwrap().len(), 1);
    assert_eq!(
        runner.started.lock().unwrap()[0].binding_id.as_deref(),
        Some("codex")
    );
    assert_eq!(
        runner.started.lock().unwrap()[0].access_mode,
        Some(SessionAccessMode::Auto)
    );

    // P3-c: changing caller access mode mid-session updates list_harnesses dynamically.
    *p1_access.lock().unwrap() = SessionAccessMode::ReadOnly;
    let downgraded = call_agent_tool(&server1, "sage_list_harnesses", json!({}));
    assert_eq!(
        downgraded["result"]["structuredContent"]["caller"]["accessMode"],
        "readOnly"
    );
    assert_eq!(
        downgraded["result"]["structuredContent"]["accessModes"],
        json!(["readOnly"])
    );
    *p1_access.lock().unwrap() = SessionAccessMode::FullAccess;

    // 3. Error table: worktree_unavailable, harness_not_admitted, model_unavailable, writer_busy.
    for (args, expected_code) in [
        (
            json!({ "title": "WT", "prompt": "P", "harnessId": "codex", "workspaceMode": "worktree" }),
            "worktree_unavailable",
        ),
        (
            json!({ "title": "BadH", "prompt": "P", "harnessId": "unknown-h" }),
            "harness_not_admitted",
        ),
        (
            json!({ "title": "BadM", "prompt": "P", "harnessId": "codex", "modelId": "nope" }),
            "model_unavailable",
        ),
        (
            json!({ "title": "Writer2", "prompt": "P", "harnessId": "antigravity", "workspaceMode": "shared" }),
            "writer_busy",
        ),
    ] {
        let resp = call_agent_tool(&server1, "sage_spawn_subthread", args);
        assert_eq!(
            resp["result"]["structuredContent"]["error"]["code"], expected_code,
            "{resp}"
        );
    }

    // 4. Parent cap (3) and global cap (4).
    let s2 = call_agent_tool(
        &server1,
        "sage_spawn_subthread",
        json!({ "title": "Child 2", "prompt": "P2", "harnessId": "antigravity" }),
    );
    assert_eq!(s2["result"]["isError"], false, "{s2}");
    let s3 = call_agent_tool(
        &server1,
        "sage_spawn_subthread",
        json!({ "title": "Child 3", "prompt": "P3", "harnessId": "antigravity" }),
    );
    assert_eq!(s3["result"]["isError"], false, "{s3}");
    let cap_parent = call_agent_tool(
        &server1,
        "sage_spawn_subthread",
        json!({ "title": "Child 4", "prompt": "P4", "harnessId": "antigravity" }),
    );
    assert_eq!(
        cap_parent["result"]["structuredContent"]["error"]["code"],
        "cap_active_parent"
    );

    let port2 = Arc::new(ServiceAgentsPort::new(
        db.clone(),
        make_owner(&project, &p2, "sess-p2"),
        handle.clone(),
        Arc::new(|| SessionAccessMode::ReadOnly),
        Arc::new(|| true),
        rt.handle().clone(),
    ));
    let server2 = AgentsMcpServer::new(port2);
    // Ownership isolation: p2 reading p1's child returns `not_found`, identical to nonexistent.
    for id in [&sub1, &"sub-does-not-exist".to_owned()] {
        let r = call_agent_tool(
            &server2,
            "sage_read_subthread",
            json!({ "subthreadId": id }),
        );
        assert_eq!(
            r["result"]["structuredContent"]["error"]["code"],
            "not_found"
        );
    }

    // Global cap (4): p2 can spawn 1 (total 4), then 5th fails with cap_active_global.
    let g4 = call_agent_tool(
        &server2,
        "sage_spawn_subthread",
        json!({ "title": "Global 4", "prompt": "P", "harnessId": "codex" }),
    );
    assert_eq!(g4["result"]["isError"], false, "{g4}");
    let g5 = call_agent_tool(
        &server2,
        "sage_spawn_subthread",
        json!({ "title": "Global 5", "prompt": "P", "harnessId": "codex" }),
    );
    assert_eq!(
        g5["result"]["structuredContent"]["error"]["code"],
        "cap_active_global"
    );

    // Depth cap (1): child attempting to spawn fails with cap_depth.
    let child_port = Arc::new(ServiceAgentsPort::new(
        db.clone(),
        make_owner(&project, &sub1, "sess-c1"),
        handle.clone(),
        Arc::new(|| SessionAccessMode::ReadOnly),
        Arc::new(|| true),
        rt.handle().clone(),
    ));
    let child_server = AgentsMcpServer::new(child_port);
    let depth_err = call_agent_tool(
        &child_server,
        "sage_spawn_subthread",
        json!({ "title": "Grandchild", "prompt": "P", "harnessId": "codex" }),
    );
    assert_eq!(
        depth_err["result"]["structuredContent"]["error"]["code"],
        "cap_depth"
    );

    // Inactive parent returns parent_not_active.
    p1_active.store(false, Ordering::Release);
    let inactive = call_agent_tool(&server1, "sage_list_subthreads", json!({}));
    assert_eq!(
        inactive["result"]["structuredContent"]["error"]["code"],
        "parent_not_active"
    );

    handle.shutdown();
}

#[tokio::test]
async fn sage_agents_v2_one_shot_wake_batching_steer_defer_cap_and_read_receipts() {
    let (_dir, db, project) = open_test_db("sage-agents-v2-wakes");
    let p_idle = new_chat(&db, &project);
    let p_steer = new_chat(&db, &project);
    let p_defer = new_chat(&db, &project);
    seed_session(
        &db,
        &project,
        &p_idle,
        "s-idle",
        "codex",
        "gpt-6.1-sol",
        false,
    );
    seed_session(
        &db,
        &project,
        &p_steer,
        "s-steer",
        "claude-code",
        "claude-opus-5-5",
        true,
    );
    seed_session(
        &db,
        &project,
        &p_defer,
        "s-defer",
        "codex",
        "gpt-6.1-sol",
        false,
    );
    seed_turn(
        &db,
        &project,
        &p_steer,
        "s-steer",
        "t-steer-1",
        0,
        "int-s1",
        "running",
    );
    seed_turn(
        &db,
        &project,
        &p_defer,
        "s-defer",
        "t-defer-1",
        0,
        "int-d1",
        "running",
    );

    let runner = Arc::new(RecordingRunner::new());
    let (supervisor, handle) = DelegationSupervisor::new(db.clone(), Some(runner.clone()), None);
    handle.set_spawn_approval_required(false);
    let sup_task = tokio::spawn(supervisor.run());

    let mk_child = |parent: &str, title: &str| {
        let sage_workbench_store::CreateSubthreadOutcome::Created(c) = create_delegated_subthread(
            &db,
            CreateSubthreadInput {
                project_id: &project,
                parent_chat_id: parent,
                parent_turn_id: None,
                title,
                initial_prompt: "Run child task",
                role: "review",
                binding_id: Some("antigravity"),
                model_id: Some("gemini-4-neon"),
                effort: None,
                access_mode: "readOnly",
                workspace_mode: WorkspaceMode::ReadOnly,
                wake_mode: WakeMode::Always,
                wait_reason: None,
                client_request: None,
            },
            |_| "{}".into(),
        )
        .unwrap() else {
            panic!("expected Created");
        };
        c.child_chat_id
    };

    // 1. Two siblings settling within 2 s batch into ONE idle-parent start_turn.
    let c1 = mk_child(&p_idle, "Audit parser");
    let c2 = mk_child(&p_idle, "Draft tests");
    seed_session(
        &db,
        &project,
        &c1,
        "sc1",
        "antigravity",
        "gemini-4-neon",
        false,
    );
    seed_session(
        &db,
        &project,
        &c2,
        "sc2",
        "antigravity",
        "gemini-4-neon",
        false,
    );
    seed_turn(&db, &project, &c1, "sc1", "tc1", 0, "ic1", "completed");
    seed_text_item(
        &db,
        &project,
        &c1,
        "sc1",
        "tc1",
        "item-1",
        0,
        "SECRET_RESULT_TEXT",
    );
    seed_turn(&db, &project, &c2, "sc2", "tc2", 0, "ic2", "completed");

    handle.notify_turn_notice(project.clone(), c1.clone());
    handle.notify_turn_notice(project.clone(), c2.clone());
    handle.sync().await;
    handle.advance_clock(WAKE_BATCH_WINDOW).await;

    {
        let started = runner.started.lock().unwrap();
        assert_eq!(started.len(), 1, "two siblings must batch into 1 wake");
        // P3-b: parent wake turns inherit the parent's access mode (None).
        assert_eq!(started[0].access_mode, None);
        let prompt = &started[0].prompt;
        assert!(prompt.contains(&c1) && prompt.contains(&c2), "{prompt}");
        assert!(
            !prompt.contains("SECRET_RESULT_TEXT"),
            "result never pasted"
        );
    }
    let sanitized_notice = sage_acp_service::format_wake_notice(
        7,
        &[sage_acp_service::WakeNoticeItem {
            child_chat_id: c1.clone(),
            title: format!("Audit\x07 {}", "x".repeat(100)),
            harness_display: "Antigravity".into(),
            model_display: "Gemini 4 Neon".into(),
            status_label: "completed".into(),
        }],
    );
    assert!(!sanitized_notice.contains('\x07'));
    assert!(sanitized_notice.contains(&format!("\"Audit {}\"", "x".repeat(74))));

    // 2. Read receipt + cursor expiry contract.
    let read_ok = sage_workbench_store::read_delegated_subthread_paged(
        &db,
        sage_workbench_store::ReadSubthreadQuery {
            project_id: &project,
            parent_chat_id: &p_idle,
            child_chat_id: &c1,
            cursor: None,
            max_bytes: 4096,
            include_answer: true,
            include_events: true,
            include_files: true,
            include_artifacts: true,
            artifacts: vec![],
        },
    )
    .unwrap();
    assert_eq!(read_ok.acknowledged_generation, 1);
    assert_eq!(read_ok.answer.unwrap().text, "SECRET_RESULT_TEXT");
    let expired = sage_workbench_store::read_delegated_subthread_paged(
        &db,
        sage_workbench_store::ReadSubthreadQuery {
            project_id: &project,
            parent_chat_id: &p_idle,
            child_chat_id: &c1,
            cursor: Some(&encode_cursor(99, 0)),
            max_bytes: 4096,
            include_answer: false,
            include_events: true,
            include_files: false,
            include_artifacts: false,
            artifacts: vec![],
        },
    );
    assert!(matches!(
        expired,
        Err(sage_workbench_store::DelegationStoreError::CursorExpired { .. })
    ));

    // 3. Busy parent with active_turn_steer gets steered; without steer gets deferred -> wakes on terminal (H3).
    // Bump p_defer counter once so the deferred wake gets wake_number = 2 (P3-a regression).
    let _ = offer_wake(
        &db,
        &project,
        &p_defer,
        &p_defer,
        &[],
        WakeDeliveryMode::StartedTurn,
        None,
    )
    .unwrap();

    let cs = mk_child(&p_steer, "Steer child");
    seed_session(&db, &project, &cs, "scs", "codex", "gpt-6.1-sol", false);
    seed_turn(&db, &project, &cs, "scs", "tcs", 0, "ics", "completed");
    handle.notify_turn_notice(project.clone(), cs);

    let cd = mk_child(&p_defer, "Defer child");
    seed_session(&db, &project, &cd, "scd", "codex", "gpt-6.1-sol", false);
    seed_turn(&db, &project, &cd, "scd", "tcd", 0, "icd", "completed");
    handle.notify_turn_notice(project.clone(), cd);

    handle.sync().await;
    handle.advance_clock(WAKE_BATCH_WINDOW).await;
    assert_eq!(runner.steered.lock().unwrap().len(), 1);
    assert_eq!(
        runner.started.lock().unwrap().len(),
        1,
        "defer parent still busy"
    );

    // Parent terminal notice triggers deferred wake delivery (H3) with preserved wake number (P3-a).
    db.write_connection()
        .unwrap()
        .execute(
            "UPDATE turns SET state='completed', terminal_at=99 WHERE id='t-defer-1'",
            [],
        )
        .unwrap();
    handle.notify_turn_notice(project.clone(), p_defer.clone());
    handle.sync().await;
    {
        let started = runner.started.lock().unwrap();
        assert_eq!(started.len(), 2);
        assert!(
            started[1].prompt.contains("wake 2]"),
            "deferred wake must preserve wake_number=2: {}",
            started[1].prompt
        );
        assert_eq!(started[1].access_mode, None);
    }

    // 4. 50-wake lifetime cap per root -> 51st goes through execute_parent_delivery,
    // deduplicates capped row, survives failed dispatch_session_turn (N1), and pages
    // >8 pending children across user turns without retiring the capped row early (N6).
    let p_cap = new_chat(&db, &project);
    seed_session(
        &db,
        &project,
        &p_cap,
        "s-cap",
        "codex",
        "gpt-6.1-sol",
        false,
    );
    let mut cap_children = Vec::new();
    for idx in 0..10 {
        let cid = mk_child(&p_cap, &format!("Cap Child {idx}"));
        let _ = transition_subthread_state(
            &db,
            TransitionRequest {
                project_id: &project,
                child_chat_id: &cid,
                allowed_from: &[SubthreadState::Queued],
                to_state: SubthreadState::Completed,
                state_reason: None,
                wait_reason: None,
                increment_settle_generation: true,
                progress_at_ms: Some(10 + idx),
            },
        )
        .unwrap();
        cap_children.push(cid);
    }
    for _ in 0..MAX_WAKES_PER_ROOT_LIFETIME {
        let res = offer_wake(
            &db,
            &project,
            &p_cap,
            &p_cap,
            &[],
            WakeDeliveryMode::StartedTurn,
            None,
        )
        .unwrap();
        assert!(matches!(
            res,
            sage_workbench_store::OfferWakeOutcome::Offered { .. }
        ));
    }
    let out1 = execute_parent_delivery(&db, runner.as_ref(), &project, &p_cap).unwrap();
    assert!(matches!(out1, DeliveryOutcome::Capped { .. }), "{out1:?}");
    let out2 = execute_parent_delivery(&db, runner.as_ref(), &project, &p_cap).unwrap();
    assert!(matches!(out2, DeliveryOutcome::Capped { .. }), "{out2:?}");
    let capped_rows = || -> i64 {
        db.connection()
            .query_row(
                "SELECT COUNT(*) FROM delegation_wakes
                 WHERE project_id=?1 AND parent_chat_id=?2 AND mode='capped' AND state='offered'",
                rusqlite::params![&project, &p_cap],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(capped_rows(), 1, "capped wake row must be deduplicated");

    // N1: a failed dispatch_session_turn MUST leave capped updates pending, while a
    // successful send through the exact same AcpService pipeline commits batch 1 (8 children)
    // and keeps the capped row offered for the remaining 2 children (N6).
    let service = AcpService::new_with_notification_sink_and_registry(
        db.clone(),
        Arc::new(NoopNotificationSink),
        Arc::new(BindingRegistry::default()),
        ServiceHostConfig::default(),
    )
    .unwrap();
    let user_prompt = sage_acp_core::Prompt::new("prompt", "Continue working").unwrap();
    let make_intent = |prompt: sage_acp_core::Prompt| HostPromptIntent {
        command: PrepareTurnCommand {
            project_id: SageProjectId::parse(&project).unwrap(),
            project_generation: ProjectGeneration::new(1).unwrap(),
            chat_id: SageChatId::parse(&p_cap).unwrap(),
            session_id: SageAgentSessionId::parse("s-cap").unwrap(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            expected_projection_revision: ProjectionRevision::new(1).unwrap(),
            client_intent_id: ClientIntentId::new(),
            prompt,
            now_millis: 100,
        },
        access_mode: SessionAccessMode::ReadOnly,
    };

    // With no runner attached, service short-circuits without attaching or querying.
    let no_runner_sent = service
        .dispatch_with_subagent_updates(make_intent(user_prompt.clone()), |intent| {
            Ok::<_, ()>(intent.command.prompt.text.as_str().to_owned())
        })
        .unwrap();
    assert_eq!(no_runner_sent, "Continue working");
    assert_eq!(capped_rows(), 1);

    service.set_child_runner(runner.clone());
    let failed_send = service.dispatch_session_turn(
        &BindingId::new("bindingId", "missing-binding").unwrap(),
        make_intent(user_prompt.clone()),
    );
    assert!(failed_send.is_err());
    assert_eq!(capped_rows(), 1, "failed send must NOT retire capped wake");

    // N1: oversized prompt where with_preamble fails MUST return None and keep capped row offered.
    let huge_prompt = sage_acp_core::Prompt::new("prompt", "a".repeat(99_990)).unwrap();
    assert!(
        prepare_pending_subagent_updates(
            &db,
            Some(runner.as_ref()),
            &project,
            &p_cap,
            huge_prompt,
        )
        .is_none()
    );
    assert_eq!(
        capped_rows(),
        1,
        "oversized prompt must NOT retire capped wake"
    );

    // N1 happy path + N6 batch 1: successful send attaches & commits first 8 children
    // while keeping the capped row offered for the remaining 2.
    let sent_batch1 = service
        .dispatch_with_subagent_updates(make_intent(user_prompt.clone()), |intent| {
            Ok::<_, ()>(intent.command.prompt.text.as_str().to_owned())
        })
        .unwrap();
    assert!(sent_batch1.contains("Sub-agent updates:"));
    assert!(sent_batch1.contains(&cap_children[0]));
    assert_eq!(capped_rows(), 1, "2 children still pending after batch 1");

    // N6 batch 2: next successful send attaches & commits remaining 2 children and retires capped row.
    let sent_batch2 = service
        .dispatch_with_subagent_updates(make_intent(user_prompt.clone()), |intent| {
            Ok::<_, ()>(intent.command.prompt.text.as_str().to_owned())
        })
        .unwrap();
    assert!(sent_batch2.contains(&cap_children[9]));
    assert_eq!(capped_rows(), 0, "capped row retired once all 10 delivered");
    let sent_batch3 = service
        .dispatch_with_subagent_updates(make_intent(user_prompt), |intent| {
            Ok::<_, ()>(intent.command.prompt.text.as_str().to_owned())
        })
        .unwrap();
    assert_eq!(sent_batch3, "Continue working");
    service.delegation().shutdown();

    handle.shutdown();
    let _ = sup_task.await;
}

#[tokio::test]
async fn sage_agents_v2_wait_notify_h4_cancel_cascade_watchdog_and_restart_h1() {
    let (dir, db, project) = open_test_db("sage-agents-v2-lifecycle");
    let parent = new_chat(&db, &project);
    seed_session(&db, &project, &parent, "s-p", "codex", "gpt-6.1-sol", false);

    let runner = Arc::new(RecordingRunner::new());
    let (supervisor, handle) = DelegationSupervisor::new(db.clone(), Some(runner.clone()), None);
    handle.set_spawn_approval_required(false);
    let sup_task = tokio::spawn(supervisor.run());

    let mk = |title: &str, wait_reason: Option<WaitReason>| {
        let sage_workbench_store::CreateSubthreadOutcome::Created(c) = create_delegated_subthread(
            &db,
            CreateSubthreadInput {
                project_id: &project,
                parent_chat_id: &parent,
                parent_turn_id: None,
                title,
                initial_prompt: "Run lifecycle task",
                role: "research",
                binding_id: Some("codex"),
                model_id: Some("gpt-6.1-sol"),
                effort: None,
                access_mode: "readOnly",
                workspace_mode: WorkspaceMode::ReadOnly,
                wake_mode: WakeMode::Always,
                wait_reason,
                client_request: None,
            },
            |_| "{}".into(),
        )
        .unwrap() else {
            panic!("expected Created");
        };
        c.child_chat_id
    };

    // 1. Zero-polling wait returns on Notify when child settles (zero wall-clock sleeps).
    let c_wait = mk("Wait target", None);
    seed_session(
        &db,
        &project,
        &c_wait,
        "s-cw",
        "codex",
        "gpt-6.1-sol",
        false,
    );
    seed_turn(&db, &project, &c_wait, "s-cw", "t-cw", 0, "i-cw", "running");
    handle.notify_turn_notice(project.clone(), c_wait.clone());
    handle.sync().await;

    let h_wait = handle.clone();
    let p_wait = project.clone();
    let par_wait = parent.clone();
    let cw_clone = c_wait.clone();
    let waiter = tokio::spawn(async move {
        h_wait
            .wait_for(
                &p_wait,
                &par_wait,
                &WaitArgs {
                    subthread_ids: Some(vec![cw_clone]),
                    wait_for: Some("any".into()),
                    until: Some("settled".into()),
                    timeout_secs: Some(30),
                },
                Arc::new(WaitCancelToken::new()),
            )
            .await
            .unwrap()
    });
    tokio::task::yield_now().await;

    db.write_connection()
        .unwrap()
        .execute(
            "UPDATE turns SET state='completed', terminal_at=20 WHERE id='t-cw'",
            [],
        )
        .unwrap();
    handle.notify_turn_notice(project.clone(), c_wait.clone());
    let wait_res = waiter.await.unwrap();
    assert!(!wait_res.timed_out);
    assert_eq!(wait_res.subthreads[0].state, SubthreadState::Completed);

    // 2. Hardening H4 + N2: latched WaitCancelToken cancels immediately even if signalled before wait_for starts.
    let c_disc = mk("Disconnect target", None);
    let disconnect = Arc::new(WaitCancelToken::new());
    disconnect.cancel();
    let pre_cancelled = handle
        .wait_for(
            &project,
            &parent,
            &WaitArgs {
                subthread_ids: Some(vec![c_disc.clone()]),
                wait_for: Some("all".into()),
                until: Some("settled".into()),
                timeout_secs: Some(30),
            },
            disconnect,
        )
        .await
        .unwrap();
    assert!(pre_cancelled.timed_out);

    // Drain c_wait's pending wake first so we measure F7 cancel_descendants strictly at 0 wakes.
    handle.sync().await;
    handle.advance_clock(WAKE_BATCH_WINDOW).await;

    // 3. F7 cancel_descendants stops active child with parentStopped and causes STRICTLY 0 wakes.
    let before_wakes = runner.started.lock().unwrap().len();
    let before_steers = runner.steered.lock().unwrap().len();
    let cancelled = handle
        .cancel_descendants(project.clone(), parent.clone(), "parentStopped".into())
        .await;
    assert!(cancelled.contains(&c_disc));
    handle.advance_clock(WAKE_BATCH_WINDOW).await;
    assert_eq!(
        get_delegated_subthread(&db, &project, &c_disc)
            .unwrap()
            .unwrap()
            .state,
        SubthreadState::Cancelled
    );
    assert!(
        runner
            .cancelled
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.chat_id == c_disc)
    );
    assert_eq!(
        runner.started.lock().unwrap().len(),
        before_wakes,
        "F7 cancel_descendants must trigger strictly 0 parent wakes"
    );
    assert_eq!(runner.steered.lock().unwrap().len(), before_steers);

    // 4. Stall watchdog (H2 progress flush throttle, 120s notice, pause on waiting, 600s/1800s timeout).
    let mut wd = WatchdogTracker::default();
    let t0 = tokio::time::Instant::now();
    wd.track_running(&project, "wd-1", false, t0);
    assert!(!wd.record_progress(&project, "wd-1", false, t0 + Duration::from_secs(5)));
    assert!(wd.record_progress(&project, "wd-1", false, t0 + Duration::from_secs(16)));
    let stalled_actions = wd.poll_expired(t0 + Duration::from_secs(137));
    assert_eq!(stalled_actions.len(), 1);
    assert_eq!(stalled_actions[0].kind, WatchdogActionKind::MarkStalled);
    assert!(wd.is_stalled("wd-1"));
    wd.pause_waiting("wd-1");
    assert!(wd.poll_expired(t0 + Duration::from_secs(900)).is_empty());
    wd.track_running(&project, "wd-1", false, t0 + Duration::from_secs(900));
    let _ = wd.poll_expired(t0 + Duration::from_secs(1021));
    let timeout_actions = wd.poll_expired(t0 + Duration::from_secs(1501));
    assert_eq!(timeout_actions.len(), 1);
    assert_eq!(timeout_actions[0].kind, WatchdogActionKind::Timeout);

    // 5. Startup reconcile + Hardening H1 (crash window between start_turn and mark_wake_accepted).
    let c_run = mk("In-flight on restart", None);
    let _ = transition_subthread_state(
        &db,
        TransitionRequest {
            project_id: &project,
            child_chat_id: &c_run,
            allowed_from: &[SubthreadState::Queued],
            to_state: SubthreadState::Running,
            state_reason: None,
            wait_reason: None,
            increment_settle_generation: false,
            progress_at_ms: Some(10),
        },
    )
    .unwrap();
    let c_unapproved = mk("Unapproved card", Some(WaitReason::SpawnApproval));
    let c_approved = mk("Approved queued", None);

    // Simulate H1 crash window: wake offered AND parent turn row exists with client_intent_id = wake_id.
    let sage_workbench_store::OfferWakeOutcome::Offered { wake_id, .. } = offer_wake(
        &db,
        &project,
        &parent,
        &parent,
        &[sage_workbench_store::ChildGenerationRef {
            child_chat_id: c_wait.clone(),
            generation: 1,
        }],
        WakeDeliveryMode::StartedTurn,
        None,
    )
    .unwrap() else {
        panic!("expected Offered");
    };
    seed_turn(
        &db,
        &project,
        &parent,
        "s-p",
        "t-p-wake",
        0,
        &wake_id,
        "completed",
    );

    handle.shutdown();
    let _ = sup_task.await;
    drop(db);

    // Reopen DB (simulated restart) and run reconcile.
    let db2 = open_migrated_database(
        &dir.join("sage.db"),
        DatabaseOptions {
            reader_busy_timeout: Duration::from_millis(500),
            storage_limits: StorageLimits::production(),
        },
    )
    .unwrap();
    let report = sage_workbench_store::reconcile_delegation_on_startup(&db2, |_| false).unwrap();
    assert!(
        report.accepted_from_turn_h1.contains(&wake_id),
        "H1 failed: {report:?}"
    );
    assert!(report.failed_app_closed.contains(&c_run));
    assert!(report.cancelled_unapproved.contains(&c_unapproved));
    assert!(
        report
            .redispatch_queued
            .iter()
            .any(|c| c.child_chat_id == c_approved && c.initial_prompt == "Run lifecycle task")
    );

    // Verify missing parent binding marks child orphaned.
    let report_missing =
        sage_workbench_store::reconcile_delegation_on_startup(&db2, |b| b == "codex").unwrap();
    assert!(!report_missing.orphaned.is_empty());
    assert_eq!(
        get_delegated_subthread(&db2, &project, &c_run)
            .unwrap()
            .unwrap()
            .state,
        SubthreadState::Orphaned
    );
}

#[test]
fn sage_agents_tcp_transport_handles_nine_sequential_reconnects_and_clean_stop() {
    let host = AgentsMcpTcpHost::bind().unwrap();
    let addr = host.addr().to_owned();
    let token = host.token().to_owned();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_handle = host.stop_handle(Arc::clone(&stop));
    let serve_handle = stop_handle.clone();
    let server = Arc::new(AgentsMcpServer::new(Arc::new(StubAgentsPort)));
    let thread = std::thread::spawn(move || host.serve_with_handle(server, serve_handle, || true));

    // Bad-token rejection (1-bit-flipped & wrong-length) and 2 s pre-auth timeout parity.
    let closed = |res: &std::io::Result<usize>| {
        use std::io::ErrorKind as EK;
        matches!(res, Ok(0))
            || matches!(res, Err(e) if matches!(e.kind(), EK::ConnectionReset | EK::ConnectionAborted | EK::BrokenPipe))
    };
    let mut flipped = token.clone().into_bytes();
    flipped[0] ^= 1;
    for bad in [
        String::from_utf8_lossy(&flipped).into_owned(),
        "short".into(),
    ] {
        let t0 = std::time::Instant::now();
        let mut s = TcpStream::connect(&addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = write!(
            s,
            "{bad}\n{{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"ping\"}}\n"
        );
        let res = BufReader::new(s).read_line(&mut String::new());
        let dt = t0.elapsed();
        assert!(
            closed(&res) && dt < Duration::from_secs(2),
            "bad-token peer must close immediately (res={res:?}, dt={dt:?})"
        );
    }
    let t0 = std::time::Instant::now();
    let idle = TcpStream::connect(&addr).unwrap();
    idle.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let idle_res = BufReader::new(idle).read_line(&mut String::new());
    let dt = t0.elapsed();
    assert!(
        closed(&idle_res) && dt >= Duration::from_millis(1500) && dt <= Duration::from_secs(4),
        "agents MCP pre-auth timeout must close on 2 s deadline (res={idle_res:?}, dt={dt:?})"
    );

    // Regression for lifetime-8 cap bug: 9 sequential connect/close cycles all succeed.
    for i in 1..=9 {
        let mut stream = TcpStream::connect(&addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        writeln!(stream, "{token}").unwrap();
        writeln!(
            stream,
            "{{\"jsonrpc\":\"2.0\",\"id\":{i},\"method\":\"ping\"}}"
        )
        .unwrap();
        stream.flush().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let n = reader.read_line(&mut line).unwrap();
        assert!(n > 0, "cycle {i} got EOF");
        let parsed: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed["id"], i);
        assert_eq!(parsed["result"], json!({}));
    }

    stop_handle.stop();
    thread.join().unwrap();
}

struct NoopNotificationSink;

impl NotificationSink for NoopNotificationSink {
    fn publish<'a>(
        &'a self,
        _event: sage_acp_core::ProjectionChangedV1,
    ) -> NotificationSinkFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

struct EmptyCatalog;

impl HarnessCatalogRestore for EmptyCatalog {
    fn definitions(&self) -> Vec<HarnessDefinition> {
        Vec::new()
    }
    fn restore_binding(&self, binding_id: &str, _: &mut Vec<HarnessDefinition>) -> String {
        binding_id.to_owned()
    }
    fn harness_serving_binding(&self, _: &str) -> Option<String> {
        None
    }
    fn preferred_available_harness_id(&self, _: &[HarnessDefinition]) -> Option<String> {
        None
    }
}

#[test]
fn agents_mcp_fails_closed_without_child_runner_and_attaches_with_runner() {
    let (_dir, db, project) = open_test_db("sage-agents-f1-fail-closed");
    let chat = new_chat(&db, &project);
    seed_session(&db, &project, &chat, "s-f1", "codex", "gpt-6.1-sol", false);

    let service = AcpService::new_with_notification_sink_and_registry(
        db.clone(),
        Arc::new(NoopNotificationSink),
        Arc::new(BindingRegistry::default()),
        ServiceHostConfig::default(),
    )
    .unwrap();
    service.enable_agents_mcp();

    let owner = make_owner(&project, &chat, "s-f1");
    let access_fn = Arc::new(|| SessionAccessMode::ReadOnly);

    // F1: with NO ChildRunner attached, try_attach_agents_mcp MUST fail closed
    // (returns None, pushes zero MCP server descriptors, binds zero listener).
    let mut admission_empty = McpAdmission::default();
    let guard_none = service.try_attach_agents_mcp(&owner, access_fn.clone(), &mut admission_empty);
    assert!(guard_none.is_none());
    assert!(admission_empty.wire().is_empty());

    // Once a live ChildRunner is attached, sage-agents attaches and binds cleanly.
    service.set_child_runner(Arc::new(RecordingRunner::new()));
    let mut admission_live = McpAdmission::default();
    let guard_some = service.try_attach_agents_mcp(&owner, access_fn, &mut admission_live);
    assert!(guard_some.is_some());
    assert_eq!(admission_live.wire().len(), 1);
    assert_eq!(admission_live.wire()[0]["name"], AGENTS_MCP_SERVER_NAME);

    // F3: dropping the uncommitted guard immediately stops its listener.
    let addr = admission_live.wire()[0]["env"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "SAGE_AGENTS_MCP_ADDR")
        .unwrap()["value"]
        .as_str()
        .unwrap()
        .to_owned();
    drop(guard_some);
    let mut closed = false;
    for _ in 0..40 {
        if TcpStream::connect(&addr).is_err() {
            closed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(closed, "listener socket must close when guard drops");
    service.delegation().shutdown();
}

#[tokio::test]
async fn h2_streaming_progress_via_observer_resets_watchdog_and_respects_tool_budget() {
    let (_dir, db, project) = open_test_db("sage-agents-f2-h2-progress");
    let parent = new_chat(&db, &project);
    seed_session(&db, &project, &parent, "s-p", "codex", "gpt-6.1-sol", false);

    let runner = Arc::new(RecordingRunner::new());
    let (supervisor, handle) = DelegationSupervisor::new(db.clone(), Some(runner.clone()), None);
    handle.set_spawn_approval_required(false);
    let sup_task = tokio::spawn(supervisor.run());
    // R1 + N3: use the REAL production 5-second throttle observer with zero bypass.
    let observer = Arc::new(DelegationObserver::new(
        Arc::new(NoopNotificationSink),
        handle.clone(),
    ));
    let notifier = ProjectionNotifier::start(Arc::clone(&observer) as Arc<dyn NotificationSink>);

    let mk_child = |title: &str| {
        let sage_workbench_store::CreateSubthreadOutcome::Created(c) = create_delegated_subthread(
            &db,
            CreateSubthreadInput {
                project_id: &project,
                parent_chat_id: &parent,
                parent_turn_id: None,
                title,
                initial_prompt: "Run cargo test",
                role: "build",
                binding_id: Some("codex"),
                model_id: Some("gpt-6.1-sol"),
                effort: None,
                access_mode: "readOnly",
                workspace_mode: WorkspaceMode::ReadOnly,
                wake_mode: WakeMode::Always,
                wait_reason: None,
                client_request: None,
            },
            |_| "{}".into(),
        )
        .unwrap() else {
            panic!("expected Created");
        };
        c.child_chat_id
    };

    let child = mk_child("Long build");
    seed_session(&db, &project, &child, "s-c", "codex", "gpt-6.1-sol", false);
    seed_turn(&db, &project, &child, "s-c", "t-c", 0, "i-c", "running");
    handle.notify_turn_notice(project.clone(), child.clone());
    handle.sync().await;
    assert!(handle.is_tracked_active_child(&child));

    let make_event = |cid: &str, sid: &str, rev: u64| sage_acp_core::ProjectionChangedV1 {
        project_id: SageProjectId::parse(&project).unwrap(),
        chat_id: SageChatId::parse(cid).unwrap(),
        session_id: SageAgentSessionId::parse(sid).unwrap(),
        projection_revision: ProjectionRevision::new(rev).unwrap(),
        child_projection_epoch: 0,
    };

    // N3: 20 rapid streaming commits within < 5 s MUST be throttled to strictly 1 forward.
    for rev in 1..=20 {
        notifier
            .publish_committed(make_event(&child, "s-c", rev))
            .unwrap();
    }
    handle.sync().await;
    assert_eq!(
        observer.forwarded_progress_count(),
        1,
        "5s throttle must collapse 20 rapid commits into 1 forward"
    );

    // Stream progress every 300 s (> 5 s throttle) up to 900 s (15 min > 600 s model timeout).
    for rev in 21..=23 {
        handle.advance_clock(Duration::from_secs(300)).await;
        notifier
            .publish_committed(make_event(&child, "s-c", rev))
            .unwrap();
        handle.sync().await;
        let row = get_delegated_subthread(&db, &project, &child)
            .unwrap()
            .unwrap();
        assert_eq!(row.state, SubthreadState::Running);
        assert!(!handle.is_stalled(&child));
    }
    let count_before_tool = observer.forwarded_progress_count();
    assert_eq!(count_before_tool, 4);

    // R1: switch turn into waitingTool IMMEDIATELY (< 5 s after rev 23, so the observer
    // 5 s throttle DROPS rev 24!). Going silent for 700 s MUST still honor the 30-min
    // tool budget and keep the child Running.
    db.write_connection()
        .unwrap()
        .execute("UPDATE turns SET state='waitingTool' WHERE id='t-c'", [])
        .unwrap();
    notifier
        .publish_committed(make_event(&child, "s-c", 24))
        .unwrap();
    handle.sync().await;
    assert_eq!(
        observer.forwarded_progress_count(),
        count_before_tool,
        "rev 24 must be dropped by real 5 s throttle to exercise R1 recovery"
    );
    handle.advance_clock(Duration::from_secs(700)).await;
    assert_eq!(
        get_delegated_subthread(&db, &project, &child)
            .unwrap()
            .unwrap()
            .state,
        SubthreadState::Running,
        "R1: throttled waitingTool transition must still get 30-min tool budget"
    );

    // Exceeding 1800 s tool silence times out and cancels via runner.
    handle.advance_clock(Duration::from_secs(1_150)).await;
    assert_eq!(
        get_delegated_subthread(&db, &project, &child)
            .unwrap()
            .unwrap()
            .state,
        SubthreadState::TimedOut
    );
    assert!(
        runner
            .cancelled
            .lock()
            .unwrap()
            .iter()
            .any(|owner| owner.chat_id == child)
    );

    // R1 reverse: child enters waitingTool (forwarded), then returns to running within < 5 s
    // (dropped by 5 s throttle) and stalls -> MUST time out at 10-min model budget (605 s).
    let child2 = mk_child("Tool then stuck model");
    seed_session(
        &db,
        &project,
        &child2,
        "s-c2",
        "codex",
        "gpt-6.1-sol",
        false,
    );
    seed_turn(
        &db,
        &project,
        &child2,
        "s-c2",
        "t-c2",
        0,
        "i-c2",
        "waitingTool",
    );
    handle.notify_turn_notice(project.clone(), child2.clone());
    handle.sync().await;
    notifier
        .publish_committed(make_event(&child2, "s-c2", 1))
        .unwrap();
    handle.sync().await;
    db.write_connection()
        .unwrap()
        .execute("UPDATE turns SET state='running' WHERE id='t-c2'", [])
        .unwrap();
    notifier
        .publish_committed(make_event(&child2, "s-c2", 2))
        .unwrap();
    handle.sync().await;
    handle.advance_clock(Duration::from_secs(605)).await;
    assert_eq!(
        get_delegated_subthread(&db, &project, &child2)
            .unwrap()
            .unwrap()
            .state,
        SubthreadState::TimedOut,
        "R1 reverse: throttled waitingTool->running transition must revert to 10-min model budget"
    );

    notifier.shutdown().await;
    handle.shutdown();
    let _ = sup_task.await;
}

#[test]
fn tcp_transport_real_disconnect_cancels_wait_and_stop_joins_cleanly() {
    let (_dir, db, project) = open_test_db("sage-agents-f4-real-disconnect");
    let parent = new_chat(&db, &project);
    seed_session(&db, &project, &parent, "s-p", "codex", "gpt-6.1-sol", false);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let runner = Arc::new(RecordingRunner::new());
    let (supervisor, handle) = DelegationSupervisor::new(db.clone(), Some(runner.clone()), None);
    handle.set_spawn_approval_required(false);
    let _sup = rt.spawn(supervisor.run());

    let port = Arc::new(ServiceAgentsPort::new(
        db.clone(),
        make_owner(&project, &parent, "s-p"),
        handle.clone(),
        Arc::new(|| SessionAccessMode::ReadOnly),
        Arc::new(|| true),
        rt.handle().clone(),
    ));
    let server = Arc::new(AgentsMcpServer::new(port));
    let spawn = call_agent_tool(
        &server,
        "sage_spawn_subthread",
        json!({ "title": "Blocking child", "prompt": "Wait forever", "harnessId": "codex" }),
    );
    let child_id = spawn["result"]["structuredContent"]["subthread"]["subthreadId"]
        .as_str()
        .unwrap()
        .to_owned();
    rt.block_on(handle.sync());

    let host = AgentsMcpTcpHost::bind().unwrap();
    let addr = host.addr().to_owned();
    let token = host.token().to_owned();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_handle = host.stop_handle(Arc::clone(&stop));
    let serve_handle = stop_handle.clone();
    let server_thread =
        std::thread::spawn(move || host.serve_with_handle(server, serve_handle, || true));

    // Open a real TCP connection and issue a 30-second sage_wait_subthread.
    let mut client = TcpStream::connect(&addr).unwrap();
    writeln!(client, "{token}").unwrap();
    writeln!(
        client,
        "{}",
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "sage_wait_subthread",
                "arguments": { "subthreadIds": [child_id], "timeoutSecs": 30 }
            }
        })
    )
    .unwrap();
    client.flush().unwrap();

    // Wait until the server registers the waiter on the supervisor.
    assert!(
        waits_for_subthread(&handle),
        "server never entered wait_for"
    );

    // Drop the real TCP client socket (peer EOF): H4 watcher MUST cancel the 30s wait promptly.
    let started = std::time::Instant::now();
    drop(client);
    let mut released = false;
    for _ in 0..200 {
        if handle.waiter_count() == 0 {
            released = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(released, "real TCP disconnect did not cancel wait");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "disconnect cancellation took too long: {:?}",
        started.elapsed()
    );

    // N2: a non-cancel ping sent mid-wait MUST be queued without cancelling the wait,
    // while a matching notifications/cancelled (even coalesced in the same TCP write)
    // releases the wait promptly and preserves framing for subsequent calls.
    let mut cancel_client = TcpStream::connect(&addr).unwrap();
    cancel_client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    writeln!(cancel_client, "{token}").unwrap();
    writeln!(
        cancel_client,
        "{}",
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "sage_wait_subthread",
                "arguments": { "subthreadIds": [&child_id], "timeoutSecs": 30 }
            }
        })
    )
    .unwrap();
    cancel_client.flush().unwrap();
    assert!(waits_for_subthread(&handle), "second wait never registered");
    // Send a non-cancel ping mid-wait: waiter MUST stay active!
    writeln!(
        cancel_client,
        "{}",
        json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" })
    )
    .unwrap();
    cancel_client.flush().unwrap();
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(
        handle.waiter_count(),
        1,
        "non-cancel ping must NOT prematurely end sage_wait_subthread"
    );

    // Now send matching notifications/cancelled -> wait releases promptly and queued ping is answered.
    let cancel_start = std::time::Instant::now();
    writeln!(
        cancel_client,
        "{}",
        json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 2 } })
    )
    .unwrap();
    cancel_client.flush().unwrap();
    let mut cancel_reader = BufReader::new(cancel_client);
    let mut line_a = String::new();
    let mut line_b = String::new();
    assert!(cancel_reader.read_line(&mut line_a).unwrap() > 0);
    assert!(cancel_reader.read_line(&mut line_b).unwrap() > 0);
    assert!(
        cancel_start.elapsed() < Duration::from_secs(3),
        "mid-wait cancel took too long: {:?}",
        cancel_start.elapsed()
    );
    let replies = [
        serde_json::from_str::<Value>(&line_a).unwrap(),
        serde_json::from_str::<Value>(&line_b).unwrap(),
    ];
    let wait_reply = replies
        .iter()
        .find(|v| v["id"] == 2)
        .expect("wait reply id 2");
    assert_eq!(wait_reply["result"]["structuredContent"]["timedOut"], true);
    let ping_reply = replies
        .iter()
        .find(|v| v["id"] == 3)
        .expect("ping reply id 3");
    assert_eq!(ping_reply["result"], json!({}));

    // N2 coalesced same-segment cancel (BufReader buffer + pre-select latch):
    let mut burst_client = TcpStream::connect(&addr).unwrap();
    burst_client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let coalesced = format!(
        "{token}\n{}\n{}\n{}\n",
        json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "sage_wait_subthread",
                "arguments": { "subthreadIds": [&child_id], "timeoutSecs": 30 }
            }
        }),
        json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 20 } }),
        json!({ "jsonrpc": "2.0", "id": 21, "method": "ping" }),
    );
    let burst_start = std::time::Instant::now();
    burst_client.write_all(coalesced.as_bytes()).unwrap();
    burst_client.flush().unwrap();
    let mut burst_reader = BufReader::new(burst_client);
    let mut b_a = String::new();
    let mut b_b = String::new();
    assert!(burst_reader.read_line(&mut b_a).unwrap() > 0);
    assert!(burst_reader.read_line(&mut b_b).unwrap() > 0);
    assert!(burst_start.elapsed() < Duration::from_secs(3));
    let burst_replies = [
        serde_json::from_str::<Value>(&b_a).unwrap(),
        serde_json::from_str::<Value>(&b_b).unwrap(),
    ];
    let bw = burst_replies
        .iter()
        .find(|v| v["id"] == 20)
        .expect("burst wait reply 20");
    assert_eq!(bw["result"]["structuredContent"]["timedOut"], true);
    let bp = burst_replies
        .iter()
        .find(|v| v["id"] == 21)
        .expect("burst ping reply 21");
    assert_eq!(bp["result"], json!({}));

    // F3: stopping the host wakes accept and joins the listener thread cleanly.
    stop_handle.stop();
    server_thread.join().unwrap();
    handle.shutdown();
}

#[tokio::test]
async fn default_wait_ignores_already_settled_sibling_and_cleans_waiters() {
    let (_dir, db, project) = open_test_db("sage-agents-f5-default-wait");
    let parent = new_chat(&db, &project);
    seed_session(&db, &project, &parent, "s-p", "codex", "gpt-6.1-sol", false);

    let runner = Arc::new(RecordingRunner::new());
    let (supervisor, handle) = DelegationSupervisor::new(db.clone(), Some(runner.clone()), None);
    handle.set_spawn_approval_required(false);
    let sup_task = tokio::spawn(supervisor.run());

    let mk = |title: &str| {
        let sage_workbench_store::CreateSubthreadOutcome::Created(c) = create_delegated_subthread(
            &db,
            CreateSubthreadInput {
                project_id: &project,
                parent_chat_id: &parent,
                parent_turn_id: None,
                title,
                initial_prompt: "Work",
                role: "review",
                binding_id: Some("codex"),
                model_id: Some("gpt-6.1-sol"),
                effort: None,
                access_mode: "readOnly",
                workspace_mode: WorkspaceMode::ReadOnly,
                wake_mode: WakeMode::Always,
                wait_reason: None,
                client_request: None,
            },
            |_| "{}".into(),
        )
        .unwrap() else {
            panic!("expected Created");
        };
        c.child_chat_id
    };

    // Child A already settled before default wait is called; Child B is still running.
    let child_a = mk("Settled sibling");
    let child_b = mk("Running sibling");
    let _ = transition_subthread_state(
        &db,
        TransitionRequest {
            project_id: &project,
            child_chat_id: &child_a,
            allowed_from: &[SubthreadState::Queued],
            to_state: SubthreadState::Completed,
            state_reason: None,
            wait_reason: None,
            increment_settle_generation: true,
            progress_at_ms: Some(10),
        },
    )
    .unwrap();
    seed_session(
        &db,
        &project,
        &child_b,
        "s-b",
        "codex",
        "gpt-6.1-sol",
        false,
    );
    seed_turn(&db, &project, &child_b, "s-b", "t-b", 0, "i-b", "running");
    handle.notify_turn_notice(project.clone(), child_b.clone());
    handle.sync().await;

    let h_wait = handle.clone();
    let p_wait = project.clone();
    let par_wait = parent.clone();
    let waiter = tokio::spawn(async move {
        h_wait
            .wait_for(
                &p_wait,
                &par_wait,
                &WaitArgs {
                    subthread_ids: None,
                    wait_for: Some("any".into()),
                    until: Some("settled".into()),
                    timeout_secs: Some(30),
                },
                Arc::new(WaitCancelToken::new()),
            )
            .await
            .unwrap()
    });
    tokio::task::yield_now().await;
    // F5: waiter MUST stay blocked waiting for child_b, NOT return immediately for child_a.
    assert!(!waiter.is_finished());
    assert_eq!(handle.waiter_count(), 1);

    db.write_connection()
        .unwrap()
        .execute(
            "UPDATE turns SET state='completed', terminal_at=40 WHERE id='t-b'",
            [],
        )
        .unwrap();
    handle.notify_turn_notice(project.clone(), child_b.clone());
    let res = waiter.await.unwrap();
    assert!(!res.timed_out);
    assert_eq!(res.subthreads.len(), 1);
    assert_eq!(res.subthreads[0].subthread_id, child_b);
    // P3-g: WaiterGuard removes the entry on return even before idle prune.
    assert_eq!(handle.waiter_count(), 0);

    handle.shutdown();
    let _ = sup_task.await;
}

#[test]
fn durable_initial_prompt_reconcile_parent_purge_and_send_contracts() {
    let (_dir, db, project) = open_test_db("sage-agents-f6-f8-p3de");
    let parent = new_chat(&db, &project);
    seed_session(&db, &project, &parent, "s-p", "codex", "gpt-6.1-sol", false);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let runner = Arc::new(RecordingRunner::new());
    let (supervisor, handle) = DelegationSupervisor::new(db.clone(), Some(runner.clone()), None);
    handle.set_spawn_approval_required(false);
    let _sup = rt.spawn(supervisor.run());

    // F6: an approved queued row persisted before a restart is re-dispatched with its
    // durable initial_prompt on reconcile_on_startup.
    let sage_workbench_store::CreateSubthreadOutcome::Created(q) = create_delegated_subthread(
        &db,
        CreateSubthreadInput {
            project_id: &project,
            parent_chat_id: &parent,
            parent_turn_id: None,
            title: "Recovered queued",
            initial_prompt: "Durable startup prompt",
            role: "review",
            binding_id: Some("codex"),
            model_id: Some("gpt-6.1-sol"),
            effort: None,
            access_mode: "ask",
            workspace_mode: WorkspaceMode::ReadOnly,
            wake_mode: WakeMode::Always,
            wait_reason: None,
            client_request: None,
        },
        |_| "{}".into(),
    )
    .unwrap() else {
        panic!("expected Created");
    };
    let report = rt
        .block_on(handle.reconcile_on_startup(std::collections::HashSet::new()))
        .unwrap();
    assert_eq!(report.redispatch_queued.len(), 1);
    assert_eq!(runner.started.lock().unwrap().len(), 1);
    assert_eq!(
        runner.started.lock().unwrap()[0].prompt,
        "Durable startup prompt"
    );
    // N8: deterministic intent id + idempotent CAS prevents duplicate first turns on re-dispatch.
    assert_eq!(
        runner.started.lock().unwrap()[0].client_intent_id,
        format!("spawn-{}", q.child_chat_id)
    );
    handle.dispatch_queued(
        project.clone(),
        q.child_chat_id.clone(),
        "Durable startup prompt".into(),
        SessionAccessMode::Ask,
    );
    rt.block_on(handle.sync());
    assert_eq!(
        runner.started.lock().unwrap().len(),
        1,
        "duplicate dispatch_queued must never start a second first turn"
    );
    assert_eq!(
        get_delegated_subthread(&db, &project, &q.child_chat_id)
            .unwrap()
            .unwrap()
            .state,
        SubthreadState::Starting
    );

    // P3-e: sending a queued follow-up to a child waiting for approval preserves Waiting(Approval).
    let _ = transition_subthread_state(
        &db,
        TransitionRequest {
            project_id: &project,
            child_chat_id: &q.child_chat_id,
            allowed_from: &[SubthreadState::Starting],
            to_state: SubthreadState::Waiting,
            state_reason: None,
            wait_reason: Some(WaitReason::Approval),
            increment_settle_generation: false,
            progress_at_ms: Some(50),
        },
    )
    .unwrap();
    let port = Arc::new(ServiceAgentsPort::new(
        db.clone(),
        make_owner(&project, &parent, "s-p"),
        handle.clone(),
        Arc::new(|| SessionAccessMode::Ask),
        Arc::new(|| true),
        rt.handle().clone(),
    ));
    let server = Arc::new(AgentsMcpServer::new(port));

    // P3-d: concurrent send calls with the same clientRequestId dispatch strictly once.
    let s_a = Arc::clone(&server);
    let s_b = Arc::clone(&server);
    let cid_a = q.child_chat_id.clone();
    let cid_b = q.child_chat_id.clone();
    let t1 = std::thread::spawn(move || {
        call_agent_tool(
            &s_a,
            "sage_message_subthread",
            json!({
                "clientRequestId": "send-dedupe-1",
                "subthreadId": cid_a,
                "prompt": "Follow up after approval",
                "delivery": "queue"
            }),
        )
    });
    let t2 = std::thread::spawn(move || {
        call_agent_tool(
            &s_b,
            "sage_message_subthread",
            json!({
                "clientRequestId": "send-dedupe-1",
                "subthreadId": cid_b,
                "prompt": "Follow up after approval",
                "delivery": "queue"
            }),
        )
    });
    let r1 = t1.join().unwrap();
    let r2 = t2.join().unwrap();
    assert_eq!(r1["result"]["isError"], false, "{r1}");
    assert_eq!(r2["result"]["isError"], false, "{r2}");
    assert_eq!(
        runner.queued.lock().unwrap().len(),
        1,
        "concurrent identical send must dispatch strictly once"
    );
    let replayed_count = [r1, r2]
        .iter()
        .filter(|r| r["result"]["structuredContent"]["replayed"] == true)
        .count();
    assert_eq!(replayed_count, 1);

    let after_send = get_delegated_subthread(&db, &project, &q.child_chat_id)
        .unwrap()
        .unwrap();
    assert_eq!(after_send.state, SubthreadState::Waiting);
    assert_eq!(after_send.wait_reason, Some(WaitReason::Approval));

    // F8: prepare_parent_chat_purge cancels live descendants via runner so archive+delete succeeds.
    use sage_workbench_store::ChatCreateStore;
    let snap = db
        .bootstrap_snapshot_with_catalog(&EmptyCatalog, &Default::default())
        .unwrap();
    let layout = ProjectLayoutRequest {
        project_id: project.clone(),
        tabs: snap.tabs,
        active_tab_id: snap.active_tab_id,
        selected_resource: snap.selected_resource,
        selected_root_id: snap.selected_root_id,
    };
    let _keep = db.create_chat_with_parent(&project, &layout, None).unwrap();
    let snap2 = db
        .bootstrap_snapshot_with_catalog(&EmptyCatalog, &Default::default())
        .unwrap();
    db.archive_chat(&ChatLifecycleRequest {
        project_id: project.clone(),
        chat_id: parent.clone(),
        current_layout: ProjectLayoutRequest {
            project_id: project.clone(),
            tabs: snap2.tabs,
            active_tab_id: snap2.active_tab_id,
            selected_resource: snap2.selected_resource,
            selected_root_id: snap2.selected_root_id,
        },
    })
    .unwrap();
    // Close parent's own session so delete_archived_chat checks only the active descendant (F8).
    {
        let conn = db.write_connection().unwrap();
        conn.execute(
            "UPDATE agent_sessions SET state='ready', residency='cold' WHERE id='s-p'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE session_runtime_epochs SET state='exited', terminal_at=60 WHERE session_id='s-p'",
            [],
        )
        .unwrap();
    }
    // N5: seed a real running turn on the child so prepare_parent_chat_purge + delete_archived_chat
    // is proven even while the child's turn row is still mid-turn in SQLite.
    seed_session(
        &db,
        &project,
        &q.child_chat_id,
        "s-child-live",
        "codex",
        "gpt-6.1-sol",
        false,
    );
    seed_turn(
        &db,
        &project,
        &q.child_chat_id,
        "s-child-live",
        "t-child-live",
        0,
        "i-child-live",
        "running",
    );
    let blocked = db.delete_archived_chat(&ChatDeleteRequest {
        project_id: project.clone(),
        chat_id: parent.clone(),
    });
    assert!(
        blocked
            .as_ref()
            .is_err_and(|e| e.to_string().contains("sub-agent")),
        "expected active sub-agent refusal, got {blocked:?}"
    );
    let cancelled = rt.block_on(handle.prepare_parent_chat_purge(project.clone(), parent.clone()));
    assert!(cancelled.contains(&q.child_chat_id));
    assert!(
        runner
            .cancelled
            .lock()
            .unwrap()
            .iter()
            .any(|owner| owner.chat_id == q.child_chat_id)
    );
    db.delete_archived_chat(&ChatDeleteRequest {
        project_id: project.clone(),
        chat_id: parent.clone(),
    })
    .unwrap();

    handle.shutdown();
}

#[test]
fn tcp_transport_s1_split_frame_and_s2_concurrent_requests_during_wait() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;

    let (_dir, db, project) = open_test_db("sage-agents-s1-s2");
    let parent = new_chat(&db, &project);
    seed_session(
        &db,
        &project,
        &parent,
        "s-p",
        "codex",
        "gpt-6.3-astra",
        false,
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let runner = Arc::new(RecordingRunner::new());
    let (supervisor, handle) = DelegationSupervisor::new(db.clone(), Some(runner), None);
    let _sup = rt.spawn(supervisor.run());

    let sage_workbench_store::CreateSubthreadOutcome::Created(child) = create_delegated_subthread(
        &db,
        CreateSubthreadInput {
            project_id: &project,
            parent_chat_id: &parent,
            parent_turn_id: None,
            title: "Long wait child",
            initial_prompt: "Work",
            role: "research",
            binding_id: Some("codex"),
            model_id: Some("gpt-6.3-astra"),
            effort: None,
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
            wake_mode: WakeMode::Always,
            wait_reason: None,
            client_request: None,
        },
        |_| "{}".into(),
    )
    .unwrap() else {
        panic!("expected Created");
    };
    let port = Arc::new(ServiceAgentsPort::new(
        db.clone(),
        make_owner(&project, &parent, "s-p"),
        handle.clone(),
        Arc::new(|| SessionAccessMode::Ask),
        Arc::new(|| true),
        rt.handle().clone(),
    ));
    let server = Arc::new(AgentsMcpServer::new(port));
    let host = AgentsMcpTcpHost::bind().unwrap();
    let addr = host.addr().to_owned();
    let token = host.token().to_owned();
    let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_handle = host.stop_handle(Arc::clone(&stop_flag));
    let serve_handle = stop_handle.clone();
    let server_thread = std::thread::spawn(move || {
        host.serve_with_handle(server, serve_handle, || true);
    });

    let mut writer = TcpStream::connect(&addr).unwrap();
    writer
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(writer.try_clone().unwrap());
    writeln!(writer, "{token}").unwrap();

    // Start a 30s wait on child (id = 1).
    writeln!(
        writer,
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"sage_wait_subthread","arguments":{{"subthreadIds":["{}"],"timeoutSecs":30}}}}}}"#,
        child.child_chat_id
    )
    .unwrap();
    writer.flush().unwrap();
    assert!(waits_for_subthread(&handle), "the wait never registered");

    // S1: write a ping frame in two TCP halves 100ms apart during the active wait.
    writer
        .write_all(br#"{"jsonrpc":"2.0","id":200,"meth"#)
        .unwrap();
    writer.flush().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    writer.write_all(b"od\":\"ping\"}\n").unwrap();
    writer.flush().unwrap();

    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let split_reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(
        split_reply["id"], 200,
        "S1 split frame must reply intact: {split_reply}"
    );
    assert!(split_reply["error"].is_null(), "{split_reply}");

    // S2/T1: send 32 parallel pings + 1 second concurrent wait during active wait #1.
    // Pings reply immediately; second wait queues cleanly and runs once wait #1 finishes.
    writeln!(
        writer,
        r#"{{"jsonrpc":"2.0","id":300,"method":"tools/call","params":{{"name":"sage_wait_subthread","arguments":{{"subthreadIds":["{}"],"timeoutSecs":1}}}}}}"#,
        child.child_chat_id
    )
    .unwrap();
    for i in 1..=32 {
        writeln!(
            writer,
            r#"{{"jsonrpc":"2.0","id":{},"method":"ping"}}"#,
            300 + i
        )
        .unwrap();
    }
    writer.flush().unwrap();

    let mut seen_ids = std::collections::HashSet::new();
    for _ in 0..32 {
        line.clear();
        reader.read_line(&mut line).unwrap();
        let val: Value = serde_json::from_str(&line).unwrap();
        seen_ids.insert(val["id"].as_i64().unwrap());
    }
    assert_eq!(
        seen_ids.len(),
        32,
        "S2: all 32 parallel pings during wait must receive immediate replies"
    );

    // Cancel wait #1 and confirm both wait #1 and queued wait #2 reply cleanly.
    writeln!(
        writer,
        r#"{{"jsonrpc":"2.0","method":"notifications/cancelled","params":{{"requestId":1}}}}"#
    )
    .unwrap();
    writer.flush().unwrap();
    let mut wait_replies = std::collections::HashMap::new();
    for _ in 0..2 {
        line.clear();
        reader.read_line(&mut line).unwrap();
        let val: Value = serde_json::from_str(&line).unwrap();
        wait_replies.insert(val["id"].as_i64().unwrap(), val);
    }
    assert_eq!(
        wait_replies[&1]["result"]["structuredContent"]["timedOut"],
        true
    );
    assert_eq!(
        wait_replies[&300]["result"]["structuredContent"]["timedOut"], true,
        "T1: queued second wait must execute and reply cleanly after wait #1 finishes"
    );

    drop(reader);
    drop(writer);
    stop_handle.stop();
    let _ = server_thread.join();
    handle.shutdown();
}

#[test]
fn f1_first_spawn_approval_and_shared_write_card_contract() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (_dir, db, project) = open_test_db("sage-agents-f1");
    let parent = new_chat(&db, &project);
    seed_session(
        &db,
        &project,
        &parent,
        "s-p",
        "claude-code",
        "claude-opus-5-5",
        false,
    );
    let mut runner = RecordingRunner::new();
    let mut native_codex = runner.harnesses[0].clone();
    native_codex.harness_id = "codex-app-server".into();
    runner.harnesses.push(native_codex);
    let runner = Arc::new(runner);
    let (supervisor, handle) = DelegationSupervisor::new(db.clone(), Some(runner.clone()), None);
    let _sup = rt.spawn(supervisor.run());
    let port = ServiceAgentsPort::new(
        db.clone(),
        make_owner(&project, &parent, "s-p"),
        handle.clone(),
        Arc::new(|| SessionAccessMode::AcceptEdits),
        Arc::new(|| true),
        rt.handle().clone(),
    );
    let try_spawn = |req_id: &str, title: &str, hid: &str, mid: &str, access: &str, ws: &str| {
        port.spawn_subthread(SpawnArgs {
            client_request_id: Some(req_id.into()),
            title: title.into(),
            prompt: "Work".into(),
            role: Some("research".into()),
            harness_id: Some(hid.into()),
            model_id: Some(mid.into()),
            effort: None,
            access_mode: Some(access.into()),
            workspace_mode: Some(ws.into()),
            wake: Some("always".into()),
        })
    };
    let spawn = |req_id: &str, title: &str, hid: &str, mid: &str, access: &str, ws: &str| {
        try_spawn(req_id, title, hid, mid, access, ws).unwrap()
    };

    let refused = try_spawn(
        "f1-0",
        "Codex edits",
        "codex-app-server",
        "gpt-6.1-sol",
        "acceptEdits",
        "shared",
    )
    .unwrap_err();
    assert!(
        refused
            .message
            .contains("can't use accessMode 'acceptEdits'")
    );

    // 1. First read-only spawn queues with WaitReason::SpawnApproval and starts 0 turns.
    let first = spawn(
        "f1-1",
        "First RO",
        "antigravity",
        "gemini-4-neon",
        "readOnly",
        "readOnly",
    );
    assert_eq!(
        (first.subthread.state, first.subthread.wait_reason),
        (SubthreadState::Queued, Some(WaitReason::SpawnApproval))
    );
    rt.block_on(handle.sync());
    assert!(runner.started.lock().unwrap().is_empty());

    // 2. "Allow for this chat" clears wait_reason and starts child; 3. 2nd RO dispatches immediately.
    assert!(
        rt.block_on(handle.approve_spawn(
            project.clone(),
            parent.clone(),
            first.subthread.subthread_id,
            true
        ))
        .unwrap()
    );
    rt.block_on(handle.sync());
    assert_eq!(runner.started.lock().unwrap().len(), 1);
    let second = spawn(
        "f1-2",
        "Second RO",
        "codex",
        "gpt-6.1-sol",
        "readOnly",
        "readOnly",
    );
    assert_eq!(second.subthread.wait_reason, None);
    rt.block_on(handle.sync());
    assert_eq!(runner.started.lock().unwrap().len(), 2);

    // 4. Shared-folder write ALWAYS requires approval; 5. Decline -> Cancelled / spawnDeclined.
    let sw = spawn(
        "f1-3",
        "Shared Writer",
        "claude-code",
        "claude-opus-5-5",
        "acceptEdits",
        "shared",
    );
    assert_eq!(sw.subthread.wait_reason, Some(WaitReason::SpawnApproval));
    rt.block_on(handle.sync());
    assert_eq!(runner.started.lock().unwrap().len(), 2);
    assert!(
        rt.block_on(handle.decline_spawn(
            project.clone(),
            parent,
            sw.subthread.subthread_id.clone()
        ))
        .unwrap()
    );
    let declined = get_delegated_subthread(&db, &project, &sw.subthread.subthread_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        (declined.state, declined.state_reason.as_deref()),
        (SubthreadState::Cancelled, Some("spawnDeclined"))
    );
    handle.shutdown();
}

#[test]
fn q2_child_queued_followup_fifo_drain_and_archive_contract() {
    use sage_acp_service::{ChatQueueStore as _, DurableQueuedPrompt, QueuedPromptStatus};
    struct DurableQueueRunner {
        db: Database,
        inner: RecordingRunner,
        fail_next_start: std::sync::atomic::AtomicBool,
    }
    impl ChildRunner for DurableQueueRunner {
        fn start_turn(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError> {
            if self
                .fail_next_start
                .swap(false, std::sync::atomic::Ordering::AcqRel)
            {
                return Err(RunnerError::LaunchFailed("simulated launch error".into()));
            }
            self.inner.start_turn(req)
        }
        fn steer(&self, req: ChildSteerRequest) -> Result<DispatchReceipt, RunnerError> {
            self.inner.steer(req)
        }
        fn cancel(&self, owner: ChildOwnerRef) -> Result<(), RunnerError> {
            self.inner.cancel(owner)
        }
        fn admitted_harnesses(&self) -> Vec<AdmittedHarness> {
            self.inner.admitted_harnesses()
        }
        fn enqueue(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError> {
            let pos = self
                .db
                .append_chat_queued_prompt(
                    &req.project_id,
                    &req.chat_id,
                    DurableQueuedPrompt {
                        id: req.client_intent_id.clone(),
                        text: req.prompt,
                        attached_context: Default::default(),
                        binding_id: req.binding_id.unwrap_or_else(|| "antigravity".into()),
                        model_id: req.model_id,
                        status: QueuedPromptStatus::Queued,
                    },
                )
                .map_err(|_| RunnerError::QueueFull)?;
            Ok(DispatchReceipt {
                receipt_id: req.client_intent_id,
                mode: DispatchMode::Queued,
                queue_position: Some(pos),
            })
        }
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (_dir, db, project) = open_test_db("sage-agents-q2");
    let parent = new_chat(&db, &project);
    seed_session(
        &db,
        &project,
        &parent,
        "s-p",
        "claude-code",
        "claude-opus-5-5",
        false,
    );
    let runner = Arc::new(DurableQueueRunner {
        db: db.clone(),
        inner: RecordingRunner::new(),
        fail_next_start: std::sync::atomic::AtomicBool::new(false),
    });
    let (supervisor, handle) = DelegationSupervisor::new(db.clone(), Some(runner.clone()), None);
    handle.set_spawn_approval_required(false);
    let _sup = rt.spawn(supervisor.run());
    let port = ServiceAgentsPort::new(
        db.clone(),
        make_owner(&project, &parent, "s-p"),
        handle.clone(),
        Arc::new(|| SessionAccessMode::ReadOnly),
        Arc::new(|| true),
        rt.handle().clone(),
    );
    let assert_queue_cleared = |cid: &str| {
        assert!(
            !db.project_chat_queued_prompts(&project)
                .unwrap()
                .contains_key(cid)
        );
        let rows: i64 = db
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM chat_queued_prompts WHERE project_id=?1 AND chat_id=?2",
                rusqlite::params![&project, cid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0);
        let snap = db
            .bootstrap_snapshot_with_catalog(&EmptyCatalog, &Default::default())
            .unwrap();
        let arch = db.archive_chat(&ChatLifecycleRequest {
            project_id: project.clone(),
            chat_id: cid.to_owned(),
            current_layout: ProjectLayoutRequest {
                project_id: project.clone(),
                tabs: snap.tabs,
                active_tab_id: snap.active_tab_id,
                selected_resource: snap.selected_resource,
                selected_root_id: snap.selected_root_id,
            },
        });
        assert!(!format!("{arch:?}").contains("queued prompts"), "{arch:?}");
    };
    let finish_turn = |cid: &str, tid: &str, ts: i64| {
        db.write_connection()
            .unwrap()
            .execute(
                "UPDATE turns SET state='completed', terminal_at=?1 WHERE id=?2",
                rusqlite::params![ts, tid],
            )
            .unwrap();
        handle.notify_turn_notice(project.clone(), cid.to_owned());
        rt.block_on(handle.sync());
    };

    // Spawn non-steering Antigravity child, mark turn 1 running, queue 2 follow-ups (auto + queue).
    let cid = port
        .spawn_subthread(SpawnArgs {
            client_request_id: Some("q2-s1".into()),
            title: "Neon Worker".into(),
            prompt: "Initial".into(),
            role: Some("research".into()),
            harness_id: Some("antigravity".into()),
            model_id: Some("gemini-4-neon".into()),
            effort: None,
            access_mode: Some("readOnly".into()),
            workspace_mode: Some("readOnly".into()),
            wake: Some("always".into()),
        })
        .unwrap()
        .subthread
        .subthread_id;
    rt.block_on(handle.sync());
    seed_session(
        &db,
        &project,
        &cid,
        "s-c",
        "antigravity",
        "gemini-4-neon",
        false,
    );
    seed_turn(&db, &project, &cid, "s-c", "t-c1", 1, "spawn-c", "running");
    handle.notify_turn_notice(project.clone(), cid.clone());
    rt.block_on(handle.sync());

    let m1 = port
        .message_subthread(MessageArgs {
            client_request_id: Some("q2-m1".into()),
            subthread_id: cid.clone(),
            prompt: "Follow-up 1".into(),
            delivery: Some("auto".into()),
        })
        .unwrap();
    let m2 = port
        .message_subthread(MessageArgs {
            client_request_id: Some("q2-m2".into()),
            subthread_id: cid.clone(),
            prompt: "Follow-up 2".into(),
            delivery: Some("queue".into()),
        })
        .unwrap();
    assert_eq!(
        (m1.receipt.mode.as_str(), m1.receipt.queue_position),
        ("queued", Some(1))
    );
    assert_eq!(
        (m2.receipt.mode.as_str(), m2.receipt.queue_position),
        ("queued", Some(2))
    );

    // Turn 1 completes -> Follow-up 1 drains FIFO; Turn 2 completes -> Follow-up 2 drains FIFO; Turn 3 settles.
    finish_turn(&cid, "t-c1", 20);
    assert_eq!(
        runner.inner.started.lock().unwrap().last().unwrap().prompt,
        "Follow-up 1"
    );
    assert_eq!(
        get_delegated_subthread(&db, &project, &cid)
            .unwrap()
            .unwrap()
            .state,
        SubthreadState::Starting
    );
    seed_turn(&db, &project, &cid, "s-c", "t-c2", 2, "fu-1", "running");
    handle.notify_turn_notice(project.clone(), cid.clone());
    rt.block_on(handle.sync());
    finish_turn(&cid, "t-c2", 30);
    assert_eq!(
        runner.inner.started.lock().unwrap().last().unwrap().prompt,
        "Follow-up 2"
    );
    seed_turn(&db, &project, &cid, "s-c", "t-c3", 3, "fu-2", "running");
    handle.notify_turn_notice(project.clone(), cid.clone());
    rt.block_on(handle.sync());
    finish_turn(&cid, "t-c3", 40);
    assert_eq!(
        get_delegated_subthread(&db, &project, &cid)
            .unwrap()
            .unwrap()
            .state,
        SubthreadState::Completed
    );
    assert_queue_cleared(&cid);

    let spawn_child = |req: &str, title: &str, wake: &str| {
        port.spawn_subthread(SpawnArgs {
            client_request_id: Some(req.into()),
            title: title.into(),
            prompt: "Start".into(),
            role: Some("research".into()),
            harness_id: Some("antigravity".into()),
            model_id: Some("gemini-4-neon".into()),
            effort: None,
            access_mode: Some("readOnly".into()),
            workspace_mode: Some("readOnly".into()),
            wake: Some(wake.into()),
        })
        .unwrap()
        .subthread
        .subthread_id
    };

    // Cancelling a busy child with a queued follow-up also clears chat_queued_prompts.
    let c2 = spawn_child("q2-s2", "Cancel Worker", "never");
    rt.block_on(handle.sync());
    seed_session(
        &db,
        &project,
        &c2,
        "s-c2",
        "antigravity",
        "gemini-4-neon",
        false,
    );
    seed_turn(
        &db, &project, &c2, "s-c2", "t-c2-1", 1, "spawn-c2", "running",
    );
    handle.notify_turn_notice(project.clone(), c2.clone());
    rt.block_on(handle.sync());
    port.message_subthread(MessageArgs {
        client_request_id: Some("q2-c2-m1".into()),
        subthread_id: c2.clone(),
        prompt: "Cleared on cancel".into(),
        delivery: Some("queue".into()),
    })
    .unwrap();
    port.cancel_subthread(CancelArgs {
        client_request_id: Some("q2-c2-c".into()),
        subthread_id: c2.clone(),
        cascade: Some(true),
    })
    .unwrap();
    assert_queue_cleared(&c2);

    // Q3: delivery="queue" to a child in Waiting(Input) dispatches immediately (no lost answer).
    let c3 = spawn_child("q3-s1", "Waiting Worker", "always");
    rt.block_on(handle.sync());
    seed_session(
        &db,
        &project,
        &c3,
        "s-c3",
        "antigravity",
        "gemini-4-neon",
        false,
    );
    seed_turn(
        &db,
        &project,
        &c3,
        "s-c3",
        "t-c3-1",
        1,
        "spawn-c3",
        "waitingUser",
    );
    handle.notify_turn_notice(project.clone(), c3.clone());
    rt.block_on(handle.sync());
    let wait_row = get_delegated_subthread(&db, &project, &c3)
        .unwrap()
        .unwrap();
    assert_eq!(
        (wait_row.state, wait_row.wait_reason),
        (SubthreadState::Waiting, Some(WaitReason::Input))
    );
    let q3_reply = port
        .message_subthread(MessageArgs {
            client_request_id: Some("q3-m1".into()),
            subthread_id: c3.clone(),
            prompt: "Answer to waiting child".into(),
            delivery: Some("queue".into()),
        })
        .unwrap();
    assert_eq!(q3_reply.receipt.mode.as_str(), "startedTurn");
    assert_eq!(
        runner.inner.started.lock().unwrap().last().unwrap().prompt,
        "Answer to waiting child"
    );
    assert_eq!(
        get_delegated_subthread(&db, &project, &c3)
            .unwrap()
            .unwrap()
            .state,
        SubthreadState::Running
    );

    // Q4: failed drain clears any remaining queued prompts so archiving the failed child works.
    db.write_connection()
        .unwrap()
        .execute(
            "UPDATE turns SET state='completed', terminal_at=50 WHERE id='t-c3-1'",
            [],
        )
        .unwrap();
    seed_turn(&db, &project, &c3, "s-c3", "t-c3-2", 2, "q3-run", "running");
    handle.notify_turn_notice(project.clone(), c3.clone());
    rt.block_on(handle.sync());
    for (req, prompt) in [
        ("q4-m1", "Drain fails on this"),
        ("q4-m2", "Must be cleared on drain failure"),
    ] {
        port.message_subthread(MessageArgs {
            client_request_id: Some(req.into()),
            subthread_id: c3.clone(),
            prompt: prompt.into(),
            delivery: Some("queue".into()),
        })
        .unwrap();
    }
    runner
        .fail_next_start
        .store(true, std::sync::atomic::Ordering::Release);
    finish_turn(&c3, "t-c3-2", 60);
    let failed_row = get_delegated_subthread(&db, &project, &c3)
        .unwrap()
        .unwrap();
    assert_eq!(
        (failed_row.state, failed_row.state_reason.as_deref()),
        (SubthreadState::Failed, Some("harnessExited"))
    );
    assert_queue_cleared(&c3);

    // QF1: queued follow-up added while awaiting F1 spawn approval is cleared if initial launch fails.
    handle.set_spawn_approval_required(true);
    let c4 = spawn_child("qf1-s1", "QF1 Worker", "always");
    port.message_subthread(MessageArgs {
        client_request_id: Some("qf1-m1".into()),
        subthread_id: c4.clone(),
        prompt: "Pre-queued before Allow".into(),
        delivery: Some("queue".into()),
    })
    .unwrap();
    runner
        .fail_next_start
        .store(true, std::sync::atomic::Ordering::Release);
    rt.block_on(handle.approve_spawn(project.clone(), parent.clone(), c4.clone(), false))
        .unwrap();
    rt.block_on(handle.sync());
    let qf1_row = get_delegated_subthread(&db, &project, &c4)
        .unwrap()
        .unwrap();
    assert_eq!(
        (qf1_row.state, qf1_row.state_reason.as_deref()),
        (SubthreadState::Failed, Some("harnessExited"))
    );
    assert_queue_cleared(&c4);
    handle.shutdown();
}
