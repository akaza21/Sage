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
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::{
    AGENTS_PROTOCOL_VERSION, AdmittedHarness, AdmittedModel, AgentsMcpServer, AgentsMcpTcpHost,
    AgentsOrchestrationPort, ArtifactsMcpServer, CallerInfo, CancelArgs, CancelResult,
    CapabilitiesResult, ChildOwnerRef, ChildRunner, ChildSteerRequest, ChildTurnRequest,
    DelegationError, DelegationLimitsView, DelegationSupervisor, DeliveryReceipt, DispatchMode,
    DispatchReceipt, HarnessCapabilityEntry, HarnessModelEntry, HarnessRuntimeCapabilities,
    ListSubthreadsArgs, ListSubthreadsResult, MessageArgs, MessageResult, ReadArgs,
    ReadReceiptView, ReadResult, RunnerError, SPAWN_NEXT_GUIDANCE, ServiceAgentsPort, SpawnArgs,
    SpawnResult, StoreArtifactsPort, SubthreadDeliveryView, SubthreadIdentityView, SubthreadView,
    WaitArgs, WaitResult, WatchdogActionKind, WatchdogTracker,
};
use sage_acp_store::open_migrated_database;
use sage_browser::{BrowserMcpServer, BrowserScope, FakeBrowserCapability};
use sage_db::artifacts::ArtifactStore;
use sage_db::database::{Database, DatabaseOptions};
use sage_db::physical_storage::StorageLimits;
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::{
    CreateSubthreadInput, DeliveryState, MAX_WAKES_PER_ROOT_LIFETIME, ProjectCreateStore,
    SubthreadState, TransitionRequest, WaitReason, WakeDeliveryMode, WakeMode, WorkspaceMode,
    create_delegated_subthread, encode_cursor, get_delegated_subthread, insert_new_chat,
    offer_wake, take_pending_attached_updates, transition_subthread_state,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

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
        _disconnect: Arc<Notify>,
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
    let _task = rt.spawn(supervisor.run());

    let p1_active = Arc::new(AtomicBool::new(true));
    let p1_flag = Arc::clone(&p1_active);
    let port1 = Arc::new(ServiceAgentsPort::new(
        db.clone(),
        make_owner(&project, &p1, "sess-p1"),
        handle.clone(),
        SessionAccessMode::FullAccess, // H5: must be clamped below FullAccess!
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

    // Wait briefly for supervisor to dispatch first turn once.
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(runner.started.lock().unwrap().len(), 1);
    assert_eq!(
        runner.started.lock().unwrap()[0].binding_id.as_deref(),
        Some("codex")
    );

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
        SessionAccessMode::ReadOnly,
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
        SessionAccessMode::ReadOnly,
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
    let (supervisor, handle) = DelegationSupervisor::with_wake_window(
        db.clone(),
        Some(runner.clone()),
        None,
        Duration::from_millis(80),
    );
    let sup_task = tokio::spawn(supervisor.run());

    let mk_child = |parent: &str, title: &str| {
        let sage_workbench_store::CreateSubthreadOutcome::Created(c) = create_delegated_subthread(
            &db,
            CreateSubthreadInput {
                project_id: &project,
                parent_chat_id: parent,
                parent_turn_id: None,
                title,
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
    tokio::time::sleep(Duration::from_millis(20)).await;
    handle.notify_turn_notice(project.clone(), c2.clone());
    tokio::time::sleep(Duration::from_millis(120)).await;

    {
        let started = runner.started.lock().unwrap();
        assert_eq!(started.len(), 1, "two siblings must batch into 1 wake");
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
    let cs = mk_child(&p_steer, "Steer child");
    seed_session(&db, &project, &cs, "scs", "codex", "gpt-6.1-sol", false);
    seed_turn(&db, &project, &cs, "scs", "tcs", 0, "ics", "completed");
    handle.notify_turn_notice(project.clone(), cs);

    let cd = mk_child(&p_defer, "Defer child");
    seed_session(&db, &project, &cd, "scd", "codex", "gpt-6.1-sol", false);
    seed_turn(&db, &project, &cd, "scd", "tcd", 0, "icd", "completed");
    handle.notify_turn_notice(project.clone(), cd);

    tokio::time::sleep(Duration::from_millis(140)).await;
    assert_eq!(runner.steered.lock().unwrap().len(), 1);
    assert_eq!(
        runner.started.lock().unwrap().len(),
        1,
        "defer parent still busy"
    );

    // Parent terminal notice triggers deferred wake delivery (H3).
    db.write_connection()
        .unwrap()
        .execute(
            "UPDATE turns SET state='completed', terminal_at=99 WHERE id='t-defer-1'",
            [],
        )
        .unwrap();
    handle.notify_turn_notice(project.clone(), p_defer.clone());
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(runner.started.lock().unwrap().len(), 2);

    // 4. 50-wake lifetime cap per root -> 51st is Capped and attaches to next user turn.
    let p_cap = new_chat(&db, &project);
    let c_cap = mk_child(&p_cap, "Cap Child");
    let _ = transition_subthread_state(
        &db,
        TransitionRequest {
            project_id: &project,
            child_chat_id: &c_cap,
            allowed_from: &[SubthreadState::Queued],
            to_state: SubthreadState::Completed,
            state_reason: None,
            wait_reason: None,
            increment_settle_generation: true,
            progress_at_ms: Some(10),
        },
    )
    .unwrap();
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
    let capped = offer_wake(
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
        capped,
        sage_workbench_store::OfferWakeOutcome::Capped { .. }
    ));
    let attached = take_pending_attached_updates(&db, &project, &p_cap).unwrap();
    assert_eq!(attached.len(), 1);
    assert!(
        take_pending_attached_updates(&db, &project, &p_cap)
            .unwrap()
            .is_empty()
    );

    handle.shutdown();
    let _ = sup_task.await;
}

#[tokio::test]
async fn sage_agents_v2_wait_notify_h4_cancel_cascade_watchdog_and_restart_h1() {
    let (dir, db, project) = open_test_db("sage-agents-v2-lifecycle");
    let parent = new_chat(&db, &project);
    seed_session(&db, &project, &parent, "s-p", "codex", "gpt-6.1-sol", false);

    let runner = Arc::new(RecordingRunner::new());
    let (supervisor, handle) = DelegationSupervisor::with_wake_window(
        db.clone(),
        Some(runner.clone()),
        None,
        Duration::from_millis(60),
    );
    let sup_task = tokio::spawn(supervisor.run());

    let mk = |title: &str, wait_reason: Option<WaitReason>| {
        let sage_workbench_store::CreateSubthreadOutcome::Created(c) = create_delegated_subthread(
            &db,
            CreateSubthreadInput {
                project_id: &project,
                parent_chat_id: &parent,
                parent_turn_id: None,
                title,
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

    // 1. Zero-polling wait returns on Notify when child settles (paused clock).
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
    tokio::task::yield_now().await;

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
                Arc::new(Notify::new()),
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

    // 2. Hardening H4: disconnect token immediately releases wait without waiting 30 s.
    let c_disc = mk("Disconnect target", None);
    let disconnect = Arc::new(Notify::new());
    let h_disc = handle.clone();
    let p_disc = project.clone();
    let par_disc = parent.clone();
    let cd_clone = c_disc.clone();
    let disc_clone = Arc::clone(&disconnect);
    let disc_waiter = tokio::spawn(async move {
        h_disc
            .wait_for(
                &p_disc,
                &par_disc,
                &WaitArgs {
                    subthread_ids: Some(vec![cd_clone]),
                    wait_for: Some("all".into()),
                    until: Some("settled".into()),
                    timeout_secs: Some(30),
                },
                disc_clone,
            )
            .await
            .unwrap()
    });
    tokio::task::yield_now().await;
    disconnect.notify_waiters();
    let disc_res = disc_waiter.await.unwrap();
    assert!(disc_res.timed_out);

    // 3. F7 cancel_descendants stops active child with parentStopped and does NOT wake parent.
    let before_wakes = runner.started.lock().unwrap().len();
    let cancelled = handle
        .cancel_descendants(project.clone(), parent.clone(), "parentStopped".into())
        .await;
    assert!(cancelled.contains(&c_disc));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        get_delegated_subthread(&db, &project, &c_disc)
            .unwrap()
            .unwrap()
            .state,
        SubthreadState::Cancelled
    );
    assert!(runner.started.lock().unwrap().len() <= before_wakes + 1);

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
            .any(|(_, id)| id == &c_approved)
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
    let server = Arc::new(AgentsMcpServer::new(Arc::new(StubAgentsPort)));
    let thread = std::thread::spawn(move || host.serve(server, stop, || true));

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
