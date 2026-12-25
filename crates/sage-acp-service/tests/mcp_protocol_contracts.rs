mod mcp_client;

use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use mcp_client::{McpClient, method, time_until_closed, tool_call};
use sage_acp_core::{AGENTS_MCP_SERVER_NAME, McpAdmission, McpEnv, McpServerDescriptor};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, ProjectionRevision, RuntimeEpoch, SageAgentSessionId,
    SageChatId, SageProjectId,
};
use sage_acp_protocol::intent::BindingId;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostPromptIntent, NotificationSink, NotificationSinkFuture};
use sage_acp_service::{
    AGENTS_PROTOCOL_VERSION, AcpService, AdmittedHarness, AdmittedModel, AgentsMcpServer,
    AgentsMcpTcpHost, ArtifactsMcpServer, BindingRegistry, ChatQueueStore as _, ChildOwnerRef,
    ChildRunner, ChildSteerRequest, ChildTurnRequest, DelegationHandle, DelegationObserver,
    DelegationSupervisor, DeliveryOutcome, DispatchMode, DispatchReceipt, DurableQueuedPrompt,
    QueuedPromptStatus, RunnerError, ServiceAgentsPort, ServiceHostConfig, StoreArtifactsPort,
    WAKE_BATCH_WINDOW, WaitArgs, WaitCancelToken, execute_parent_delivery,
    prepare_pending_subagent_updates,
};
use sage_acp_store::{PrepareTurnCommand, open_migrated_database};
use sage_browser::{BrowserMcpServer, BrowserScope, FakeBrowserCapability};
use sage_db::artifacts::ArtifactStore;
use sage_db::database::{Database, DatabaseOptions};
use sage_db::physical_storage::StorageLimits;
use sage_domain::chat::{ChatDeleteRequest, ChatLifecycleRequest, ProjectLayoutRequest};
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_test_support::temp_dir::TestTempDir;
use sage_workbench_store::{
    ArchivedChatDeleteStore, ChatArchiveStore, ChildGenerationRef, CreateSubthreadInput,
    CreateSubthreadOutcome, DelegatedSubthreadSummary, HarnessCatalogRestore,
    MAX_WAKES_PER_ROOT_LIFETIME, OfferWakeOutcome, ProjectCreateStore, SubthreadState,
    TransitionRequest, WaitReason, WakeDeliveryMode, WakeMode, WorkbenchStore, WorkspaceMode,
    create_delegated_subthread, encode_cursor, get_delegated_subthread, insert_new_chat,
    offer_wake, reconcile_delegation_on_startup, transition_subthread_state,
};
use serde_json::{Value, json};
use tokio::runtime::Runtime;

type AgentsServer = Arc<AgentsMcpServer<ServiceAgentsPort>>;

struct RecordingRunner {
    db: Database,
    started: Mutex<Vec<ChildTurnRequest>>,
    steered: Mutex<Vec<ChildSteerRequest>>,
    cancelled: Mutex<Vec<ChildOwnerRef>>,
    fail_next_start: AtomicBool,
}

impl RecordingRunner {
    fn starts(&self) -> usize {
        self.started.lock().unwrap().len()
    }

    fn last_prompt(&self) -> String {
        self.started.lock().unwrap().last().unwrap().prompt.clone()
    }

    fn cancelled(&self, chat: &str) -> bool {
        let cancelled = self.cancelled.lock().unwrap();
        cancelled.iter().any(|owner| owner.chat_id == chat)
    }
}

fn receipt(id: String, mode: DispatchMode, queue_position: Option<usize>) -> DispatchReceipt {
    DispatchReceipt {
        receipt_id: id,
        mode,
        queue_position,
    }
}

impl ChildRunner for RecordingRunner {
    fn start_turn(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError> {
        if self.fail_next_start.swap(false, Ordering::AcqRel) {
            return Err(RunnerError::LaunchFailed("simulated".into()));
        }
        let id = req.client_intent_id.clone();
        self.started.lock().unwrap().push(req);
        Ok(receipt(id, DispatchMode::StartedTurn, None))
    }

    fn steer(&self, req: ChildSteerRequest) -> Result<DispatchReceipt, RunnerError> {
        let id = req.client_message_id.clone();
        self.steered.lock().unwrap().push(req);
        Ok(receipt(id, DispatchMode::Steered, None))
    }

    fn enqueue(&self, req: ChildTurnRequest) -> Result<DispatchReceipt, RunnerError> {
        let queued = DurableQueuedPrompt {
            id: req.client_intent_id.clone(),
            text: req.prompt,
            attached_context: Default::default(),
            binding_id: req.binding_id.unwrap_or_default(),
            model_id: req.model_id,
            status: QueuedPromptStatus::Queued,
        };
        let position = self
            .db
            .append_chat_queued_prompt(&req.project_id, &req.chat_id, queued)
            .map_err(|_| RunnerError::QueueFull)?;
        Ok(receipt(
            req.client_intent_id,
            DispatchMode::Queued,
            Some(position),
        ))
    }

    fn cancel(&self, owner: ChildOwnerRef) -> Result<(), RunnerError> {
        self.cancelled.lock().unwrap().push(owner);
        Ok(())
    }

    fn admitted_harnesses(&self) -> Vec<AdmittedHarness> {
        [
            ("codex", HarnessBrand::Codex, "GPT-6.1 Sol"),
            ("codex-app-server", HarnessBrand::Codex, "GPT-6.1 Sol"),
            ("antigravity", HarnessBrand::Antigravity, "Gemini 4 Neon"),
            ("claude-code", HarnessBrand::Claude, "Claude Opus 5.5"),
        ]
        .map(|(harness, brand, model)| AdmittedHarness {
            harness_id: harness.into(),
            brand: Some(brand),
            display_name: harness.into(),
            default_model_id: Some(MODEL.into()),
            models: vec![AdmittedModel {
                model_id: MODEL.into(),
                display_name: model.into(),
                efforts: vec!["low".into(), "high".into()],
                is_default: true,
            }],
            active_turn_steer: harness == "claude-code",
            images: true,
        })
        .into()
    }
}

const MODEL: &str = "test-model";

struct Delegation {
    dir: TestTempDir,
    db: Database,
    project: String,
    parent: String,
    runner: Arc<RecordingRunner>,
    handle: DelegationHandle,
    rt: Runtime,
}

impl Delegation {
    fn new(tag: &str) -> Self {
        let dir = TestTempDir::new(tag);
        let db = open_db(&dir);
        let project = db.create_project_from_root(dir.path()).unwrap().id;
        let runner = Arc::new(RecordingRunner {
            db: db.clone(),
            started: Mutex::default(),
            steered: Mutex::default(),
            cancelled: Mutex::default(),
            fail_next_start: AtomicBool::default(),
        });
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (supervisor, handle) =
            DelegationSupervisor::new(db.clone(), Some(runner.clone()), None);
        handle.set_spawn_approval_required(false);
        rt.spawn(supervisor.run());
        let mut delegation = Self {
            dir,
            db,
            project,
            parent: String::new(),
            runner,
            handle,
            rt,
        };
        delegation.parent = delegation.chat("codex");
        delegation
    }

    fn chat(&self, harness: &str) -> String {
        let mut conn = self.db.write_connection().unwrap();
        let tx = conn.transaction().unwrap();
        let chat = insert_new_chat(&tx, &self.project, false, None).unwrap();
        tx.commit().unwrap();
        drop(conn);
        self.seed_session(&chat, harness);
        chat
    }

    fn seed_session(&self, chat: &str, harness: &str) {
        let caps = sage_acp_core::test_support::capabilities_json_with(|caps| {
            caps.active_turn_steer = harness == "claude-code";
        });
        let conn = self.db.write_connection().unwrap();
        conn.execute(
            "INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               model_id,external_session_id,capabilities_json,state,residency,legacy,revision,
               projection_revision,created_at,updated_at)
             VALUES('s-'||?2,?1,?2,0,?3,?4,?5,'ext-1',?6,'active','hot',0,0,0,1,1)",
            rusqlite::params![self.project, chat, harness, "a".repeat(64), MODEL, caps],
        )
        .unwrap();
        for statement in [
            "INSERT INTO acp_session_usage VALUES(?1,?2,'s-'||?2,0,0,0,0,0,0,0)",
            "UPDATE acp_project_usage SET session_count=session_count+1 WHERE project_id=?1 AND ?2=?2",
            "UPDATE acp_store_usage SET session_count=session_count+1 WHERE ?1=?1 AND ?2=?2",
            "INSERT INTO chat_session_heads VALUES(?1,?2,'s-'||?2,0,1)",
            "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
               started_at) VALUES(?1,?2,'s-'||?2,1,'running',1)",
        ] {
            conn.execute(statement, [self.project.as_str(), chat])
                .unwrap();
        }
    }

    fn seed_turn(&self, chat: &str, turn: &str, state: &str) {
        let has_session = self.count("SELECT COUNT(*) FROM agent_sessions WHERE chat_id=?1", chat);
        if has_session == 0 {
            self.seed_session(chat, "codex");
        }
        let ordinal = self.count("SELECT COUNT(*) FROM turns WHERE chat_id=?1", chat);
        let conn = self.db.write_connection().unwrap();
        conn.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES(?1,?2,?3,'s-'||?3,1,?4,?1,?5,'correlated',0,10,10,
               CASE ?5 WHEN 'completed' THEN 10 END)",
            rusqlite::params![turn, self.project, chat, ordinal, state],
        )
        .unwrap();
    }

    fn count(&self, query: &str, chat: &str) -> i64 {
        let conn = self.db.connection();
        conn.query_row(query, [chat], |row| row.get(0)).unwrap()
    }

    fn set_turn(&self, turn: &str, state: &str) {
        let conn = self.db.write_connection().unwrap();
        conn.execute(
            "UPDATE turns SET state=?2,terminal_at=CASE ?2 WHEN 'completed' THEN 20 END WHERE id=?1",
            [turn, state],
        )
        .unwrap();
    }

    fn notify(&self, chat: &str) {
        self.handle
            .notify_turn_notice(self.project.clone(), chat.to_owned());
        self.sync();
    }

    fn start_turn(&self, chat: &str, turn: &str, state: &str) {
        self.seed_turn(chat, turn, state);
        self.notify(chat);
    }

    fn finish_turn(&self, chat: &str, turn: &str) {
        self.set_turn(turn, "completed");
        self.notify(chat);
    }

    fn sync(&self) {
        self.rt.block_on(self.handle.sync());
    }

    fn advance(&self, delta: Duration) {
        self.rt.block_on(self.handle.advance_clock(delta));
    }

    fn create_child(&self, parent: &str, title: &str, wait_reason: Option<WaitReason>) -> String {
        let input = CreateSubthreadInput {
            project_id: &self.project,
            parent_chat_id: parent,
            parent_turn_id: None,
            title,
            initial_prompt: "Run child task",
            role: "review",
            binding_id: Some("codex"),
            model_id: Some(MODEL),
            effort: None,
            access_mode: "readOnly",
            workspace_mode: WorkspaceMode::ReadOnly,
            wake_mode: WakeMode::Always,
            wait_reason,
            client_request: None,
        };
        let created = create_delegated_subthread(&self.db, input, |_| "{}".into()).unwrap();
        let CreateSubthreadOutcome::Created(child) = created else {
            panic!("expected Created");
        };
        child.child_chat_id
    }

    fn child(&self, title: &str) -> String {
        self.create_child(&self.parent, title, None)
    }

    fn transition(&self, child: &str, to_state: SubthreadState, wait_reason: Option<WaitReason>) {
        let request = TransitionRequest {
            project_id: &self.project,
            child_chat_id: child,
            allowed_from: &[SubthreadState::Queued, SubthreadState::Starting],
            to_state,
            state_reason: None,
            wait_reason,
            increment_settle_generation: to_state == SubthreadState::Completed,
            progress_at_ms: Some(10),
        };
        transition_subthread_state(&self.db, request).unwrap();
    }

    fn offer_wake(&self, parent: &str, children: &[ChildGenerationRef]) -> String {
        let mode = WakeDeliveryMode::StartedTurn;
        let offered = offer_wake(
            &self.db,
            &self.project,
            parent,
            parent,
            children,
            mode,
            None,
        );
        let OfferWakeOutcome::Offered { wake_id, .. } = offered.unwrap() else {
            panic!("expected Offered");
        };
        wake_id
    }

    fn row(&self, child: &str) -> DelegatedSubthreadSummary {
        get_delegated_subthread(&self.db, &self.project, child)
            .unwrap()
            .unwrap()
    }

    fn owner(&self, chat: &str) -> RuntimeOwner {
        RuntimeOwner {
            project_id: SageProjectId::parse(&self.project).unwrap(),
            chat_id: SageChatId::parse(chat).unwrap(),
            session_id: SageAgentSessionId::parse(format!("s-{chat}")).unwrap(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        }
    }

    fn server(&self, chat: &str, access: SessionAccessMode) -> AgentsServer {
        self.server_with(chat, move || access, || true)
    }

    fn server_with(
        &self,
        chat: &str,
        access: impl Fn() -> SessionAccessMode + Send + Sync + 'static,
        active: impl Fn() -> bool + Send + Sync + 'static,
    ) -> AgentsServer {
        Arc::new(AgentsMcpServer::new(Arc::new(ServiceAgentsPort::new(
            self.db.clone(),
            self.owner(chat),
            self.handle.clone(),
            Arc::new(access),
            Arc::new(active),
            self.rt.handle().clone(),
        ))))
    }

    fn service(&self) -> AcpService {
        AcpService::new_with_notification_sink_and_registry(
            self.db.clone(),
            Arc::new(NoopNotificationSink),
            Arc::new(BindingRegistry::default()),
            ServiceHostConfig::default(),
        )
        .unwrap()
    }

    fn layout(&self) -> ProjectLayoutRequest {
        let snapshot = self.db.bootstrap_snapshot_with_catalog(&EmptyCatalog);
        let snapshot = snapshot.unwrap();
        ProjectLayoutRequest {
            project_id: self.project.clone(),
            tabs: snapshot.tabs,
            active_tab_id: snapshot.active_tab_id,
            selected_resource: snapshot.selected_resource,
            selected_root_id: snapshot.selected_root_id,
        }
    }

    fn archive(&self, chat: &str) -> Result<(), String> {
        let request = ChatLifecycleRequest {
            project_id: self.project.clone(),
            chat_id: chat.to_owned(),
            current_layout: self.layout(),
        };
        let archived = self.db.archive_chat(&request);
        archived.map(drop).map_err(|error| error.to_string())
    }

    fn waits_for_waiters(&self, count: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.handle.waiter_count() != count {
            assert!(Instant::now() < deadline, "never reached {count} waiters");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn stop(self) -> TestTempDir {
        self.handle.shutdown();
        self.rt.shutdown_timeout(Duration::from_secs(5));
        self.dir
    }
}

fn open_db(dir: &TestTempDir) -> Database {
    let options = DatabaseOptions {
        reader_busy_timeout: Duration::from_millis(500),
        storage_limits: StorageLimits::production(),
    };
    open_migrated_database(&dir.join("sage.db"), options).unwrap()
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

fn call(server: &AgentsServer, name: &str, args: Value) -> Value {
    let raw = server.handle(tool_call(1, name, args).to_string().as_bytes());
    let mut reply: Value = serde_json::from_slice(&raw.unwrap()).unwrap();
    let content = reply["result"]["structuredContent"].take();
    assert_eq!(content["protocol"], AGENTS_PROTOCOL_VERSION, "{name}");
    assert_eq!(reply["result"]["isError"], content["ok"] != true, "{name}");
    content
}

fn expect_ok(content: Value) -> Value {
    assert_eq!(content["ok"], true, "{content}");
    content
}

fn spawn(server: &AgentsServer, args: Value) -> Value {
    expect_ok(call(server, "sage_spawn_subthread", args))["subthread"].take()
}

fn spawn_id(server: &AgentsServer, args: Value) -> String {
    let child = spawn(server, args);
    child["subthreadId"].as_str().unwrap().to_owned()
}

fn message(server: &AgentsServer, child: &str, prompt: &str, delivery: &str) -> Value {
    let args = json!({ "subthreadId": child, "prompt": prompt, "delivery": delivery });
    expect_ok(call(server, "sage_message_subthread", args))["receipt"].take()
}

type Handler<'a> = Box<dyn FnMut(&[u8]) -> Vec<u8> + 'a>;

#[test]
fn all_three_mcp_servers_speak_the_standard_lifecycle() {
    let delegation = Delegation::new("sage-agents-lifecycle");
    let agents = delegation.server(&delegation.parent, SessionAccessMode::ReadOnly);
    let store = ArtifactStore::open_in_memory().unwrap();
    let port = StoreArtifactsPort::new(store, "proj-1", "chat-1", Arc::default());
    let artifacts = ArtifactsMcpServer::new(Arc::new(port));
    let scope = BrowserScope {
        session_id: "sess-1".into(),
        tab_id: 1,
    };
    let mut fake = FakeBrowserCapability::default();
    fake.open_tab(scope.clone());
    let (mut browser, token) = BrowserMcpServer::issue(fake, scope, 1000);
    browser.connect(&token, "sess-1", 1000).unwrap();

    let mut servers: [(&str, Handler); 3] = [
        (
            "agents",
            Box::new(|raw| agents.handle(raw).unwrap_or_default()),
        ),
        (
            "artifacts",
            Box::new(|raw| artifacts.handle(raw).unwrap_or_default()),
        ),
        ("browser", Box::new(|raw| browser.handle(raw).unwrap())),
    ];
    for (name, handle) in &mut servers {
        let mut result = |request: Value| {
            let raw = handle(request.to_string().as_bytes());
            let mut reply: Value = serde_json::from_slice(&raw).unwrap();
            reply["result"].take()
        };
        for (requested, answered) in [("2025-11-25", "2025-11-25"), ("2099-01-01", "2025-06-18")] {
            let mut initialize = method(1, "initialize");
            initialize["params"] = json!({ "protocolVersion": requested, "capabilities": {} });
            initialize["_meta"] = json!({ "traceId": "t-1" });
            assert_eq!(result(initialize)["protocolVersion"], answered, "{name}");
        }
        assert_eq!(result(method(2, "ping")), json!({}), "{name}");
        let empty = [
            ("resources/list", json!({ "resources": [] })),
            ("prompts/list", json!({ "prompts": [] })),
        ];
        for (listing, expected) in empty {
            assert_eq!(result(method(3, listing)), expected, "{name}");
        }
        let notification = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(
            handle(notification.to_string().as_bytes()).is_empty(),
            "{name}"
        );
    }
}

#[test]
fn codex_is_configured_to_wait_long_enough_for_agent_tools() {
    let mut admission = McpAdmission::default();
    admission
        .push_server(McpServerDescriptor::stdio_for_test(
            AGENTS_MCP_SERVER_NAME,
            "C:\\sage\\sage-gpui.exe",
            &["--agents-mcp-bridge"],
            vec![McpEnv::for_test("SAGE_AGENTS_MCP_TOKEN", "tok")],
        ))
        .unwrap();
    let config = admission.codex_config().unwrap().unwrap();
    let agents = &config["mcp_servers"][AGENTS_MCP_SERVER_NAME];
    assert_eq!(agents["default_tools_approval_mode"], "approve");
    assert_eq!(agents["startup_timeout_sec"], 15);
    assert_eq!(agents["tool_timeout_sec"], 45);
}

#[test]
fn every_agent_tool_answers_in_the_shared_envelope() {
    let delegation = Delegation::new("sage-agents-tools");
    let server = delegation.server(&delegation.parent, SessionAccessMode::ReadOnly);
    let child = spawn_id(
        &server,
        json!({ "title": "Audit", "prompt": "Check", "harnessId": "codex" }),
    );
    delegation.sync();
    for (tool, args, key) in [
        ("sage_list_harnesses", json!({}), "harnesses"),
        ("sage_list_subthreads", Value::Null, "subthreads"),
        (
            "sage_message_subthread",
            json!({ "subthreadId": child, "prompt": "More" }),
            "receipt",
        ),
        (
            "sage_read_subthread",
            json!({ "subthreadId": child }),
            "receipt",
        ),
        (
            "sage_cancel_subthread",
            json!({ "subthreadId": child }),
            "cancelled",
        ),
        (
            "sage_wait_subthread",
            json!({ "subthreadIds": [child], "timeoutSecs": 5 }),
            "subthreads",
        ),
    ] {
        let content = expect_ok(call(&server, tool, args));
        assert!(content.get(key).is_some(), "{tool} misses {key}: {content}");
    }
    let unknown_field = json!({ "title": "T", "prompt": "P", "harness_id": "codex" });
    let refused = call(&server, "sage_spawn_subthread", unknown_field);
    assert_eq!(refused["error"]["code"], "invalid_arguments");
    assert!(refused["error"].to_string().contains("harness_id"));
    let unknown_tool = call(&server, "sage_unknown_tool", json!({}));
    assert_eq!(unknown_tool["error"]["code"], "unknown_tool");
}

#[test]
fn spawning_is_idempotent_capped_and_never_exceeds_the_callers_access() {
    let delegation = Delegation::new("sage-agents-caps");
    let parent_active = Arc::new(AtomicBool::new(true));
    let access = Arc::new(Mutex::new(SessionAccessMode::FullAccess));
    let (active_now, access_now) = (Arc::clone(&parent_active), Arc::clone(&access));
    let server = delegation.server_with(
        &delegation.parent,
        move || *access_now.lock().unwrap(),
        move || active_now.load(Ordering::Acquire),
    );
    let harnesses = || call(&server, "sage_list_harnesses", json!({}));
    let offered = harnesses();
    let modes = offered["accessModes"].as_array().unwrap();
    assert!(modes.contains(&json!("auto")) && !modes.contains(&json!("fullAccess")));
    assert_eq!(offered["workspaceModes"], json!(["readOnly", "shared"]));
    *access.lock().unwrap() = SessionAccessMode::ReadOnly;
    assert_eq!(harnesses()["accessModes"], json!(["readOnly"]));
    *access.lock().unwrap() = SessionAccessMode::FullAccess;

    let request = json!({
        "clientRequestId": "req-1",
        "title": "Audit parser",
        "prompt": "Inspect parser",
        "harnessId": "codex",
        "effort": "high",
        "accessMode": "fullAccess",
        "workspaceMode": "shared"
    });
    let first = expect_ok(call(&server, "sage_spawn_subthread", request.clone()));
    assert_eq!(first["replayed"], false);
    assert_eq!(first["subthread"]["accessMode"], "auto");
    assert_eq!(first["subthread"]["identity"]["brand"], "codex");
    assert_eq!(
        first["subthread"]["identity"]["modelDisplayName"],
        "GPT-6.1 Sol"
    );
    let child = first["subthread"]["subthreadId"].as_str().unwrap();
    let replay = expect_ok(call(&server, "sage_spawn_subthread", request));
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["subthread"]["subthreadId"], child);
    delegation.sync();
    {
        let started = delegation.runner.started.lock().unwrap();
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].binding_id.as_deref(), Some("codex"));
        assert_eq!(started[0].access_mode, Some(SessionAccessMode::Auto));
    }

    let refused = |server: &AgentsServer, args: Value, code: &str| {
        let mut request = json!({ "title": "T", "prompt": "P", "harnessId": "codex" });
        let fields = args.as_object().unwrap().clone();
        request.as_object_mut().unwrap().extend(fields);
        let refused = call(server, "sage_spawn_subthread", request);
        assert_eq!(refused["error"]["code"], code, "{args}: {refused}");
    };
    for (args, code) in [
        (json!({ "clientRequestId": "req-1" }), "request_id_conflict"),
        (
            json!({ "workspaceMode": "worktree" }),
            "worktree_unavailable",
        ),
        (json!({ "harnessId": "unknown" }), "harness_not_admitted"),
        (json!({ "modelId": "nope" }), "model_unavailable"),
        (json!({ "workspaceMode": "shared" }), "writer_busy"),
    ] {
        refused(&server, args, code);
    }

    let another = || json!({ "title": "Next", "prompt": "P", "harnessId": "antigravity" });
    spawn(&server, another());
    spawn(&server, another());
    refused(&server, json!({}), "cap_active_parent");
    let other_chat = delegation.chat("codex");
    let other_server = delegation.server(&other_chat, SessionAccessMode::ReadOnly);
    for id in [child, "sub-does-not-exist"] {
        let read = json!({ "subthreadId": id });
        let hidden = call(&other_server, "sage_read_subthread", read);
        assert_eq!(hidden["error"]["code"], "not_found");
    }
    spawn(&other_server, another());
    refused(&other_server, json!({}), "cap_active_global");
    let child_server = delegation.server(child, SessionAccessMode::ReadOnly);
    refused(&child_server, json!({}), "cap_depth");

    parent_active.store(false, Ordering::Release);
    let inactive = call(&server, "sage_list_subthreads", json!({}));
    assert_eq!(inactive["error"]["code"], "parent_not_active");
    delegation.stop();
}

#[test]
fn settled_children_wake_an_idle_parent_once_and_steer_or_wait_for_a_busy_one() {
    let delegation = Delegation::new("sage-agents-wakes");
    let runner = &delegation.runner;
    let children = [
        delegation.child("Audit parser"),
        delegation.child("Draft tests"),
    ];
    delegation.seed_turn(&children[0], "t-1", "completed");
    let payload =
        json!({ "kind": "text", "payload": { "text": "CHILD_RESULT", "role": "assistant" } })
            .to_string();
    delegation
        .db
        .write_connection()
        .unwrap()
        .execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
               origin,kind,lifecycle,external_item_id,payload_json,payload_bytes,payload_digest,
               revision,created_at,updated_at,terminal_at)
             VALUES('item-1',?1,?2,'s-'||?2,'t-1',1,0,'primary','text','completed','item-1',?3,
               length(?3),?4,0,20,20,20)",
            rusqlite::params![
                delegation.project,
                children[0],
                payload,
                sage_acp_store::hex_digest(payload.as_bytes())
            ],
        )
        .unwrap();
    delegation.notify(&children[0]);
    delegation.start_turn(&children[1], "t-2", "completed");
    delegation.advance(WAKE_BATCH_WINDOW);
    assert_eq!(runner.starts(), 1, "two siblings share one wake");
    let wake = runner.last_prompt();
    assert!(children.iter().all(|child| wake.contains(child)), "{wake}");
    assert!(!wake.contains("CHILD_RESULT"), "results are never pasted");
    assert_eq!(runner.started.lock().unwrap()[0].access_mode, None);

    let server = delegation.server(&delegation.parent, SessionAccessMode::ReadOnly);
    let read = json!({ "subthreadId": children[0] });
    let read = expect_ok(call(&server, "sage_read_subthread", read));
    assert_eq!(read["receipt"]["acknowledgedGeneration"], 1);
    assert_eq!(read["answer"]["text"], "CHILD_RESULT");
    let stale = json!({ "subthreadId": children[0], "cursor": encode_cursor(99, 0) });
    let expired = call(&server, "sage_read_subthread", stale);
    assert_eq!(expired["error"]["code"], "cursor_expired");

    let steerable = delegation.chat("claude-code");
    let deferring = delegation.chat("codex");
    delegation.offer_wake(&deferring, &[]);
    for (index, parent) in [&steerable, &deferring].into_iter().enumerate() {
        delegation.seed_turn(parent, &format!("t-parent-{index}"), "running");
        let child = delegation.create_child(parent, "Child of a busy parent", None);
        delegation.start_turn(&child, &format!("t-child-{index}"), "completed");
    }
    delegation.advance(WAKE_BATCH_WINDOW);
    assert_eq!(runner.steered.lock().unwrap().len(), 1);
    assert_eq!(runner.starts(), 1, "the other parent is still busy");
    delegation.finish_turn(&deferring, "t-parent-1");
    assert_eq!(runner.starts(), 2);
    let wake = runner.last_prompt();
    assert!(
        wake.contains("wake 2]"),
        "the wake keeps its number: {wake}"
    );
    delegation.stop();
}

#[test]
fn a_wake_notice_carries_no_control_characters_from_a_child_title() {
    let notice = sage_acp_service::format_wake_notice(
        7,
        &[sage_acp_service::WakeNoticeItem {
            child_chat_id: "child".into(),
            title: format!("Audit\x07 {}", "x".repeat(100)),
            harness_display: "Antigravity".into(),
            model_display: "Gemini 4 Neon".into(),
            status_label: "completed".into(),
        }],
    );
    assert!(
        notice.contains(&format!("\"Audit {}\"", "x".repeat(74))),
        "{notice}"
    );
}

#[test]
fn updates_beyond_the_wake_cap_travel_with_the_next_messages_that_are_really_sent() {
    let delegation = Delegation::new("sage-agents-wake-cap");
    let parent = delegation.parent.as_str();
    let children: Vec<_> = (0..10)
        .map(|index| {
            let child = delegation.child(&format!("Child {index}"));
            delegation.transition(&child, SubthreadState::Completed, None);
            child
        })
        .collect();
    for _ in 0..MAX_WAKES_PER_ROOT_LIFETIME {
        delegation.offer_wake(parent, &[]);
    }
    for _ in 0..2 {
        let runner = delegation.runner.as_ref();
        let capped = execute_parent_delivery(&delegation.db, runner, &delegation.project, parent);
        assert!(matches!(capped, Ok(DeliveryOutcome::Capped { .. })));
    }
    let pending = || {
        delegation.count(
            "SELECT COUNT(*) FROM delegation_wakes
             WHERE parent_chat_id=?1 AND mode='capped' AND state='offered'",
            parent,
        )
    };
    assert_eq!(pending(), 1);

    let service = delegation.service();
    let owner = delegation.owner(parent);
    let intent = || HostPromptIntent {
        command: PrepareTurnCommand {
            project_id: owner.project_id.clone(),
            project_generation: ProjectGeneration::new(1).unwrap(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            expected_projection_revision: ProjectionRevision::new(1).unwrap(),
            client_intent_id: ClientIntentId::new(),
            prompt: sage_acp_core::Prompt::new("prompt", "Continue working").unwrap(),
            now_millis: 100,
        },
        access_mode: SessionAccessMode::ReadOnly,
    };
    let send = || {
        let sent =
            |intent: HostPromptIntent| Ok::<_, ()>(intent.command.prompt.text.as_str().to_owned());
        service
            .dispatch_with_subagent_updates(intent(), sent)
            .unwrap()
    };
    assert_eq!(send(), "Continue working", "no runner, no updates");
    service.set_child_runner(delegation.runner.clone());
    let missing = BindingId::new("bindingId", "missing-binding").unwrap();
    assert!(service.dispatch_session_turn(&missing, intent()).is_err());
    let too_long = sage_acp_core::Prompt::new("prompt", "a".repeat(99_990)).unwrap();
    let runner = Some(delegation.runner.as_ref() as &dyn ChildRunner);
    let attached = prepare_pending_subagent_updates(
        &delegation.db,
        runner,
        &delegation.project,
        parent,
        too_long,
    );
    assert!(attached.is_none());
    assert_eq!(pending(), 1, "nothing was sent yet");

    assert!(send().contains(&children[0]));
    assert_eq!(pending(), 1, "two children still wait");
    assert!(send().contains(&children[9]));
    assert_eq!(pending(), 0);
    assert_eq!(send(), "Continue working");
    service.delegation().shutdown();
    delegation.stop();
}

#[test]
fn a_wait_ends_when_a_running_child_settles_or_it_is_cancelled() {
    let delegation = Delegation::new("sage-agents-wait");
    let settled = delegation.child("Settled sibling");
    delegation.transition(&settled, SubthreadState::Completed, None);
    let running = delegation.child("Running sibling");
    delegation.start_turn(&running, "t-running", "running");
    let wait = |disconnect: WaitCancelToken| {
        let handle = delegation.handle.clone();
        let (project, parent) = (delegation.project.clone(), delegation.parent.clone());
        delegation.rt.spawn(async move {
            let args = WaitArgs {
                subthread_ids: None,
                wait_for: Some("any".into()),
                until: Some("settled".into()),
                timeout_secs: Some(30),
            };
            let waited = handle.wait_for(&project, &parent, &args, Arc::new(disconnect));
            waited.await.unwrap()
        })
    };
    let already_cancelled = WaitCancelToken::new();
    already_cancelled.cancel();
    let cancelled = delegation.rt.block_on(wait(already_cancelled)).unwrap();
    assert!(cancelled.timed_out);

    let waiter = wait(WaitCancelToken::new());
    delegation.waits_for_waiters(1);
    assert!(!waiter.is_finished(), "a settled sibling ends no wait");
    delegation.finish_turn(&running, "t-running");
    let result = delegation.rt.block_on(waiter).unwrap();
    assert!(!result.timed_out);
    assert_eq!(result.subthreads.len(), 1);
    assert_eq!(result.subthreads[0].subthread_id, running);
    assert_eq!(result.subthreads[0].state, SubthreadState::Completed);
    assert_eq!(delegation.handle.waiter_count(), 0);
    delegation.stop();
}

#[test]
fn stopping_a_parent_cancels_its_children_without_waking_it() {
    let delegation = Delegation::new("sage-agents-cascade");
    let child = delegation.child("Running child");
    delegation.start_turn(&child, "t-child", "running");
    let cancelled = delegation.rt.block_on(delegation.handle.cancel_descendants(
        delegation.project.clone(),
        delegation.parent.clone(),
        "parentStopped".into(),
    ));
    delegation.advance(WAKE_BATCH_WINDOW);
    assert_eq!(cancelled, [child.as_str()]);
    assert_eq!(delegation.row(&child).state, SubthreadState::Cancelled);
    assert!(delegation.runner.cancelled(&child));
    assert_eq!(delegation.runner.starts(), 0);
    assert!(delegation.runner.steered.lock().unwrap().is_empty());
    delegation.stop();
}

#[test]
fn a_restart_closes_running_children_and_keeps_approved_ones_queued() {
    let delegation = Delegation::new("sage-agents-restart");
    let project = delegation.project.clone();
    let delivered = delegation.child("Delivered");
    delegation.transition(&delivered, SubthreadState::Completed, None);
    let running = delegation.child("In flight");
    delegation.transition(&running, SubthreadState::Running, None);
    let approval = Some(WaitReason::SpawnApproval);
    let unapproved = delegation.create_child(&delegation.parent, "Unapproved", approval);
    let approved = delegation.child("Approved");
    let wake = delegation.offer_wake(
        &delegation.parent,
        &[ChildGenerationRef {
            child_chat_id: delivered,
            generation: 1,
        }],
    );
    delegation.seed_turn(&delegation.parent, &wake, "completed");
    let dir = delegation.stop();

    let db = open_db(&dir);
    let report = reconcile_delegation_on_startup(&db, |_| false).unwrap();
    assert!(report.accepted_from_turn_h1.contains(&wake), "{report:?}");
    assert!(report.failed_app_closed.contains(&running));
    assert!(report.cancelled_unapproved.contains(&unapproved));
    assert!(
        report.redispatch_queued.iter().any(
            |child| child.child_chat_id == approved && child.initial_prompt == "Run child task"
        )
    );
    reconcile_delegation_on_startup(&db, |binding| binding == "codex").unwrap();
    let orphan = get_delegated_subthread(&db, &project, &running);
    assert_eq!(orphan.unwrap().unwrap().state, SubthreadState::Orphaned);
}

fn serve(server: AgentsServer) -> (String, String, impl FnOnce()) {
    let host = AgentsMcpTcpHost::bind().unwrap();
    let (addr, token) = (host.addr().to_owned(), host.token().to_owned());
    let stop = host.stop_handle(Arc::new(AtomicBool::new(false)));
    let serving = stop.clone();
    let thread = std::thread::spawn(move || host.serve_with_handle(server, serving, || true));
    let stop_and_join = move || {
        stop.stop();
        thread.join().unwrap();
    };
    (addr, token, stop_and_join)
}

#[test]
fn the_agents_listener_admits_only_its_token_and_any_number_of_reconnects() {
    let delegation = Delegation::new("sage-agents-tcp");
    let server = delegation.server(&delegation.parent, SessionAccessMode::ReadOnly);
    let (addr, token, stop) = serve(server);
    let mut flipped = token.clone().into_bytes();
    flipped[0] ^= 1;
    for wrong in [&String::from_utf8_lossy(&flipped), "short"] {
        let open_for = time_until_closed(&addr, &format!("{wrong}\n{}\n", method(0, "ping")));
        assert!(open_for < Duration::from_secs(2), "{wrong}: {open_for:?}");
    }
    let idle = time_until_closed(&addr, "");
    assert!(
        (Duration::from_millis(1500)..=Duration::from_secs(4)).contains(&idle),
        "an idle peer closes on the 2 s deadline, was open {idle:?}"
    );
    for id in 1..=9 {
        let reply = McpClient::connect(&addr, &token).request(&method(id, "ping"));
        assert_eq!((&reply["id"], &reply["result"]), (&json!(id), &json!({})));
    }
    stop();
    delegation.stop();
}

#[test]
fn a_waiting_connection_keeps_answering_until_its_wait_is_cancelled_or_dropped() {
    let delegation = Delegation::new("sage-agents-tcp-wait");
    let child = delegation.child("Blocking child");
    let server = delegation.server(&delegation.parent, SessionAccessMode::ReadOnly);
    let (addr, token, stop) = serve(server);
    let wait = |id: u64, seconds: u64| {
        let args = json!({ "subthreadIds": [&child], "timeoutSecs": seconds });
        tool_call(id, "sage_wait_subthread", args)
    };
    let cancel = |id: u64| json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": id } });
    let by_id = |client: &mut McpClient, count: usize| -> HashMap<u64, Value> {
        (0..count)
            .map(|_| client.receive())
            .map(|reply| (reply["id"].as_u64().unwrap(), reply))
            .collect()
    };
    let timed_out = |reply: &Value| reply["result"]["structuredContent"]["timedOut"] == true;

    let mut dropped = McpClient::connect(&addr, &token);
    dropped.send(&wait(1, 30));
    delegation.waits_for_waiters(1);
    drop(dropped);
    delegation.waits_for_waiters(0);

    let mut client = McpClient::connect(&addr, &token);
    client.send(&wait(1, 30));
    delegation.waits_for_waiters(1);
    client.write(br#"{"jsonrpc":"2.0","id":200,"meth"#);
    std::thread::sleep(Duration::from_millis(100));
    client.write(b"od\":\"ping\"}\n");
    let split = client.receive();
    assert_eq!((&split["id"], &split["result"]), (&json!(200), &json!({})));
    client.send(&wait(300, 1));
    for id in 301..=332 {
        client.send(&method(id, "ping"));
    }
    let pinged: HashSet<u64> = by_id(&mut client, 32).into_keys().collect();
    assert_eq!(pinged, (301..=332).collect());
    assert_eq!(delegation.handle.waiter_count(), 1, "a ping ends no wait");
    let cancelled_at = Instant::now();
    client.send(&cancel(1));
    let replies = by_id(&mut client, 2);
    assert!(timed_out(&replies[&1]) && timed_out(&replies[&300]));

    let burst = format!("{}\n{}\n{}\n", wait(20, 30), cancel(20), method(21, "ping"));
    client.write(burst.as_bytes());
    let mut replies = std::iter::repeat_with(|| client.receive());
    assert_eq!(
        replies.find(|it| it["id"] == 21).unwrap()["result"],
        json!({})
    );
    delegation.waits_for_waiters(0);
    assert!(cancelled_at.elapsed() < Duration::from_secs(8));
    drop(client);
    stop();
    delegation.stop();
}

#[test]
fn agents_mcp_fails_closed_without_child_runner_and_attaches_with_runner() {
    let delegation = Delegation::new("sage-agents-fail-closed");
    let service = delegation.service();
    service.enable_agents_mcp();
    let owner = delegation.owner(&delegation.parent);
    let attach = || {
        let mut admission = McpAdmission::default();
        let access = Arc::new(|| SessionAccessMode::ReadOnly);
        let guard = service.try_attach_agents_mcp(&owner, access, &mut admission);
        (guard, admission.wire())
    };
    let (guard, wire) = attach();
    assert!(guard.is_none() && wire.is_empty());

    service.set_child_runner(delegation.runner.clone());
    let (guard, wire) = attach();
    assert!(guard.is_some());
    assert_eq!(wire.len(), 1);
    assert_eq!(wire[0]["name"], AGENTS_MCP_SERVER_NAME);
    let env = wire[0]["env"].as_array().unwrap();
    let addr = env
        .iter()
        .find(|entry| entry["name"] == "SAGE_AGENTS_MCP_ADDR");
    let addr = addr.unwrap()["value"].as_str().unwrap();
    drop(guard);
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::net::TcpStream::connect(addr).is_ok() {
        assert!(Instant::now() < deadline, "the dropped guard still listens");
        std::thread::sleep(Duration::from_millis(10));
    }
    service.delegation().shutdown();
    delegation.stop();
}

#[test]
fn a_silent_child_times_out_after_its_model_or_tool_budget() {
    let delegation = Delegation::new("sage-agents-watchdog");
    let observer =
        DelegationObserver::new(Arc::new(NoopNotificationSink), delegation.handle.clone());
    let progress = |child: &str, revision: u64| {
        let owner = delegation.owner(child);
        observer.observe_committed_projection(&sage_acp_core::ProjectionChangedV1 {
            project_id: owner.project_id,
            chat_id: owner.chat_id,
            session_id: owner.session_id,
            projection_revision: ProjectionRevision::new(revision).unwrap(),
            child_projection_epoch: 0,
        });
        delegation.sync();
    };
    let state = |child: &str| delegation.row(child).state;
    let builder = delegation.child("Long build");
    delegation.start_turn(&builder, "t-build", "running");
    for revision in 1..=20 {
        progress(&builder, revision);
    }
    assert_eq!(observer.forwarded_progress_count(), 1, "commits in 5 s");
    for revision in 21..=23 {
        delegation.advance(Duration::from_secs(300));
        assert!(delegation.handle.is_stalled(&builder));
        progress(&builder, revision);
        assert!(!delegation.handle.is_stalled(&builder));
        assert_eq!(state(&builder), SubthreadState::Running);
    }
    delegation.set_turn("t-build", "waitingTool");
    progress(&builder, 24);
    assert_eq!(
        observer.forwarded_progress_count(),
        4,
        "the switch to a tool came too soon after the last forward"
    );
    delegation.advance(Duration::from_secs(700));
    assert_eq!(state(&builder), SubthreadState::Running, "tool budget");
    delegation.advance(Duration::from_secs(1_150));
    assert_eq!(state(&builder), SubthreadState::TimedOut);
    assert!(delegation.runner.cancelled(&builder));

    let thinker = delegation.child("Tool then stuck model");
    delegation.start_turn(&thinker, "t-think", "waitingTool");
    progress(&thinker, 1);
    delegation.set_turn("t-think", "running");
    progress(&thinker, 2);
    delegation.advance(Duration::from_secs(605));
    assert_eq!(state(&thinker), SubthreadState::TimedOut, "model budget");
    delegation.stop();
}

#[test]
fn a_recovered_child_starts_once_and_deleting_its_parent_stops_it() {
    let delegation = Delegation::new("sage-agents-recovered");
    let (runner, handle) = (&delegation.runner, &delegation.handle);
    let child = delegation.child("Recovered queued");
    let reconciled = handle.reconcile_on_startup(HashSet::new());
    let report = delegation.rt.block_on(reconciled).unwrap();
    assert_eq!(report.redispatch_queued.len(), 1);
    handle.dispatch_queued(
        delegation.project.clone(),
        child.clone(),
        "Run child task".into(),
        SessionAccessMode::Ask,
    );
    delegation.sync();
    assert_eq!(
        runner.starts(),
        1,
        "a second dispatch starts no second turn"
    );
    assert_eq!(runner.last_prompt(), "Run child task");
    let intent = runner.started.lock().unwrap()[0].client_intent_id.clone();
    assert_eq!(intent, format!("spawn-{child}"));
    assert_eq!(delegation.row(&child).state, SubthreadState::Starting);

    let approval = Some(WaitReason::Approval);
    delegation.transition(&child, SubthreadState::Waiting, approval);
    let server = delegation.server(&delegation.parent, SessionAccessMode::Ask);
    let follow_up = json!({
        "clientRequestId": "send-once",
        "subthreadId": child,
        "prompt": "Follow up after approval",
        "delivery": "queue"
    });
    let sends = [(); 2].map(|()| {
        let (server, follow_up) = (Arc::clone(&server), follow_up.clone());
        std::thread::spawn(move || call(&server, "sage_message_subthread", follow_up))
    });
    let replayed = sends
        .into_iter()
        .map(|send| expect_ok(send.join().unwrap()))
        .filter(|sent| sent["replayed"] == true);
    assert_eq!(replayed.count(), 1);
    let queued = "SELECT COUNT(*) FROM chat_queued_prompts WHERE chat_id=?1";
    assert_eq!(delegation.count(queued, &child), 1);
    let waiting = delegation.row(&child);
    assert_eq!(
        (waiting.state, waiting.wait_reason),
        (SubthreadState::Waiting, approval)
    );

    use sage_workbench_store::ChatCreateStore;
    let (db, project, parent) = (&delegation.db, &delegation.project, &delegation.parent);
    db.create_chat_with_parent(project, &delegation.layout(), None)
        .unwrap();
    delegation.archive(parent).unwrap();
    db.write_connection()
        .unwrap()
        .execute_batch(
            "UPDATE agent_sessions SET state='ready',residency='cold';
             UPDATE session_runtime_epochs SET state='exited',terminal_at=60;",
        )
        .unwrap();
    delegation.seed_turn(&child, "t-live", "running");
    let request = ChatDeleteRequest {
        project_id: project.clone(),
        chat_id: parent.clone(),
    };
    let blocked = db.delete_archived_chat(&request).unwrap_err();
    assert!(blocked.to_string().contains("sub-agent"), "{blocked}");
    let purge = handle.prepare_parent_chat_purge(project.clone(), parent.clone());
    assert!(delegation.rt.block_on(purge).contains(&child));
    assert!(runner.cancelled(&child));
    db.delete_archived_chat(&request).unwrap();
    delegation.stop();
}

#[test]
fn a_first_child_and_every_shared_writer_wait_for_the_users_approval() {
    let delegation = Delegation::new("sage-agents-approval");
    let (runner, handle) = (&delegation.runner, &delegation.handle);
    handle.set_spawn_approval_required(true);
    let server = delegation.server(&delegation.parent, SessionAccessMode::AcceptEdits);
    let request = |harness: &str, access: &str, workspace: &str| {
        json!({
            "title": "Child", "prompt": "Work", "harnessId": harness,
            "accessMode": access, "workspaceMode": workspace
        })
    };
    let edits = request("codex-app-server", "acceptEdits", "shared");
    let refused = call(&server, "sage_spawn_subthread", edits);
    let refusal = refused["error"].to_string();
    assert!(refusal.contains("can't use accessMode 'acceptEdits'"));

    let first = spawn(&server, request("antigravity", "readOnly", "readOnly"));
    assert_eq!(first["state"], "queued");
    assert_eq!(first["waitReason"], "spawnApproval");
    delegation.sync();
    assert_eq!(runner.starts(), 0);
    let answer = (delegation.project.clone(), delegation.parent.clone());
    let approved = handle.approve_spawn(
        answer.0.clone(),
        answer.1.clone(),
        first["subthreadId"].as_str().unwrap().to_owned(),
        true,
    );
    assert!(delegation.rt.block_on(approved).unwrap());
    delegation.sync();
    assert_eq!(runner.starts(), 1);
    let second = spawn(&server, request("codex", "readOnly", "readOnly"));
    assert_eq!(second["waitReason"], Value::Null);
    delegation.sync();
    assert_eq!(runner.starts(), 2);

    let writer = spawn_id(&server, request("claude-code", "acceptEdits", "shared"));
    let approval = Some(WaitReason::SpawnApproval);
    assert_eq!(delegation.row(&writer).wait_reason, approval);
    delegation.sync();
    assert_eq!(runner.starts(), 2);
    let declined = handle.decline_spawn(answer.0, answer.1, writer.clone());
    assert!(delegation.rt.block_on(declined).unwrap());
    let declined = delegation.row(&writer);
    assert_eq!(declined.state, SubthreadState::Cancelled);
    assert_eq!(declined.state_reason.as_deref(), Some("spawnDeclined"));
    delegation.stop();
}

#[test]
fn queued_follow_ups_run_in_order_and_never_outlive_their_child() {
    let delegation = Delegation::new("sage-agents-queue");
    let runner = &delegation.runner;
    let server = delegation.server(&delegation.parent, SessionAccessMode::ReadOnly);
    let spawn_child = || {
        let args = json!({ "title": "Worker", "prompt": "Initial", "harnessId": "antigravity" });
        let child = spawn_id(&server, args);
        delegation.sync();
        child
    };
    let assert_queue_cleared = |child: &str| {
        let queued = "SELECT COUNT(*) FROM chat_queued_prompts WHERE chat_id=?1";
        assert_eq!(delegation.count(queued, child), 0);
        let archived = delegation.archive(child);
        assert!(
            !archived.is_err_and(|error| error.contains("queued prompts")),
            "a cleared queue blocks no archive"
        );
    };
    let assert_failed_and_cleared = |child: &str| {
        let row = delegation.row(child);
        assert_eq!(row.state, SubthreadState::Failed);
        assert_eq!(row.state_reason.as_deref(), Some("harnessExited"));
        assert_queue_cleared(child);
    };

    let child = spawn_child();
    delegation.start_turn(&child, "t-1", "running");
    for (prompt, delivery, position) in [("Follow-up 1", "auto", 1), ("Follow-up 2", "queue", 2)] {
        let receipt = message(&server, &child, prompt, delivery);
        assert_eq!(receipt["mode"], "queued");
        assert_eq!(receipt["queuePosition"], position);
    }
    delegation.finish_turn(&child, "t-1");
    assert_eq!(runner.last_prompt(), "Follow-up 1");
    assert_eq!(delegation.row(&child).state, SubthreadState::Starting);
    delegation.start_turn(&child, "t-2", "running");
    delegation.finish_turn(&child, "t-2");
    assert_eq!(runner.last_prompt(), "Follow-up 2");
    delegation.start_turn(&child, "t-3", "running");
    delegation.finish_turn(&child, "t-3");
    assert_eq!(delegation.row(&child).state, SubthreadState::Completed);
    assert_queue_cleared(&child);

    let cancelled = spawn_child();
    delegation.start_turn(&cancelled, "t-cancelled", "running");
    message(&server, &cancelled, "Cleared on cancel", "queue");
    let cancel = json!({ "subthreadId": cancelled, "cascade": true });
    expect_ok(call(&server, "sage_cancel_subthread", cancel));
    assert_queue_cleared(&cancelled);

    let asking = spawn_child();
    delegation.start_turn(&asking, "t-asking", "waitingUser");
    assert_eq!(delegation.row(&asking).wait_reason, Some(WaitReason::Input));
    let answer = message(&server, &asking, "Answer to waiting child", "queue");
    assert_eq!(answer["mode"], "startedTurn");
    assert_eq!(runner.last_prompt(), "Answer to waiting child");
    assert_eq!(delegation.row(&asking).state, SubthreadState::Running);

    delegation.set_turn("t-asking", "completed");
    delegation.start_turn(&asking, "t-answered", "running");
    message(&server, &asking, "Its start fails", "queue");
    message(&server, &asking, "Cleared with it", "queue");
    runner.fail_next_start.store(true, Ordering::Release);
    delegation.finish_turn(&asking, "t-answered");
    assert_failed_and_cleared(&asking);

    delegation.handle.set_spawn_approval_required(true);
    let unapproved = spawn_child();
    message(&server, &unapproved, "Queued before Allow", "queue");
    runner.fail_next_start.store(true, Ordering::Release);
    let approved = delegation.handle.approve_spawn(
        delegation.project.clone(),
        delegation.parent.clone(),
        unapproved.clone(),
        false,
    );
    delegation.rt.block_on(approved).unwrap();
    delegation.sync();
    assert_failed_and_cleared(&unapproved);
    delegation.stop();
}
