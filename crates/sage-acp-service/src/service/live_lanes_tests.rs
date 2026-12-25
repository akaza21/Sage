use super::*;
use crate::test_support::{
    block_on, create_chat, create_project_with_chat,
    idle_engine::{IdleEngine, Shutdown},
    open_database, prepare_turn,
};
use sage_acp_core::NativeRpcReply;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    scheduler::{RuntimeOwner, TreeLease},
};
use sage_acp_runtime::NativeRpcCompletionSink;
use std::time::Duration;

type PendingControl = Arc<Mutex<Option<NativeRpcCompletionSink>>>;

fn service() -> AcpService {
    AcpService::new(open_database(std::path::Path::new(":memory:")).unwrap()).unwrap()
}

fn owner(session: &str, epoch: u64) -> RuntimeOwner {
    RuntimeOwner {
        project_id: SageProjectId::parse("project-lanes").unwrap(),
        chat_id: SageChatId::parse(format!("chat-{session}")).unwrap(),
        session_id: SageAgentSessionId::parse(format!("session-{session}")).unwrap(),
        runtime_epoch: RuntimeEpoch::new(epoch).unwrap(),
    }
}

fn claim<'a>(
    service: &'a AcpService,
    owner: &RuntimeOwner,
) -> Result<(Lane<'a>, ActivationClaim<'a>), CodexSessionError> {
    service.claim_activation_lane(owner, Instant::now() + Duration::from_secs(5))
}

fn assert_claims_lane(service: &AcpService, session: &str, lane: usize, case: &str) {
    let (claimed, _claim) = claim(service, &owner(session, 1)).unwrap();
    assert!(
        Arc::ptr_eq(&claimed.runtime, &service.lanes[lane].runtime),
        "{case}: {session} takes lane {lane}"
    );
}

#[test]
fn concurrent_activations_claim_distinct_lanes_until_capacity_is_reached() {
    let service = service();
    let mut claims = Vec::new();
    for index in 0..LIVE_RUNTIME_LANES {
        let candidate = owner(&format!("a{index}"), 1);
        let (lane, claim) = claim(&service, &candidate).expect("a free lane");
        lane.runtime.reserve_start(candidate.clone()).unwrap();
        assert_eq!(
            service.lane_for(&candidate).unwrap().runtime.owner(),
            Some(candidate)
        );
        claims.push(claim);
    }
    let overflow = owner("overflow", 1);
    assert!(matches!(
        claim(&service, &overflow),
        Err(CodexSessionError::Capacity)
    ));
    drop(claims);
    assert!(matches!(
        claim(&service, &overflow),
        Err(CodexSessionError::Capacity)
    ));
    assert!(matches!(
        service.host_for(&overflow),
        Err(RuntimeSlotError::Foreign)
    ));
}

#[test]
fn a_reactivated_session_returns_to_the_lane_that_holds_its_older_epoch() {
    let service = service();
    let first = owner("same", 1);
    service.lanes[1].runtime.reserve_start(first).unwrap();
    let (again, _claim) = claim(&service, &owner("same", 2)).unwrap();
    assert!(Arc::ptr_eq(&again.runtime, &service.lanes[1].runtime));
}

struct AlwaysPublished;

impl sage_acp_runtime::ProjectionPublisher for AlwaysPublished {
    fn publish_committed(
        &self,
        _: sage_acp_core::ProjectionChangedV1,
    ) -> Result<sage_acp_runtime::ProjectionPublishStatus, sage_acp_runtime::ProjectionPublishError>
    {
        Ok(sage_acp_runtime::ProjectionPublishStatus::Published)
    }
}

#[test]
fn durable_activation_admits_at_most_the_live_tree_limit() {
    use sage_acp_protocol::contract::ClientIntentId;
    use sage_acp_store::{ActivateSessionCommand, StartSessionCommand, StoreError};
    block_on(async {
        let database = open_database(std::path::Path::new(":memory:")).unwrap();
        let project = create_project_with_chat(&database, &std::env::current_dir().unwrap());
        let project_id = SageProjectId::parse(&project.id).unwrap();
        let service = AcpService::new_with_registry_publisher_for_test(
            database.clone(),
            Arc::new(crate::service::registry::BindingRegistry::default()),
            Arc::new(AlwaysPublished),
        )
        .unwrap();
        let mut leases = Vec::new();
        for index in 0..=LIVE_RUNTIME_LANES {
            let chat_id = SageChatId::parse(create_chat(&database, &project.id)).unwrap();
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
                owner: RuntimeOwner {
                    project_id: project_id.clone(),
                    chat_id,
                    session_id: started.session_id,
                    runtime_epoch: RuntimeEpoch::new(1).unwrap(),
                },
                expected_projection_revision: started.projection_revision,
                client_intent_id: ClientIntentId::new(),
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
                        sage_acp_runtime::JournalError::Store(StoreError::Conflict("runtimeEpoch"))
                    )
                ));
            }
        }
    });
}

fn idle_lane(service: &AcpService, index: usize) -> TreeLease {
    occupied_lane(service, index, true, true, IdleEngine::default())
}

fn occupied_lane(
    service: &AcpService,
    index: usize,
    resumable: bool,
    completed: bool,
    engine: IdleEngine,
) -> TreeLease {
    let owner = owner(&format!("idle-{index}"), 1);
    let capabilities = sage_acp_core::test_support::capabilities_json_with(|capabilities| {
        capabilities.resume_session = resumable;
        capabilities.native_background_terminals = engine.runs_command;
    });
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
        sage_acp_runtime::RuntimeHost::start_with_shutdown_recovery(engine, Arc::new(Shutdown))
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

type OccupyLane = fn(&AcpService) -> TreeLease;

#[test]
fn making_room_takes_the_oldest_idle_chat_whose_context_survives() {
    let cases: [(&str, OccupyLane); 3] = [
        ("not resumable", |service| {
            occupied_lane(service, 0, false, true, IdleEngine::default())
        }),
        ("never used", |service| {
            occupied_lane(service, 0, true, false, IdleEngine::default())
        }),
        ("running a background command", |service| {
            let engine = IdleEngine {
                runs_command: true,
                ..Default::default()
            };
            occupied_lane(service, 0, true, true, engine)
        }),
    ];
    for (case, occupy_first_lane) in cases {
        let service = service();
        let _first = occupy_first_lane(&service);
        let _others: Vec<_> = (1..LIVE_RUNTIME_LANES)
            .map(|index| idle_lane(&service, index))
            .collect();
        assert_claims_lane(&service, "new", 1, case);
        assert_claims_lane(&service, "idle-0", 0, case);
    }

    let service = service();
    let leases: Vec<_> = (0..LIVE_RUNTIME_LANES)
        .map(|index| idle_lane(&service, index))
        .collect();
    let _turn = leases[0].reserve_turn().unwrap();
    assert_claims_lane(&service, "new", 1, "a reserved turn");
    let second = &service.lanes[1].runtime;
    second.mark_recovery(&owner("idle-1", 1)).unwrap();
    assert_claims_lane(&service, "new", 2, "an unavailable runtime");
}

#[test]
fn retained_recovery_cannot_starve_resumable_idle_capacity() {
    let service = service();
    *service.lanes[0].codex_recovery.lock().unwrap() =
        Some(PendingCodexRecovery::ActivationCommitted {
            owner: owner("broken", 1),
        });
    let _leases: Vec<_> = (1..LIVE_RUNTIME_LANES)
        .map(|index| idle_lane(&service, index))
        .collect();
    assert_claims_lane(&service, "new", 1, "retained recovery");
}

#[test]
fn releasing_a_chat_with_a_reserved_turn_is_refused_and_keeps_its_runtime() {
    let service = service();
    let lease = idle_lane(&service, 0);
    let _turn = lease.reserve_turn().unwrap();
    let owner = owner("idle-0", 1);
    let refused = service.release_chat_runtime(
        &owner.project_id,
        &owner.chat_id,
        explicit_close_deadline(),
        || true,
    );
    assert_eq!(refused, Err(ChatRuntimeRelease::TurnRunning));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let of_project =
        |project: &SageProjectId| runtime.block_on(service.release_project_runtimes(project));
    assert_eq!(
        of_project(&owner.project_id),
        Err(ChatRuntimeRelease::TurnRunning)
    );
    assert_eq!(of_project(&SageProjectId::parse("other").unwrap()), Ok(()));
    assert!(service.lanes[0].scheduler.active().is_some());
    assert!(!service.lanes[0].activating.load(Ordering::Acquire));
}

fn answering_lane(service: &AcpService, index: usize) -> (TreeLease, PendingControl) {
    let pending = PendingControl::default();
    let engine = IdleEngine {
        answering: Some(Arc::clone(&pending)),
        ..Default::default()
    };
    (occupied_lane(service, index, true, true, engine), pending)
}

fn answering_control(
    service: &AcpService,
    index: usize,
    pending: &PendingControl,
) -> std::thread::JoinHandle<Result<NativeRpcReply, sage_acp_runtime::HostError>> {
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
fn an_idle_runtime_answering_a_control_is_neither_evicted_nor_archived() {
    let service = service();
    let (_answering, pending) = answering_lane(&service, 0);
    let _others: Vec<_> = (1..LIVE_RUNTIME_LANES)
        .map(|index| idle_lane(&service, index))
        .collect();
    let control = answering_control(&service, 0, &pending);
    let (lane, _claim) = claim(&service, &owner("new", 1)).unwrap();
    assert!(Arc::ptr_eq(&lane.runtime, &service.lanes[1].runtime));
    let evicted = lane.runtime.for_owner(&owner("idle-1", 1)).unwrap();
    assert!(evicted.claim_idle_park().is_none());
    drop(lane);
    assert!(
        evicted.claim_idle_park().is_some(),
        "an unused eviction lets go"
    );

    let owner = owner("idle-0", 1);
    let refusal = service.release_chat_runtime(
        &owner.project_id,
        &owner.chat_id,
        explicit_close_deadline(),
        || true,
    );
    assert_eq!(refusal, Err(ChatRuntimeRelease::ControlRunning));
    assert!(service.lanes[0].scheduler.active().is_some());
    let answer = pending.lock().unwrap().take().unwrap();
    answer.complete(Ok(NativeRpcReply::UsageRead));
    assert_eq!(control.join().unwrap(), Ok(NativeRpcReply::UsageRead));
}

#[test]
fn a_full_house_says_if_it_is_answering_or_cannot_be_resumed() {
    let answering = service();
    let lanes: Vec<_> = (0..LIVE_RUNTIME_LANES)
        .map(|index| answering_lane(&answering, index))
        .collect();
    let controls: Vec<_> = (0..LIVE_RUNTIME_LANES)
        .map(|index| answering_control(&answering, index, &lanes[index].1))
        .collect();
    assert!(matches!(
        claim(&answering, &owner("new", 1)),
        Err(CodexSessionError::CapacityAnswering)
    ));
    for (control, (_, pending)) in controls.into_iter().zip(&lanes) {
        let answer = pending.lock().unwrap().take().unwrap();
        answer.complete(Ok(NativeRpcReply::UsageRead));
        assert!(control.join().unwrap().is_ok());
    }
    assert_claims_lane(&answering, "new", 0, "answered");

    let not_resumable = service();
    let _leases: Vec<_> = (0..LIVE_RUNTIME_LANES)
        .map(|index| occupied_lane(&not_resumable, index, false, true, IdleEngine::default()))
        .collect();
    assert!(matches!(
        claim(&not_resumable, &owner("new", 1)),
        Err(CodexSessionError::Capacity)
    ));
}

enum SessionFailure {
    ReadBeforeSend,
    LostWhileSending,
    ProcessGoneBeforeWrite,
    AlreadyFailed,
}

fn send_on_a_failing_session(failure: SessionFailure) -> CodexSessionError {
    let service = AcpService::new_with_registry_publisher_for_test(
        open_database(std::path::Path::new(":memory:")).unwrap(),
        Arc::new(crate::service::registry::BindingRegistry::default()),
        Arc::new(AlwaysPublished),
    )
    .unwrap();
    let owner = owner("idle-0", 1);
    let turn = sage_acp_protocol::contract::SageTurnId::parse("turn-unsent").unwrap();
    let pending = PendingControl::default();
    let engine = IdleEngine {
        answering: Some(Arc::clone(&pending)),
        prepares: Some(turn.clone()),
        process_gone: matches!(failure, SessionFailure::ProcessGoneBeforeWrite),
        ..Default::default()
    };
    let lease = occupied_lane(&service, 0, true, false, engine);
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
            command: prepare_turn(&owner),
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
fn a_message_on_a_failing_session_stops_running_and_says_if_it_may_have_arrived() {
    for failure in [
        SessionFailure::ReadBeforeSend,
        SessionFailure::ProcessGoneBeforeWrite,
        SessionFailure::AlreadyFailed,
    ] {
        assert!(matches!(
            send_on_a_failing_session(failure),
            CodexSessionError::Recovery
        ));
    }
    assert!(matches!(
        send_on_a_failing_session(SessionFailure::LostWhileSending),
        CodexSessionError::DeliveryUnknown
    ));
}
