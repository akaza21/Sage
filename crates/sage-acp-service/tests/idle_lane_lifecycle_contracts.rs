//! Black-box multi-lane idle-release, pending-work protection, MCP teardown, cold-to-warm wake,
//! native background-terminal cleanup, and non-early-return shutdown contracts (`#1437`, `#1438`,
//! `#1443`).
//!
//! Contracts locked in:
//! 1. `#1437`: Neither normal nor memory-pressure idle sweeps park a lane holding a reserved turn,
//!    active SQLite turn, pending approval request, durable queued prompt, running native
//!    background terminal, recovering background terminal (`RecoveryRequired`), non-resumable
//!    capability, or unsettled control RPC.
//! 2. `#1437`: Eligible idle lanes with attached Artifacts + Agents MCP listeners and connected
//!    clients park once per `(owner, epoch)`, immediately releasing listeners/connections (`0`
//!    surviving ports/threads), and reactivate cleanly across repeated hide/reopen cycles.
//! 3. `#1438` / `#1443`: Native `stop_chat_background_terminals` issues `StopAll`, and
//!    `shutdown_blocking_within` drains every lane, MCP listener, and journal even when one lane
//!    fails shutdown.

#[expect(dead_code, reason = "shared test helper module")]
mod mcp_client;

use std::net::TcpStream;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use mcp_client::{McpClient, method};
use sage_acp_core::{NativeRpcReply, NativeRpcRequest};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use sage_acp_protocol::scheduler::{RuntimeOwner, TreeLease};
use sage_acp_runtime::{NativeRpcCompletionSink, RuntimeHost};
use sage_acp_service::test_support::{
    idle_engine::{IdleEngine, Shutdown},
    open_database,
};
use sage_acp_service::{
    AcpService, ArtifactsMcpServer, ArtifactsMcpTcpHost, ChatQueueStore as _, DurableQueuedPrompt,
    QueuedPromptStatus, StoreArtifactsPort,
};
use sage_db::artifacts::ArtifactStore;

fn make_owner(tag: &str, epoch: u64) -> RuntimeOwner {
    RuntimeOwner {
        project_id: SageProjectId::parse("project-idle").unwrap(),
        chat_id: SageChatId::parse(format!("chat-{tag}")).unwrap(),
        session_id: SageAgentSessionId::parse(format!("session-{tag}")).unwrap(),
        runtime_epoch: RuntimeEpoch::new(epoch).unwrap(),
    }
}

fn seed_lane(
    service: &AcpService,
    lane: usize,
    owner: &RuntimeOwner,
    resumable: bool,
    native_bg_terminals: bool,
    mut engine: IdleEngine,
    attach_lease_to_engine: bool,
) -> (Arc<RuntimeHost>, Option<TreeLease>) {
    let caps = sage_acp_core::test_support::capabilities_json_with(|c| {
        c.resume_session = resumable;
        c.native_background_terminals = native_bg_terminals;
    });
    let conn = service.database().write_connection().unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO projects(id,name,created_at,updated_at,last_opened_at)
         VALUES(?1,'Idle',1,1,1)",
        [owner.project_id.as_str()],
    )
    .unwrap();
    static NEXT_ORDINAL: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
    let ordinal = NEXT_ORDINAL.fetch_add(1, Ordering::Relaxed);
    conn.execute(
        "INSERT OR IGNORE INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at)
         VALUES(?1,?2,?3,'Chat',0,1,1)",
        rusqlite::params![owner.chat_id.as_str(), owner.project_id.as_str(), ordinal],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO workbench_tabs
           (id, project_id, kind, title, position, pinned, dirty, status, metadata_json, created_at, updated_at)
         VALUES(?1, ?2, 'chat', 'Chat', ?3, 0, 0, 'idle', '{}', 1, 1)",
        rusqlite::params![owner.chat_id.as_str(), owner.project_id.as_str(), ordinal],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO chat_tabs(project_id,chat_id,tab_id,attached_at)
         VALUES(?1,?2,?2,1)",
        rusqlite::params![owner.project_id.as_str(), owner.chat_id.as_str()],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
           external_session_id,capabilities_json,state,residency,created_at,updated_at)
         VALUES(?1,?2,?3,0,'fixture',?4,'ext-1',?5,'ready','hot',1,1)",
        rusqlite::params![
            owner.session_id.as_str(),
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            "a".repeat(64),
            caps
        ],
    )
    .unwrap();
    conn.execute(
        "UPDATE agent_sessions SET state='ready', residency='hot', capabilities_json=?2 WHERE id=?1",
        rusqlite::params![owner.session_id.as_str(), caps],
    )
    .unwrap();
    conn.execute(
        "UPDATE session_runtime_epochs SET state='exited', terminal_at=1
         WHERE session_id=?1 AND runtime_epoch < ?2",
        rusqlite::params![owner.session_id.as_str(), owner.runtime_epoch.get() as i64],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,
           state,artifact_digest,started_at)
         VALUES(?1,?2,?3,?4,'running',?5,1)",
        rusqlite::params![
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
            owner.runtime_epoch.get() as i64,
            "d".repeat(64)
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
           client_intent_id,state,delivery_state,created_at,updated_at,terminal_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,'completed','correlated',1,1,1)",
        rusqlite::params![
            format!(
                "turn-done-{}-{}",
                owner.chat_id.as_str(),
                owner.runtime_epoch.get()
            ),
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
            owner.runtime_epoch.get() as i64,
            owner.runtime_epoch.get().saturating_sub(1) as i64,
            format!("completed-{}", owner.runtime_epoch.get()),
        ],
    )
    .unwrap();
    drop(conn);

    let lease = service.reserve_tree_on_lane_for_test(lane, owner.clone());
    let returned_lease = if attach_lease_to_engine {
        engine.tree = Some(lease);
        None
    } else {
        Some(lease)
    };
    let host =
        Arc::new(RuntimeHost::start_with_shutdown_recovery(engine, Arc::new(Shutdown)).unwrap());
    host.activate(owner.clone()).unwrap();
    service.install_runtime_on_lane_for_test(lane, owner.clone(), Arc::clone(&host));
    (host, returned_lease)
}

#[derive(Clone, Copy)]
enum ProtectedCase {
    ReservedTurn,
    ActiveSqliteTurn,
    PendingApprovalRequest,
    QueuedPrompt,
    RunningBackgroundTerminal,
    RecoveringBackgroundTerminal,
    NonResumable,
    UnsettledControlRpc,
}

#[test]
fn idle_and_pressure_sweeps_never_park_protected_work() {
    let cases = [
        ("reserved_turn", ProtectedCase::ReservedTurn),
        ("active_sqlite_turn", ProtectedCase::ActiveSqliteTurn),
        ("pending_approval", ProtectedCase::PendingApprovalRequest),
        ("queued_prompt", ProtectedCase::QueuedPrompt),
        (
            "running_bg_terminal",
            ProtectedCase::RunningBackgroundTerminal,
        ),
        (
            "recovering_bg_terminal",
            ProtectedCase::RecoveringBackgroundTerminal,
        ),
        ("non_resumable", ProtectedCase::NonResumable),
        ("unsettled_control_rpc", ProtectedCase::UnsettledControlRpc),
    ];

    for (name, case) in cases {
        let service =
            AcpService::new(open_database(std::path::Path::new(":memory:")).unwrap()).unwrap();
        let owner = make_owner(name, 1);
        let pending_rpc: Arc<Mutex<Option<NativeRpcCompletionSink>>> = Arc::default();
        let engine = IdleEngine {
            answering: matches!(case, ProtectedCase::UnsettledControlRpc)
                .then(|| Arc::clone(&pending_rpc)),
            runs_command: matches!(case, ProtectedCase::RunningBackgroundTerminal),
            terminals_recovery_required: matches!(
                case,
                ProtectedCase::RecoveringBackgroundTerminal
            ),
            ..Default::default()
        };
        let resumable = !matches!(case, ProtectedCase::NonResumable);
        let native_bg = matches!(
            case,
            ProtectedCase::RunningBackgroundTerminal | ProtectedCase::RecoveringBackgroundTerminal
        );
        let keep_lease = matches!(case, ProtectedCase::ReservedTurn);
        let (host, lease) = seed_lane(
            &service,
            0,
            &owner,
            resumable,
            native_bg,
            engine,
            !keep_lease,
        );

        let _turn_guard = lease.as_ref().map(|l| l.reserve_turn().unwrap());

        if matches!(
            case,
            ProtectedCase::ActiveSqliteTurn | ProtectedCase::PendingApprovalRequest
        ) {
            let conn = service.database().write_connection().unwrap();
            let turn_state = if matches!(case, ProtectedCase::PendingApprovalRequest) {
                "waitingApproval"
            } else {
                "running"
            };
            conn.execute(
                "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
                   client_intent_id,state,delivery_state,created_at,updated_at)
                 VALUES('turn-live',?1,?2,?3,1,1,'live',?4,'correlated',2,2)",
                rusqlite::params![
                    owner.project_id.as_str(),
                    owner.chat_id.as_str(),
                    owner.session_id.as_str(),
                    turn_state
                ],
            )
            .unwrap();
        }
        if matches!(case, ProtectedCase::QueuedPrompt) {
            service
                .database()
                .append_chat_queued_prompt(
                    owner.project_id.as_str(),
                    owner.chat_id.as_str(),
                    DurableQueuedPrompt {
                        id: "q-1".into(),
                        text: "follow up".into(),
                        attached_context: Default::default(),
                        binding_id: "fixture".into(),
                        model_id: None,
                        status: QueuedPromptStatus::Queued,
                    },
                )
                .unwrap();
        }
        let control_thread = matches!(case, ProtectedCase::UnsettledControlRpc).then(|| {
            let h = Arc::clone(&host);
            let o = owner.clone();
            let t = std::thread::spawn(move || {
                h.native_rpc(sage_acp_core::NativeRpcIntent {
                    owner: o,
                    request: NativeRpcRequest::UsageRead,
                })
            });
            let wait_start = Instant::now();
            while pending_rpc.lock().unwrap().is_none() {
                assert!(wait_start.elapsed() < Duration::from_secs(1));
                std::thread::yield_now();
            }
            t
        });

        service.set_shown_chats([]);
        let future = Instant::now() + Duration::from_secs(10 * 60);
        assert_eq!(
            service.release_idle_runtimes_with_pressure(future, false),
            Some(0),
            "{name}: normal idle sweep must not park protected lane"
        );
        assert_eq!(
            service.release_idle_runtimes_with_pressure(future, true),
            Some(0),
            "{name}: pressure sweep must not park protected lane"
        );
        assert!(
            service.holds_lane_for_test(&owner),
            "{name}: protected lane must remain live"
        );

        if let Some(sink) = pending_rpc.lock().unwrap().take() {
            sink.complete(Ok(NativeRpcReply::UsageRead));
        }
        if let Some(t) = control_thread {
            let _ = t.join();
        }
        let _ = service.shutdown_blocking_within(Duration::from_secs(2));
    }
}

#[test]
fn idle_park_tears_down_mcp_and_supports_repeated_cold_to_warm_wake_and_bounded_shutdown() {
    let service =
        AcpService::new(open_database(std::path::Path::new(":memory:")).unwrap()).unwrap();
    let base_transport = sage_acp_service::mcp_transport_stats();

    // 3 hide/reopen cold-to-warm cycles for the same chat across epochs 1..=3.
    for epoch in 1..=3_u64 {
        let owner = make_owner("repeatable", epoch);
        let (_host, _lease) = seed_lane(
            &service,
            0,
            &owner,
            true,
            false,
            IdleEngine::default(),
            true,
        );

        // Attach a live ArtifactsMcpTcpHost with an active connected client to lane 0.
        let store = ArtifactStore::open_in_memory().unwrap();
        let port =
            StoreArtifactsPort::new(store, "project-idle", "chat-repeatable", Arc::default());
        let server = Arc::new(ArtifactsMcpServer::new(Arc::new(port)));
        let tcp = ArtifactsMcpTcpHost::bind().unwrap();
        let (addr, token) = (tcp.addr().to_owned(), tcp.token().to_owned());
        let stop = tcp.stop_handle(Arc::new(AtomicBool::new(false)));
        let serve_stop = stop.clone();
        let serve_thread =
            std::thread::spawn(move || tcp.serve_with_handle(server, serve_stop, || true));
        service.install_artifacts_mcp_stop_on_lane_for_test(0, stop);

        let mut client = McpClient::connect(&addr, &token);
        assert_eq!(
            client.request(&method(epoch, "ping"))["result"],
            serde_json::json!({})
        );
        assert_eq!(service.resource_stats().live_lanes, 1);
        assert_eq!(service.resource_stats().installed_slot_mcp_listeners, 1);

        // Hide the chat -> park after hidden idle timeout -> MCP listener & socket close immediately.
        service.set_shown_chats([]);
        let future = Instant::now() + Duration::from_secs(6 * 60);
        let parked = service.release_idle_runtimes_with_pressure(future, false);
        assert_eq!(parked, Some(1), "epoch {epoch} must park once");
        assert_eq!(
            service.release_idle_runtimes_with_pressure(future, true),
            Some(0),
            "second sweep must not double-release epoch {epoch}"
        );
        serve_thread.join().unwrap();
        assert!(
            TcpStream::connect(&addr).is_err(),
            "MCP port must be closed after park"
        );
        drop(client);

        let stats = service.resource_stats();
        assert_eq!(stats.live_lanes, 0);
        assert_eq!(stats.installed_slot_mcp_listeners, 0);
        assert_eq!(stats.idle_parks_total, epoch);
        assert_eq!(stats.active_mcp_listeners, base_transport.active_listeners);
        assert_eq!(
            stats.active_mcp_connections,
            base_transport.active_connections
        );
    }

    // Native background terminal cleanup + non-early-return shutdown across 2 lanes (1 failing).
    let stop_all_calls = Arc::new(AtomicUsize::new(0));
    let shutdown_ok_calls = Arc::new(AtomicUsize::new(0));
    let failing_owner = make_owner("fail-lane", 1);
    let healthy_owner = make_owner("healthy-lane", 1);
    let (_h0, _l0) = seed_lane(
        &service,
        0,
        &failing_owner,
        true,
        true,
        IdleEngine {
            runs_command: true,
            fail_shutdown: true,
            stop_all_calls: Some(Arc::clone(&stop_all_calls)),
            ..Default::default()
        },
        true,
    );
    let (_h1, _l1) = seed_lane(
        &service,
        1,
        &healthy_owner,
        true,
        true,
        IdleEngine {
            runs_command: true,
            stop_all_calls: Some(Arc::clone(&stop_all_calls)),
            shutdown_calls: Some(Arc::clone(&shutdown_ok_calls)),
            ..Default::default()
        },
        true,
    );

    // Explicit chat background terminal cleanup stops healthy_owner's background terminals.
    assert_eq!(
        service.stop_chat_background_terminals(&healthy_owner.project_id, &healthy_owner.chat_id),
        1
    );
    assert_eq!(stop_all_calls.load(Ordering::Acquire), 1);

    // Shutdown drains ALL lanes (even when lane 0 returns RecoveryRequired) and stops remaining bg terminals.
    let err = service
        .shutdown_blocking_within(Duration::from_secs(5))
        .expect_err("failing lane must still report error");
    assert_eq!(err, sage_acp_runtime::HostError::RecoveryRequired);
    assert_eq!(
        shutdown_ok_calls.load(Ordering::Acquire),
        1,
        "healthy lane must still be shut down when another lane fails"
    );
    assert!(
        stop_all_calls.load(Ordering::Acquire) >= 2,
        "shutdown must stop native background terminals across live lanes"
    );
}
