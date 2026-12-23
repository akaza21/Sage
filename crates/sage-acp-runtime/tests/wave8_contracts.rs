//! Black-box contract tests for Wave 8 runtime fixes:
//! 1. S-02: `SqliteAdapterBatchJournal` accepts a batch with a 4-step plan and parallel
//!    subagents emitting `ChildTurnStatus { status: TurnState::Running }`, then terminal
//!    `Completed` and `Cancelled` child statuses, without `ScopeOrShape` teardown.
//! 2. S-07: `SendCoordinator::open_harness_turn` succeeds when `ProjectIntentAuthority`
//!    reports the active harness turn mode from `HarnessTurnAccessRegistry`, and refuses
//!    with `CoordinatorError::Intent` when unset.

use std::path::Path;
use std::sync::Arc;

use sage_acp_core::{
    ActiveTurnIntent, HarnessTurnAccessRegistry, HarnessTurnAuthority, IntentSnapshot,
    ProjectionChangedV1, PumpIntent,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        BoundedVec, ClientIntentId, ProjectGeneration, ProjectionRevision, RuntimeEpoch, SafeText,
        SageChatId, SageProjectId,
    },
    intent::{
        BindingId, CapabilitySnapshotV1, ExternalId, NormalizedPayload, NormalizedPlanEntry,
        NormalizedPlanState,
    },
    lifecycle::{ItemLifecycle, ServerRequestState, TurnState},
    permissions::PermissionDecision,
    scheduler::{RuntimeOwner, Scheduler},
};
use sage_acp_runtime::{
    AdapterBatchJournal, AdapterPump, CoordinatorError, DurableAdapterEvent, JournalHandle,
    JournalLane, ProjectIntentAuthority, ProjectionPublishError, ProjectionPublishStatus,
    ProjectionPublisher, SendCoordinator, SqliteAdapterBatchJournal, TurnNotice, TurnScope,
};
use sage_acp_store::{
    ActivateSessionCommand, CompleteActivationCommand, DatabaseAcpStore, ItemContent,
    PENDING_CAPABILITIES_JSON, PrepareTurnCommand, RequestStateCommand, SendObservation,
    StartSessionCommand, StoreMutation, TurnMutationCommand, activate_session, begin_send,
    complete_activation, hex_digest, insert_chat_records, insert_project_row, load_chat_page,
    open_migrated_database, prepare_turn, record_send_observation, recover_after_restart,
    seed_empty_project, start_session,
};
use sage_binding_claude::sdk::test_support::ready_for;
use serde_json::{Value, json};

struct NoopPublisher;
impl ProjectionPublisher for NoopPublisher {
    fn publish_committed(
        &self,
        _event: ProjectionChangedV1,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        Ok(ProjectionPublishStatus::Published)
    }

    fn publish_committed_with(
        &self,
        _event: ProjectionChangedV1,
        _notice: TurnNotice,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        Ok(ProjectionPublishStatus::Published)
    }
}

struct RegistryAuthority {
    registry: Arc<HarnessTurnAccessRegistry>,
    runtime_key: usize,
}

impl ProjectIntentAuthority for RegistryAuthority {
    fn current_snapshot(&self, _command: &PrepareTurnCommand) -> Option<IntentSnapshot> {
        None
    }

    fn harness_turn_mode(&self, owner: &RuntimeOwner) -> Option<&'static str> {
        self.registry
            .lookup(
                self.runtime_key,
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
            )?
            .1
    }

    fn harness_turn_access(&self, owner: &RuntimeOwner) -> Option<SessionAccessMode> {
        Some(
            self.registry
                .lookup(
                    self.runtime_key,
                    owner.project_id.as_str(),
                    owner.chat_id.as_str(),
                )?
                .0,
        )
    }
}

fn setup_running_turn() -> (
    sage_db::database::Database,
    PumpIntent,
    RuntimeOwner,
    sage_acp_protocol::contract::SageTurnId,
) {
    let db = open_migrated_database(
        Path::new(":memory:"),
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(500),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .expect("open migrated db");
    let mut conn = db.write_connection().unwrap();
    {
        let tx = conn.transaction().unwrap();
        insert_project_row(&tx, "p1", "Sage", 1).unwrap();
        seed_empty_project(&tx, "p1", None, 1).unwrap();
        insert_chat_records(&tx, "p1", "c1", "Chat: New chat", "{}", 1).unwrap();
        tx.commit().unwrap();
    }
    let project_id = SageProjectId::parse("p1").unwrap();
    let chat_id = SageChatId::parse("c1").unwrap();
    let binding_digest = [0x07_u8; 32];
    let digest_hex: String = binding_digest.iter().map(|b| format!("{b:02x}")).collect();
    let ext_session = ExternalId::new("externalSessionId", "parent-session-1").unwrap();
    let started = start_session(
        &mut conn,
        StartSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: ProjectionRevision::ZERO,
            client_intent_id: ClientIntentId::new(),
            binding_id: BindingId::new("bindingId", "antigravity-acp").unwrap(),
            binding_digest: digest_hex.clone(),
            harness_version: None,
            model_id: None,
            now_millis: 10,
        },
    )
    .unwrap();
    let epoch = RuntimeEpoch::new(1).unwrap();
    let activated = activate_session(
        &mut conn,
        ActivateSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: started.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: started.session_id.clone(),
            runtime_epoch: epoch,
            artifact_digest: digest_hex.clone(),
            now_millis: 11,
        },
    )
    .unwrap();
    let runtime_epoch = activated.runtime_epoch.unwrap_or(epoch);
    let capabilities_json = serde_json::to_string(
        &serde_json::from_str::<CapabilitySnapshotV1>(
            &PENDING_CAPABILITIES_JSON.replace("\"pending\"", "\"1\""),
        )
        .unwrap(),
    )
    .unwrap();
    let completed = complete_activation(
        &mut conn,
        CompleteActivationCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: started.session_id.clone(),
            runtime_epoch,
            binding_digest: digest_hex.clone(),
            artifact_digest: digest_hex,
            external_session_id: ext_session.clone(),
            capabilities_json,
            now_millis: 12,
        },
    )
    .unwrap();
    let prepared = prepare_turn(
        &mut conn,
        PrepareTurnCommand {
            project_id: project_id.clone(),
            project_generation: ProjectGeneration::new(1).unwrap(),
            chat_id: chat_id.clone(),
            session_id: started.session_id.clone(),
            runtime_epoch,
            expected_projection_revision: completed.projection_revision,
            client_intent_id: ClientIntentId::new(),
            prompt: sage_acp_core::Prompt::new("prompt", "explain architecture").unwrap(),
            now_millis: 13,
        },
    )
    .unwrap();
    let cmd = TurnMutationCommand {
        project_id: project_id.clone(),
        chat_id: chat_id.clone(),
        session_id: started.session_id.clone(),
        runtime_epoch,
        turn_id: prepared.turn_id.clone(),
        expected_revision: prepared.turn_revision,
        now_millis: 14,
    };
    let sending = begin_send(&mut conn, cmd.clone()).unwrap();
    let written = record_send_observation(
        &mut conn,
        TurnMutationCommand {
            expected_revision: sending.revision,
            now_millis: 15,
            ..cmd.clone()
        },
        SendObservation::CompleteBytes,
    )
    .unwrap();
    let _running = record_send_observation(
        &mut conn,
        TurnMutationCommand {
            expected_revision: written.revision,
            now_millis: 16,
            ..cmd
        },
        SendObservation::Correlated,
    )
    .unwrap();
    drop(conn);

    let owner = RuntimeOwner {
        project_id: project_id.clone(),
        chat_id: chat_id.clone(),
        session_id: started.session_id.clone(),
        runtime_epoch,
    };
    let intent = PumpIntent {
        binding_digest,
        project_id,
        chat_id,
        session_id: started.session_id,
        external_session_id: ext_session,
        runtime_epoch,
        active_turn: ActiveTurnIntent::store_minted(prepared.turn_id.clone()).unwrap(),
    };
    (db, intent, owner, prepared.turn_id)
}

#[tokio::test]
async fn s02_plan_and_parallel_subagent_running_batch_commits_without_scope_rejection() {
    let (db, intent, _owner, _turn_id) = setup_running_turn();
    let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(db.clone()));
    let runner_task = tokio::task::spawn_blocking(move || runner.run_blocking());
    let mut journal = SqliteAdapterBatchJournal::new(handle.clone(), intent.clone());

    let binding_digest: String = intent
        .binding_digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let scope = TurnScope {
        project_id: intent.project_id.clone(),
        chat_id: intent.chat_id.clone(),
        session_id: intent.session_id.clone(),
        runtime_epoch: intent.runtime_epoch,
        turn_id: intent.active_turn.turn_id.clone(),
        binding_digest,
    };

    let plan_payload = NormalizedPayload::PlanEntries {
        entries: BoundedVec::new(
            "planEntries",
            (1..=4)
                .map(|step| NormalizedPlanEntry {
                    label: SafeText::new("planEntry", format!("Step {step}")).unwrap(),
                    state: if step == 1 {
                        NormalizedPlanState::InProgress
                    } else {
                        NormalizedPlanState::Pending
                    },
                })
                .collect(),
        )
        .unwrap(),
    };
    let plan_digest = hex_digest(serde_json::to_string(&plan_payload).unwrap().as_bytes());
    let mut events = vec![DurableAdapterEvent::Item {
        scope: scope.clone(),
        external_item_id: ExternalId::new("external", "plan-1").unwrap(),
        lifecycle: ItemLifecycle::Streaming,
        tool_state: None,
        payload: plan_payload,
        payload_digest: plan_digest,
        encoded_payload: None,
        now_millis: 20,
    }];

    for idx in 1..=2 {
        let child_id = ExternalId::new("child", format!("subagent-{idx}")).unwrap();
        let child_turn = ExternalId::new("childTurn", format!("subagent-{idx}:turn")).unwrap();
        let is_codex_activity = idx == 2;
        let key = SafeText::new("agentKey", child_id.as_str()).unwrap();
        let state = SafeText::new("agentState", "running").unwrap();
        let (keys, states) = if is_codex_activity {
            (vec![], vec![])
        } else {
            (vec![key.clone()], vec![(key.clone(), state)])
        };
        let operation = ["spawnAgent", "started"][usize::from(is_codex_activity)];
        let collab = NormalizedPayload::Collaboration {
            label: SafeText::new("label", format!("Explorer {idx}")).unwrap(),
            message: None,
            receiver_labels: Default::default(),
            operation: Some(SafeText::new("operation", operation).unwrap()),
            agent_key: is_codex_activity.then_some(key),
            agent_keys: BoundedVec::new("agentKeys", keys).unwrap(),
            agent_states: BoundedVec::new("agentStates", states).unwrap(),
            model: None,
            reasoning_effort: None,
        };
        let collab_digest = hex_digest(serde_json::to_string(&collab).unwrap().as_bytes());
        events.push(DurableAdapterEvent::ChildThreadItem {
            scope: scope.clone(),
            external_item_id: child_id.clone(),
            lifecycle: ItemLifecycle::Streaming,
            payload: collab,
            payload_digest: collab_digest,
            child_thread_id: child_id.clone(),
            now_millis: 21,
        });
        events.push(DurableAdapterEvent::ChildTurnStatus {
            scope: scope.clone(),
            child_thread_id: child_id,
            child_turn_id: child_turn,
            status: TurnState::Running,
            now_millis: 21,
        });
    }

    let receipt = journal
        .commit(events, 3364)
        .await
        .expect("plan + parallel subagent Running batch must commit cleanly");
    assert_eq!(receipt.turn_cursor().state(), TurnState::Running);

    let settle = vec![
        DurableAdapterEvent::ChildTurnStatus {
            scope: scope.clone(),
            child_thread_id: ExternalId::new("child", "subagent-1").unwrap(),
            child_turn_id: ExternalId::new("childTurn", "subagent-1:turn").unwrap(),
            status: TurnState::Completed,
            now_millis: 30,
        },
        DurableAdapterEvent::ChildTurnStatus {
            scope: scope.clone(),
            child_thread_id: ExternalId::new("child", "subagent-2").unwrap(),
            child_turn_id: ExternalId::new("childTurn", "subagent-2:turn").unwrap(),
            status: TurnState::Cancelled,
            now_millis: 31,
        },
        DurableAdapterEvent::Turn {
            scope,
            native_turn_id: None,
            state: TurnState::Completed,
            now_millis: 32,
        },
    ];
    journal
        .commit(settle, 256)
        .await
        .expect("Completed and Cancelled child statuses must commit cleanly");
    let page = load_chat_page(&db.connection(), intent.project_id, intent.chat_id, None).unwrap();
    let shown: Vec<_> = page.turns.as_slice()[0]
        .items
        .as_slice()
        .iter()
        .filter_map(|item| match &item.content {
            ItemContent::Collaboration { agent_states, .. } => Some(agent_states.as_slice()),
            _ => None,
        })
        .flatten()
        .map(|(child, state)| (child.as_str(), state.as_str()))
        .collect();
    let settled = [("subagent-1", "completed"), ("subagent-2", "interrupted")];
    assert_eq!(shown, settled);

    drop(journal);
    handle.shutdown();
    let _ = runner_task.await;
}

#[tokio::test]
async fn s07_harness_started_followup_turn_opens_when_access_grant_is_registered() {
    let (db, intent, owner, _turn_id) = setup_running_turn();
    let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(db.clone()));
    let runner_task = tokio::task::spawn_blocking(move || runner.run_blocking());

    let binding_digest: String = intent
        .binding_digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut journal = SqliteAdapterBatchJournal::new(handle.clone(), intent.clone());
    journal
        .commit(
            vec![DurableAdapterEvent::Turn {
                scope: TurnScope {
                    project_id: intent.project_id.clone(),
                    chat_id: intent.chat_id.clone(),
                    session_id: intent.session_id.clone(),
                    runtime_epoch: intent.runtime_epoch,
                    turn_id: intent.active_turn.turn_id.clone(),
                    binding_digest,
                },
                native_turn_id: None,
                state: TurnState::Completed,
                now_millis: 25,
            }],
            64,
        )
        .await
        .expect("complete turn 1");

    let scheduler = Scheduler::new();
    let tree = scheduler.reserve_tree(owner.clone()).expect("tree lease");
    let registry = Arc::new(HarnessTurnAccessRegistry::new());
    let coordinator = SendCoordinator::new(
        Arc::new(RegistryAuthority {
            registry: Arc::clone(&registry),
            runtime_key: 42,
        }),
        handle.clone(),
        Arc::new(NoopPublisher),
    );

    let now = sage_core::time::now_millis();
    let declined = coordinator
        .open_harness_turn(&tree, Some(HarnessTurnAuthority::SessionMode("auto")), now)
        .await;
    assert!(matches!(
        declined,
        Err(ref failure) if matches!(failure.error, CoordinatorError::Intent)
    ));

    registry.record(42, "p1", "c1", "claude-code-sdk", SessionAccessMode::Auto);
    let opened = coordinator
        .open_harness_turn(
            &tree,
            Some(HarnessTurnAuthority::SessionMode("auto")),
            now + 1,
        )
        .await
        .expect("harness-started follow-up turn must open");
    assert_ne!(opened.turn_id(), &intent.active_turn.turn_id);

    drop(opened);
    drop(tree);
    drop(journal);
    drop(coordinator);
    handle.shutdown();
    let _ = runner_task.await;
}

struct Written;

impl sage_acp_core::EgressTransport for Written {
    fn write(&mut self, _: &sage_acp_core::OutboundFrame) -> sage_acp_core::FrameWriteOutcome {
        sage_acp_core::FrameWriteOutcome::Complete
    }
}

fn subagent_asks(name: &str, tool: &str, input: Value) -> [Value; 3] {
    let agent = format!("agent-{name}");
    [
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":format!("m-{name}"),
            "content":[{"type":"tool_use","id":name,"name":"Agent",
                "input":{"description":"Look","prompt":"Go","run_in_background":true}}]}}),
        json!({"type":"system","subtype":"task_started","task_id":agent,"tool_use_id":name}),
        json!({"type":"control_request","request_id":format!("ask-{name}"),"request":{
            "subtype":"can_use_tool","tool_name":tool,"tool_use_id":format!("tool-{name}"),
            "input":input,"agent_id":agent}}),
    ]
}

#[tokio::test]
async fn a_subagents_requests_asked_again_each_turn_keep_the_session() {
    let (db, intent, owner, turn_id) = setup_running_turn();
    let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(db.clone()));
    let runner_task = tokio::task::spawn_blocking(move || runner.run_blocking());
    let registry = Arc::new(HarnessTurnAccessRegistry::new());
    registry.record(42, "p1", "c1", "claude-code-sdk", SessionAccessMode::Auto);
    let coordinator = SendCoordinator::new(
        Arc::new(RegistryAuthority {
            registry,
            runtime_key: 42,
        }),
        handle.clone(),
        Arc::new(NoopPublisher),
    );
    let session_id = owner.session_id.clone();
    let claude = tokio::task::spawn_blocking(|| ready_for(session_id, "parent-session-1"));
    let now = sage_core::time::now_millis();
    let mut pump = AdapterPump::new(
        claude.await.unwrap(),
        SqliteAdapterBatchJournal::new(handle.clone(), intent.clone()),
        sage_acp_core::NoResources,
        Arc::new(NoopPublisher),
        intent.clone(),
    )
    .unwrap();
    pump.queue_prompt(
        sage_acp_core::Prompt::new("prompt", "Start three subagents").unwrap(),
        &intent.active_turn.client_message_id,
        SessionAccessMode::Ask,
    )
    .unwrap();
    pump.flush_one(&mut Written).unwrap();
    let edit = json!({"file_path":"/w/a.txt","old_string":"a","new_string":"b"});
    let mut frames = subagent_asks("one", "Bash", json!({"command":"ls"})).to_vec();
    frames.extend(subagent_asks("two", "Edit", edit));
    frames.extend(subagent_asks("three", "Bash", json!({"command":"pwd"})));
    let mut newest_turn = turn_id;
    for _ in 0..2 {
        frames.push(json!({"type":"result","subtype":"success","is_error":false,"usage":{}}));
        for frame in frames.drain(..) {
            pump.push_stdout_chunk(format!("{frame}\n").as_bytes(), now)
                .await
                .unwrap_or_else(|error| panic!("{error:?} on {frame}"));
        }
        let ended = pump.try_into_completed_parts().map_err(|f| f.1).unwrap();
        assert!(ended.turn_started());
        let tree = Scheduler::new().reserve_tree(owner.clone()).unwrap();
        let mode = Some(HarnessTurnAuthority::SessionMode("auto"));
        let opened = coordinator.open_harness_turn(&tree, mode, now).await;
        let opened = opened.map_err(|failure| failure.error).unwrap();
        newest_turn = opened.turn_id().clone();
        let turn = ActiveTurnIntent::store_minted(newest_turn.clone()).unwrap();
        pump = ended.bind_harness_turn(turn).map_err(|f| f.1).unwrap();
        pump.adopt_started_turn(now).await.unwrap();
    }
    let requests_newest_turn_first = || -> Vec<_> {
        let (project, chat) = (owner.project_id.clone(), owner.chat_id.clone());
        let page = load_chat_page(&db.connection(), project, chat, None).unwrap();
        let items = page
            .turns
            .as_slice()
            .iter()
            .flat_map(|turn| turn.items.as_slice());
        items
            .filter_map(|item| match &item.content {
                ItemContent::PermissionRequest {
                    request_id, state, ..
                } => Some((request_id.clone(), *state)),
                _ => None,
            })
            .collect()
    };
    let assert_newest = |expected: [ServerRequestState; 3]| {
        let states: Vec<_> = requests_newest_turn_first().iter().map(|r| r.1).collect();
        assert_eq!(states[..3], expected);
        assert_eq!(states[3..], [ServerRequestState::Cancelled; 6]);
    };
    assert_newest([ServerRequestState::Received; 3]);
    let edits_newest_turn_first = || -> Vec<_> {
        let (project, chat) = (owner.project_id.clone(), owner.chat_id.clone());
        let page = load_chat_page(&db.connection(), project, chat, None).unwrap();
        let items = page
            .turns
            .as_slice()
            .iter()
            .flat_map(|t| t.items.as_slice());
        items
            .filter(|item| matches!(item.content, ItemContent::FileChangeDiff { .. }))
            .map(|item| item.lifecycle)
            .collect()
    };
    assert_eq!(
        edits_newest_turn_first(),
        [
            ItemLifecycle::Streaming,
            ItemLifecycle::Failed,
            ItemLifecycle::Failed
        ]
    );
    let first = requests_newest_turn_first().swap_remove(0).0;
    let answering = StoreMutation::RequestState(RequestStateCommand {
        project_id: owner.project_id.clone(),
        chat_id: owner.chat_id.clone(),
        session_id: owner.session_id.clone(),
        turn_id: newest_turn.clone(),
        runtime_epoch: owner.runtime_epoch,
        request_id: first.clone(),
        state: ServerRequestState::AllowPending,
        kept_answers: None,
        user_deny_note: None,
        now_millis: now,
    });
    let ticket = handle.enqueue_one(JournalLane::Control, answering, now.unsigned_abs() + 5_000);
    ticket.unwrap().committed().await.unwrap();
    pump.resolve_permission(&first, PermissionDecision::AllowOnce, now)
        .await
        .unwrap();
    pump.flush_one(&mut Written).unwrap();
    pump.settle_written_permission(now).await.unwrap();
    let stopped = json!({"type":"system","subtype":"task_notification","task_id":"agent-two",
        "tool_use_id":"two","status":"stopped","summary":"Stopped"});
    pump.push_stdout_chunk(format!("{stopped}\n").as_bytes(), now)
        .await
        .unwrap();
    assert_newest([
        ServerRequestState::ResolvedAllowed,
        ServerRequestState::Cancelled,
        ServerRequestState::Received,
    ]);

    drop(pump);
    handle.shutdown();
    let _ = runner_task.await;
    recover_after_restart(&mut db.write_connection().unwrap(), now).unwrap();
    assert_newest([
        ServerRequestState::ResolvedAllowed,
        ServerRequestState::Cancelled,
        ServerRequestState::ResolvedDeclined,
    ]);
}

#[test]
fn shared_host_fork_handoff_via_scope_policy_contract() {
    use sage_acp_core::ScopePolicy;
    use sage_acp_runtime::shared_host::{HostRouter, Outbound};

    struct ForkTestScope;
    impl ScopePolicy for ForkTestScope {
        fn thread_of<'a>(&self, frame: &'a Value) -> Option<&'a str> {
            frame.get("params")?.get("threadId")?.as_str()
        }
        fn opens_thread(&self, method: &str) -> bool {
            matches!(method, "thread/start" | "thread/resume" | "thread/fork")
        }
        fn thread_in_result<'a>(&self, result: &'a Value) -> Option<&'a str> {
            result.get("thread")?.get("id")?.as_str()
        }
        fn child_announced<'a>(&self, _: &'a Value) -> Option<&'a str> {
            None
        }
        fn request_resolved<'a>(&self, _: &'a Value) -> Option<&'a Value> {
            None
        }
        fn thread_released<'a>(&self, frame: &'a Value) -> Option<&'a str> {
            (frame.get("method").and_then(Value::as_str) == Some("thread/unsubscribe"))
                .then(|| frame.get("params")?.get("threadId")?.as_str())
                .flatten()
        }
        fn thread_closed<'a>(&self, _: &'a Value) -> Option<&'a str> {
            None
        }
        fn is_handshake_request(&self, method: &str) -> bool {
            method == "initialize"
        }
        fn is_handshake_notification(&self, method: &str) -> bool {
            method == "initialized"
        }
        fn is_fork_request(&self, method: &str) -> bool {
            method == "thread/fork"
        }
    }

    let mut router = HostRouter::new(ForkTestScope);
    let lease_a = router.admit().expect("lease A");
    let lease_b = router.admit().expect("lease B");

    let out = router
        .outbound(
            lease_a,
            json!({"id": 10, "method": "thread/fork", "params": {"threadId": "t-parent"}}),
        )
        .expect("fork outbound");
    let host_id = match out {
        Outbound::Write(v) => v["id"].as_u64().expect("host id"),
        other => panic!("expected Write, got {other:?}"),
    };
    let routed = router
        .inbound(json!({"id": host_id, "result": {"thread": {"id": "t-fork-1"}}}))
        .expect("fork response");
    assert_eq!(routed.deliveries.len(), 1);
    assert_eq!(router.owner("t-fork-1"), Some(lease_a));

    // Releasing the committed fork answers locally (does NOT forward thread/unsubscribe)
    // and frees routing ownership so lease B can immediately bind `t-fork-1`.
    let rel = router
        .outbound(
            lease_a,
            json!({"id": 11, "method": "thread/unsubscribe", "params": {"threadId": "t-fork-1"}}),
        )
        .expect("release outbound");
    assert!(
        matches!(rel, Outbound::Answer(ref v) if v["id"] == json!(11)),
        "P2-6: committed fork release must answer locally without unsubscribing: {rel:?}"
    );
    assert_eq!(router.owner("t-fork-1"), None);
    router
        .bind_thread(lease_b, "t-fork-1")
        .expect("P2-6: child lease must bind handed-off fork thread");
    assert_eq!(router.owner("t-fork-1"), Some(lease_b));
}
