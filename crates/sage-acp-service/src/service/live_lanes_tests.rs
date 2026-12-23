use super::*;
use crate::test_support::ChatCreateStore;
use crate::test_support::ProjectCreateStore;
use crate::test_support::WorkbenchStore;
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId};
use std::time::Duration;

#[path = "live_lanes_test_engine.rs"]
mod engine;

fn activation_deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn service() -> AcpService {
    let database =
        crate::test_support::open_database(std::path::Path::new(":memory:")).expect("database");
    AcpService::new(database).expect("service")
}

fn owner(session: &str, epoch: u64) -> RuntimeOwner {
    RuntimeOwner {
        project_id: SageProjectId::parse("project-lanes").unwrap(),
        chat_id: SageChatId::parse(format!("chat-{session}")).unwrap(),
        session_id: SageAgentSessionId::parse(format!("session-{session}")).unwrap(),
        runtime_epoch: RuntimeEpoch::new(epoch).unwrap(),
    }
}

#[test]
fn the_lane_count_is_the_frozen_live_tree_limit_and_above_one() {
    let service = service();
    assert_eq!(service.lanes.len(), LIVE_RUNTIME_LANES);
    assert_eq!(
        LIVE_RUNTIME_LANES as u64,
        sage_core::limits::LIMITS.process.operational_live_trees
    );
    const { assert!(LIVE_RUNTIME_LANES > 1, "B2 requires concurrent live chats") };
}

#[test]
fn concurrent_activations_claim_distinct_lanes_until_capacity_is_reached() {
    let service = service();
    let mut claims = Vec::new();
    for index in 0..LIVE_RUNTIME_LANES {
        let candidate = owner(&format!("a{index}"), 1);
        let (lane, claim) = service
            .claim_activation_lane(&candidate, activation_deadline())
            .expect("a free lane");
        lane.runtime.reserve_start(candidate.clone()).unwrap();
        assert_eq!(
            service.lane_for(&candidate).unwrap().runtime.owner(),
            Some(candidate)
        );
        claims.push(claim);
    }
    assert!(matches!(
        service.claim_activation_lane(&owner("overflow", 1), activation_deadline()),
        Err(CodexSessionError::Capacity)
    ));
    drop(claims);
    assert!(matches!(
        service.claim_activation_lane(&owner("overflow", 1), activation_deadline()),
        Err(CodexSessionError::Capacity)
    ));
}

#[test]
fn a_reactivated_session_returns_to_the_lane_that_holds_its_older_epoch() {
    let service = service();
    let first = owner("same", 1);
    let (lane, claim) = service
        .claim_activation_lane(&owner("other", 1), activation_deadline())
        .unwrap();
    drop(claim);
    drop(lane);
    let (held, claim) = service
        .claim_activation_lane(&first, activation_deadline())
        .unwrap();
    held.runtime.reserve_start(first.clone()).unwrap();
    drop(claim);
    let (again, _claim) = service
        .claim_activation_lane(&owner("same", 2), activation_deadline())
        .unwrap();
    assert!(Arc::ptr_eq(&again.runtime, &held.runtime));
}

#[test]
fn an_unknown_owner_routes_to_no_lane() {
    let service = service();
    let held = owner("held", 1);
    service
        .lane_at(1)
        .runtime
        .reserve_start(held.clone())
        .unwrap();
    assert!(service.lane_for(&owner("unknown", 1)).is_none());
    assert!(matches!(
        service.host_for(&owner("unknown", 1)),
        Err(RuntimeSlotError::Foreign)
    ));
    assert!(Arc::ptr_eq(
        &service.lane_for(&held).unwrap().runtime,
        &service.lane_at(1).runtime
    ));
}

#[test]
fn durable_activation_admits_at_most_the_live_tree_limit() {
    use sage_acp_protocol::contract::ClientIntentId;
    use sage_acp_store::{ActivateSessionCommand, StartSessionCommand, StoreError};
    crate::test_support::block_on(async {
        let database =
            crate::test_support::open_database(std::path::Path::new(":memory:")).unwrap();
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        let project = database.create_project_with_chat(&root).unwrap();
        let project_id = SageProjectId::parse(project.id.clone()).unwrap();
        let service = AcpService::new_with_registry_publisher_for_test(
            database.clone(),
            Arc::new(crate::service::registry::BindingRegistry::default()),
            Arc::new(AlwaysPublished),
        )
        .unwrap();
        let chats: Vec<SageChatId> = (0..=LIVE_RUNTIME_LANES)
            .map(|_| {
                let snapshot = database.bootstrap_snapshot().unwrap();
                SageChatId::parse(
                    database
                        .create_chat(&sage_domain::chat::ProjectLayoutRequest {
                            project_id: project.id.clone(),
                            tabs: snapshot.tabs,
                            active_tab_id: snapshot.active_tab_id,
                            selected_root_id: snapshot.selected_root_id,
                            selected_resource: snapshot.selected_resource,
                        })
                        .unwrap(),
                )
                .unwrap()
            })
            .collect();
        let mut leases = Vec::new();
        for (index, chat_id) in chats.into_iter().enumerate() {
            let revision = service
                .load_chat_page(project_id.clone(), chat_id.clone(), None)
                .unwrap()
                .projection_revision;
            let started = service
                .session_starts
                .start_session(
                    StartSessionCommand::for_test(
                        project_id.clone(),
                        chat_id.clone(),
                        "test-lanes",
                    )
                    .revision(revision)
                    .digest("11".repeat(32))
                    .now(sage_core::time::now_millis()),
                )
                .await
                .unwrap();
            let command = ActivateSessionCommand {
                project_id: project_id.clone(),
                chat_id,
                expected_projection_revision: started.projection_revision,
                client_intent_id: ClientIntentId::new(),
                session_id: started.session_id,
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                artifact_digest: "22".repeat(32),
                now_millis: sage_core::time::now_millis(),
            };
            if index < LIVE_RUNTIME_LANES {
                leases.push(
                    service
                        .lane_at(index)
                        .sessions
                        .activate_session(command)
                        .await
                        .unwrap(),
                );
            } else {
                let failure = service
                    .session_starts
                    .activate_session(command)
                    .await
                    .expect_err("the store refuses a live tree beyond the limit");
                assert!(matches!(
                    failure.error,
                    sage_acp_runtime::SessionCoordinatorError::Journal(
                        sage_acp_runtime::JournalError::Store(StoreError::Conflict {
                            resource: "runtimeEpoch"
                        })
                    )
                ));
            }
        }
        assert_eq!(leases.len(), LIVE_RUNTIME_LANES);
    });
}
struct AlwaysPublished;

fn idle_lane(
    service: &AcpService,
    index: usize,
    resumable: bool,
) -> sage_acp_protocol::scheduler::TreeLease {
    occupied_lane(service, index, resumable, true)
}

fn occupied_lane(
    service: &AcpService,
    index: usize,
    resumable: bool,
    completed: bool,
) -> sage_acp_protocol::scheduler::TreeLease {
    occupied_lane_with(
        service,
        index,
        resumable,
        completed,
        engine::IdleEngine::default(),
    )
}

fn occupied_lane_with(
    service: &AcpService,
    index: usize,
    resumable: bool,
    completed: bool,
    engine: engine::IdleEngine,
) -> sage_acp_protocol::scheduler::TreeLease {
    let owner = owner(&format!("idle-{index}"), 1);
    let capabilities = serde_json::json!({
        "schemaVersion":1,"protocolVersion":"test","newSession":true,
        "resumeSession":resumable,"loadSession":false,"closeSession":true,
        "prompt":true,"cancel":true,"nativeSessionFork":false,"activeTurnSteer":false,
        "childConversationProjection":false,"childTranscriptRead":false,
        "collaborationEventProjection":false,"multiRootExtensionSchemaId":null,
        "modelCount":0,"configCount":0
    })
    .to_string();
    let connection = service.database.connection();
    connection.execute("INSERT OR IGNORE INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('project-lanes','Lanes',1,1,1)", []).unwrap();
    connection.execute("INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES(?1,'project-lanes',?2,'Idle',0,1,1)", rusqlite::params![owner.chat_id.as_str(),index as i64]).unwrap();
    connection.execute("INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,created_at,updated_at) VALUES(?1,'project-lanes',?2,0,'fixture',?3,'external',?4,'ready','hot',1,1)", rusqlite::params![owner.session_id.as_str(),owner.chat_id.as_str(),"a".repeat(64),capabilities]).unwrap();
    connection.execute("INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at) VALUES('project-lanes',?1,?2,1,'running',?3,1)",rusqlite::params![owner.chat_id.as_str(),owner.session_id.as_str(),"d".repeat(64)]).unwrap();
    if completed {
        connection.execute("INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at,terminal_at) VALUES(?1,'project-lanes',?2,?3,1,0,'completed','completed','correlated',1,1,1)",rusqlite::params![format!("turn-{index}"),owner.chat_id.as_str(),owner.session_id.as_str()]).unwrap();
    }
    drop(connection);
    let host = Arc::new(
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(
            engine,
            Arc::new(engine::Shutdown),
        )
        .unwrap(),
    );
    host.activate(owner.clone()).unwrap();
    service.lanes[index]
        .runtime
        .claim(owner.clone(), host)
        .unwrap();
    service.lanes[index]
        .last_activation
        .store(index as u64, Ordering::Release);
    service.lanes[index].scheduler.reserve_tree(owner).unwrap()
}

#[test]
fn lru_eviction_skips_non_resumable_conversations_and_uses_the_oldest_resumable_idle() {
    let service = service();
    let _leases: Vec<_> = (0..LIVE_RUNTIME_LANES)
        .map(|index| idle_lane(&service, index, index != 0))
        .collect();
    let (lane, _claim) = service
        .claim_activation_lane(&owner("new", 1), activation_deadline())
        .unwrap();
    assert!(Arc::ptr_eq(&lane.runtime, &service.lanes[1].runtime));
}

#[test]
fn making_room_keeps_a_runtime_with_a_running_background_command() {
    let service = service();
    let runs_command = |index| {
        let engine = engine::IdleEngine {
            runs_command: true,
            ..Default::default()
        };
        let lease = occupied_lane_with(&service, index, true, true, engine);
        service.database.connection().execute("UPDATE agent_sessions SET capabilities_json=json_set(capabilities_json,'$.nativeBackgroundTerminals',json('true')) WHERE chat_id=?1", [owner(&format!("idle-{index}"), 1).chat_id.as_str()]).unwrap();
        lease
    };
    let mut leases = vec![runs_command(0)];
    leases.extend((1..LIVE_RUNTIME_LANES).map(|index| idle_lane(&service, index, true)));
    let (lane, _claim) = service
        .claim_activation_lane(&owner("new", 1), activation_deadline())
        .unwrap();
    assert!(Arc::ptr_eq(&lane.runtime, &service.lanes[1].runtime));
    let (same, _claim) = service
        .claim_activation_lane(&owner("idle-0", 1), activation_deadline())
        .unwrap();
    assert!(Arc::ptr_eq(&same.runtime, &service.lanes[0].runtime));
}

#[test]
fn non_resumable_idle_conversations_report_capacity_instead_of_losing_context() {
    let service = service();
    let _leases: Vec<_> = (0..LIVE_RUNTIME_LANES)
        .map(|index| idle_lane(&service, index, false))
        .collect();
    assert!(matches!(
        service.claim_activation_lane(&owner("new", 1), activation_deadline()),
        Err(CodexSessionError::Capacity)
    ));
    let (same, _claim) = service
        .claim_activation_lane(&owner("idle-0", 1), activation_deadline())
        .unwrap();
    assert!(Arc::ptr_eq(&same.runtime, &service.lanes[0].runtime));
}

#[test]
fn retained_recovery_cannot_starve_resumable_idle_capacity() {
    let service = service();
    *service.lanes[0].codex_recovery.lock().unwrap() =
        Some(PendingCodexRecovery::ActivationCommitted {
            owner: owner("broken", 1),
        });
    let _leases: Vec<_> = (1..LIVE_RUNTIME_LANES)
        .map(|index| idle_lane(&service, index, true))
        .collect();
    let (lane, _claim) = service
        .claim_activation_lane(&owner("new", 1), activation_deadline())
        .unwrap();
    assert!(Arc::ptr_eq(&lane.runtime, &service.lanes[1].runtime));
}

#[test]
fn a_reserved_turn_is_never_an_idle_eviction_candidate() {
    let service = service();
    let leases: Vec<_> = (0..LIVE_RUNTIME_LANES)
        .map(|index| idle_lane(&service, index, true))
        .collect();
    let _turn = leases[0].reserve_turn().unwrap();
    let (lane, _claim) = service
        .claim_activation_lane(&owner("new", 1), activation_deadline())
        .unwrap();
    assert!(Arc::ptr_eq(&lane.runtime, &service.lanes[1].runtime));
}

#[test]
fn releasing_a_chat_with_a_reserved_turn_is_refused_and_keeps_its_runtime() {
    let service = service();
    let lease = idle_lane(&service, 0, true);
    let _turn = lease.reserve_turn().unwrap();
    let owner = owner("idle-0", 1);
    assert_eq!(
        service.release_chat_runtime(
            &owner.project_id,
            &owner.chat_id,
            explicit_close_deadline(),
            || true
        ),
        Err(ChatRuntimeRelease::TurnRunning)
    );
    assert!(service.lanes[0].scheduler.active().is_some());
    assert!(!service.lanes[0].activating.load(Ordering::Acquire));
}

fn answering_control(
    service: &AcpService,
    index: usize,
    pending: &Arc<Mutex<Option<sage_acp_runtime::NativeRpcCompletionSink>>>,
) -> std::thread::JoinHandle<Result<sage_acp_core::NativeRpcReply, sage_acp_runtime::HostError>> {
    let owner = owner(&format!("idle-{index}"), 1);
    let host = service.lanes[index].runtime.for_owner(&owner).unwrap();
    let control = std::thread::spawn(move || {
        host.native_rpc(sage_acp_core::NativeRpcIntent {
            owner,
            request: sage_acp_core::NativeRpcRequest::UsageRead,
        })
    });
    let started = Instant::now();
    while pending.lock().unwrap().is_none() {
        assert!(started.elapsed() < Duration::from_secs(1));
        std::thread::yield_now();
    }
    control
}

#[test]
fn an_idle_runtime_answering_a_control_is_passed_over_for_eviction() {
    let service = service();
    let pending = Arc::new(Mutex::new(None));
    let answering = engine::IdleEngine {
        answering: Some(Arc::clone(&pending)),
        ..Default::default()
    };
    let mut leases = vec![occupied_lane_with(&service, 0, true, true, answering)];
    leases.extend((1..LIVE_RUNTIME_LANES).map(|index| idle_lane(&service, index, true)));
    let control = answering_control(&service, 0, &pending);
    let (lane, _claim) = service
        .claim_activation_lane(&owner("new", 1), activation_deadline())
        .unwrap();
    assert!(Arc::ptr_eq(&lane.runtime, &service.lanes[1].runtime));
    let evicted = service.lanes[1]
        .runtime
        .for_owner(&owner("idle-1", 1))
        .unwrap();
    assert!(evicted.claim_idle_park().is_none());
    pending
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .complete(Ok(sage_acp_core::NativeRpcReply::UsageRead));
    assert_eq!(
        control.join().unwrap(),
        Ok(sage_acp_core::NativeRpcReply::UsageRead),
        "the passed-over runtime answered its control"
    );
    drop(lane);
    assert!(
        evicted.claim_idle_park().is_some(),
        "an unused eviction lets go"
    );
}

#[test]
fn a_full_house_of_runtimes_answering_controls_says_so() {
    let service = service();
    let mut leases = Vec::new();
    let mut answers = Vec::new();
    for index in 0..LIVE_RUNTIME_LANES {
        let pending = Arc::new(Mutex::new(None));
        let answering = engine::IdleEngine {
            answering: Some(Arc::clone(&pending)),
            ..Default::default()
        };
        leases.push(occupied_lane_with(&service, index, true, true, answering));
        answers.push((answering_control(&service, index, &pending), pending));
    }
    assert!(matches!(
        service.claim_activation_lane(&owner("new", 1), activation_deadline()),
        Err(CodexSessionError::CapacityAnswering)
    ));
    for (control, pending) in answers {
        let answer = pending.lock().unwrap().take().unwrap();
        answer.complete(Ok(sage_acp_core::NativeRpcReply::UsageRead));
        assert!(control.join().unwrap().is_ok());
    }
    let (lane, _claim) = service
        .claim_activation_lane(&owner("new", 1), activation_deadline())
        .unwrap();
    assert!(Arc::ptr_eq(&lane.runtime, &service.lanes[0].runtime));
}

#[test]
fn archiving_a_chat_whose_harness_is_answering_a_control_says_so() {
    let service = service();
    let pending = Arc::new(Mutex::new(None));
    let answering = engine::IdleEngine {
        answering: Some(Arc::clone(&pending)),
        ..Default::default()
    };
    let _lease = occupied_lane_with(&service, 0, true, true, answering);
    let control = answering_control(&service, 0, &pending);
    let owner = owner("idle-0", 1);
    let refusal = service.release_chat_runtime(
        &owner.project_id,
        &owner.chat_id,
        explicit_close_deadline(),
        || true,
    );
    assert_eq!(refusal, Err(ChatRuntimeRelease::ControlRunning));
    assert_eq!(
        ChatRuntimeRelease::ControlRunning.message("archiving"),
        "This Chat's agent is still answering a request; try archiving it again"
    );
    assert!(service.lanes[0].scheduler.active().is_some());
    pending
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .complete(Ok(sage_acp_core::NativeRpcReply::UsageRead));
    assert!(control.join().unwrap().is_ok());
}

enum SessionFailure {
    ReadBeforeSend,
    LostWhileSending,
    ProcessGoneBeforeWrite,
    AlreadyFailed,
}

fn send_on_a_failing_session(failure: SessionFailure) -> CodexSessionError {
    let service = AcpService::new_with_registry_publisher_for_test(
        crate::test_support::open_database(std::path::Path::new(":memory:")).unwrap(),
        Arc::new(crate::service::registry::BindingRegistry::default()),
        Arc::new(AlwaysPublished),
    )
    .unwrap();
    let owner = owner("idle-0", 1);
    let turn = sage_acp_protocol::contract::SageTurnId::parse("turn-unsent").unwrap();
    let pending = Arc::new(Mutex::new(None));
    let engine = engine::IdleEngine {
        answering: Some(Arc::clone(&pending)),
        prepares: Some(turn.clone()),
        process_gone: matches!(failure, SessionFailure::ProcessGoneBeforeWrite),
        runs_command: false,
    };
    let lease = occupied_lane_with(&service, 0, true, false, engine);
    service.database.connection().execute("INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at) VALUES(?1,'project-lanes',?2,?3,1,0,'unsent','queued','notWritten',1,1)", rusqlite::params![turn.as_str(),owner.chat_id.as_str(),owner.session_id.as_str()]).unwrap();
    service.database.connection().execute("INSERT INTO acp_project_usage(project_id,chat_count,session_count,turn_count,item_count,fact_count,payload_bytes,revision) VALUES('project-lanes',1,1,1,0,0,0,0)", []).unwrap();
    service.database.connection().execute("INSERT INTO acp_session_usage(project_id,chat_id,session_id,turn_count,item_count,item_bytes,fact_count,fact_bytes,payload_bytes,revision) VALUES('project-lanes',?1,?2,1,0,0,0,0,0,0)", [owner.chat_id.as_str(),owner.session_id.as_str()]).unwrap();
    let read = matches!(failure, SessionFailure::ReadBeforeSend)
        .then(|| answering_control(&service, 0, &pending));
    if matches!(failure, SessionFailure::AlreadyFailed) {
        let host = service.lanes[0].runtime.for_owner(&owner).unwrap();
        service.retain_config_effect_recovery(owner.clone(), host);
    }

    let refused = service
        .send_session_turn(sage_acp_runtime::HostPromptIntent {
            command: sage_acp_store::PrepareTurnCommand {
                project_id: owner.project_id.clone(),
                project_generation: sage_acp_protocol::contract::ProjectGeneration::new(1).unwrap(),
                chat_id: owner.chat_id.clone(),
                session_id: owner.session_id.clone(),
                runtime_epoch: owner.runtime_epoch,
                expected_projection_revision: sage_acp_protocol::contract::ProjectionRevision::ZERO,
                client_intent_id: sage_acp_protocol::contract::ClientIntentId::new(),
                prompt: sage_acp_core::Prompt::new("prompt", "unsent").unwrap(),
                now_millis: 2,
            },
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        })
        .unwrap_err();

    assert!(read.is_none_or(|read| read.join().unwrap().is_err()));
    assert!(
        service.turn_is_terminal(&owner, &turn),
        "the unsent turn no longer runs"
    );
    assert!(
        service.lane_for(&owner).is_none(),
        "the next send starts fresh"
    );
    drop(lease);
    refused.error
}

#[test]
fn a_message_prepared_on_a_session_that_then_failed_stops_running_and_can_be_sent_again() {
    assert!(matches!(
        send_on_a_failing_session(SessionFailure::ReadBeforeSend),
        CodexSessionError::Recovery
    ));
}

#[test]
fn a_message_whose_process_ended_before_the_write_can_be_sent_again() {
    assert!(matches!(
        send_on_a_failing_session(SessionFailure::ProcessGoneBeforeWrite),
        CodexSessionError::Recovery
    ));
}

#[test]
fn a_message_on_a_session_that_already_failed_can_be_sent_again() {
    assert!(matches!(
        send_on_a_failing_session(SessionFailure::AlreadyFailed),
        CodexSessionError::Recovery
    ));
}

#[test]
fn a_message_lost_while_sending_stops_running_and_may_have_been_delivered() {
    assert!(matches!(
        send_on_a_failing_session(SessionFailure::LostWhileSending),
        CodexSessionError::DeliveryUnknown
    ));
}

#[test]
fn never_used_or_unavailable_idle_hosts_do_not_block_parkable_capacity() {
    let service = service();
    let _leases: Vec<_> = (0..LIVE_RUNTIME_LANES)
        .map(|index| occupied_lane(&service, index, true, index != 0))
        .collect();
    let first = owner("idle-1", 1);
    service.lanes[1].runtime.mark_recovery(&first).unwrap();
    let (lane, _claim) = service
        .claim_activation_lane(&owner("new", 1), activation_deadline())
        .unwrap();
    assert!(Arc::ptr_eq(&lane.runtime, &service.lanes[2].runtime));
}

impl sage_acp_runtime::ProjectionPublisher for AlwaysPublished {
    fn publish_committed(
        &self,
        _: sage_acp_core::ProjectionChangedV1,
    ) -> Result<sage_acp_runtime::ProjectionPublishStatus, sage_acp_runtime::ProjectionPublishError>
    {
        Ok(sage_acp_runtime::ProjectionPublishStatus::Published)
    }
}
