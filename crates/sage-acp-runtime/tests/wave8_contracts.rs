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
    ActiveTurnIntent, AdapterCommand, ConfiguredResourceRoot, EgressResolution, HarnessAdapter,
    HarnessTurnAccessRegistry, HarnessTurnAuthority, IntentSnapshot, ProjectionChangedV1,
    PumpIntent, test_support::json_frame,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        BoundedVec, ClientIntentId, ProjectGeneration, ProjectionRevision, RequiredText,
        RuntimeEpoch, SafeText, SageChatId, SageProjectId, SageRootId,
    },
    intent::{
        BindingId, CapabilitySnapshotV1, ExternalId, ImageMediaType, ImageSource,
        NormalizedPayload, NormalizedPlanEntry, NormalizedPlanState,
    },
    lifecycle::{ItemLifecycle, ServerRequestState, TurnState},
    permissions::PermissionDecision,
    scheduler::{RuntimeOwner, Scheduler},
};
use sage_acp_runtime::{
    AdapterBatchJournal, AdapterPump, CoordinatorError, DurableAdapterEvent, JournalHandle,
    JournalLane, NotificationSink, NotificationSinkFuture, ProjectIntentAuthority,
    ProjectionNotifier, ProjectionPublishError, ProjectionPublishStatus, ProjectionPublisher,
    SendCoordinator, SqliteAdapterBatchJournal, TurnNotice, TurnScope,
};
use sage_acp_store::{
    ActivateSessionCommand, CompleteActivationCommand, DatabaseAcpStore, ItemContent,
    PENDING_CAPABILITIES_JSON, PrepareTurnCommand, RequestStateCommand, SendObservation,
    StartSessionCommand, StoreMutation, TurnMutationCommand, activate_session, begin_send,
    complete_activation, hex_digest, insert_chat_records, insert_project_row, insert_root,
    load_chat_page, load_cut_off_turn_texts, open_migrated_database, prepare_turn,
    record_send_observation, recover_after_restart, seed_empty_project, start_session,
};
use sage_binding_claude::sdk::test_support::ready_for;
use sage_binding_codex::{CodexRuntime, Platform, test_identity::MANAGED_CODEX_HOME};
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

    fn access_chosen_since_message(&self, owner: &RuntimeOwner) -> bool {
        self.registry.chosen_since_message(
            self.runtime_key,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
        )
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

    let approved = Some(HarnessTurnAuthority::ApprovedChangeFrom("plan"));
    registry.update_mode(
        42,
        "p1",
        "c1",
        Some("claude-code-sdk"),
        SessionAccessMode::Plan,
    );
    for _ in ["chosen", "chosen, and the next message is on its way"] {
        let chose_plan_again = coordinator.open_harness_turn(&tree, approved, now).await;
        assert!(matches!(
            chose_plan_again,
            Err(ref failure) if matches!(failure.error, CoordinatorError::Intent)
        ));
        registry.record(42, "p1", "c1", "claude-code-sdk", SessionAccessMode::Plan);
    }

    registry.message_delivered(42, "p1", "c1");
    let opened = coordinator
        .open_harness_turn(&tree, approved, now + 1)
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

#[derive(Default)]
struct Written(Value);

impl sage_acp_core::EgressTransport for Written {
    fn write(&mut self, frame: &sage_acp_core::OutboundFrame) -> sage_acp_core::FrameWriteOutcome {
        self.0 = serde_json::from_slice(frame.payload()).unwrap();
        sage_acp_core::FrameWriteOutcome::Complete
    }
}

async fn prompted_claude(
    handle: &JournalHandle,
    intent: &PumpIntent,
    owner: &RuntimeOwner,
    publisher: Arc<dyn ProjectionPublisher>,
) -> AdapterPump<
    impl sage_acp_core::LaunchableRuntime + use<>,
    SqliteAdapterBatchJournal,
    sage_acp_core::NoResources,
> {
    let session_id = owner.session_id.clone();
    let claude = tokio::task::spawn_blocking(|| ready_for(session_id, "parent-session-1"));
    let mut pump = AdapterPump::new(
        claude.await.unwrap(),
        SqliteAdapterBatchJournal::new(handle.clone(), intent.clone()),
        sage_acp_core::NoResources,
        publisher,
        intent.clone(),
    )
    .unwrap();
    pump.queue_prompt(
        sage_acp_core::Prompt::new("prompt", "Start three subagents").unwrap(),
        &intent.active_turn.client_message_id,
        SessionAccessMode::Ask,
    )
    .unwrap();
    pump.flush_one(&mut Written::default()).unwrap();
    pump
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
    let now = sage_core::time::now_millis();
    let mut pump = prompted_claude(&handle, &intent, &owner, Arc::new(NoopPublisher)).await;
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
    pump.flush_one(&mut Written::default()).unwrap();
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

#[tokio::test]
async fn only_a_message_claude_had_not_read_is_left_for_the_next_one() {
    let (db, intent, owner, _) = setup_running_turn();
    let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(db.clone()));
    let runner_task = tokio::task::spawn_blocking(move || runner.run_blocking());
    let now = sage_core::time::now_millis();
    let mut pump = prompted_claude(&handle, &intent, &owner, Arc::new(NoopPublisher)).await;
    let prompt = |text| sage_acp_core::Prompt::new("prompt", text).unwrap();
    for (text, last_state) in [("was read", "started"), ("was not read", "queued")] {
        let id = RequiredText::new("clientMessageId", text).unwrap();
        let (_, request) = pump.queue_steer(prompt(text), id).unwrap();
        let mut sent = Written::default();
        pump.flush_one(&mut sent).unwrap();
        for state in ["queued", last_state] {
            let frame = json!({"type":"command_lifecycle","command_uuid":sent.0["uuid"],
                "state":state,"uuid":format!("{text}-{state}")});
            pump.push_stdout_chunk(format!("{frame}\n").as_bytes(), now)
                .await
                .unwrap();
        }
        assert_eq!(pump.take_steer_response(request), Some(true));
    }
    drop(pump);
    handle.shutdown();
    let _ = runner_task.await;
    recover_after_restart(&mut db.write_connection().unwrap(), now).unwrap();

    let next = RuntimeEpoch::new(owner.runtime_epoch.get() + 1).unwrap();
    let carried = load_cut_off_turn_texts(&db, &owner.session_id, next).unwrap();
    let user_messages: Vec<_> = carried
        .iter()
        .filter(|(_, payload)| payload.contains("userPrompt"))
        .collect();
    assert!(
        matches!(user_messages[..], [(false, payload)] if payload.contains("was not read")),
        "{carried:?}"
    );
}

#[tokio::test]
async fn a_picture_sent_while_claude_works_reaches_it_and_stays_under_its_message() {
    use sage_acp_core::{ImagePreview, PromptImage, PromptImages};
    let (db, intent, owner, _) = setup_running_turn();
    let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(db.clone()));
    let runner_task = tokio::task::spawn_blocking(move || runner.run_blocking());
    let now = sage_core::time::now_millis();
    let mut pump = prompted_claude(&handle, &intent, &owner, Arc::new(NoopPublisher)).await;
    let mut prompt = sage_acp_core::Prompt::new("prompt", "Like this").unwrap();
    prompt.images = PromptImages(Arc::new(vec![PromptImage {
        media_type: ImageMediaType::Png,
        bytes: b"picture".to_vec(),
        preview: ImagePreview::Full,
    }]));
    let id = RequiredText::new("clientMessageId", "steer").unwrap();
    pump.queue_steer(prompt, id).unwrap();
    let mut sent = Written::default();
    pump.flush_one(&mut sent).unwrap();
    let content = &sent.0["message"]["content"];
    assert_eq!(content[0]["text"], "Like this");
    assert_eq!(content[1]["source"]["data"], "cGljdHVyZQ==");
    for state in ["queued", "started"] {
        let frame = json!({"type":"command_lifecycle","command_uuid":sent.0["uuid"],
            "state":state,"uuid":state});
        pump.push_stdout_chunk(format!("{frame}\n").as_bytes(), now)
            .await
            .unwrap();
    }
    drop(pump);
    handle.shutdown();
    let _ = runner_task.await;

    let page = load_chat_page(&db.connection(), owner.project_id, owner.chat_id, None).unwrap();
    let items = page.turns.as_slice()[0].items.as_slice();
    let [.., message, picture] = items else {
        panic!("{items:?}");
    };
    assert!(
        matches!(&message.content, ItemContent::UserPrompt { text } if text.as_str() == "Like this")
    );
    assert!(matches!(
        &picture.content,
        ItemContent::Image { source: ImageSource::User, data_url, .. }
            if data_url.as_str().ends_with("cGljdHVyZQ==")
    ));
}

async fn prompted_codex(
    handle: &JournalHandle,
    intent: &PumpIntent,
    root_id: &str,
    root: &Path,
) -> AdapterPump<
    impl sage_acp_core::LaunchableRuntime + use<>,
    SqliteAdapterBatchJournal,
    sage_acp_core::NativeResourceMapper,
> {
    let mut codex = CodexRuntime::fixture_with_identity(
        Platform::WindowsX86_64,
        intent.binding_digest,
        intent.session_id.clone(),
    );
    let user_agent = sage_binding_codex::test_identity::user_agent("sage", "unknown");
    let session = AdapterCommand::NewSession {
        native_root: r"C:\repo".into(),
        model: None,
    };
    for (command, result) in [
        (
            AdapterCommand::Initialize,
            json!({"userAgent":user_agent,"codexHome":MANAGED_CODEX_HOME,
                "platformFamily":"windows","platformOs":"windows"}),
        ),
        (session, json!({"thread":{"id":"parent-session-1"}})),
    ] {
        let sent = codex.command(command).unwrap();
        let id = serde_json::from_slice::<Value>(sent.frame().payload()).unwrap()["id"].clone();
        codex
            .resolve_egress(sent.into_token(), EgressResolution::Queued)
            .unwrap();
        let reply = json_frame(&json!({"id":id,"result":result}));
        let batch = codex.ingest(&reply, &sage_acp_core::NoResources).unwrap();
        for notice in batch.egress() {
            codex
                .resolve_egress(notice.token().clone(), EgressResolution::Queued)
                .unwrap();
        }
    }
    let mapper = sage_acp_core::NativeResourceMapper::new([ConfiguredResourceRoot {
        root_id: SageRootId::parse(root_id).unwrap(),
        canonical_native_root: root.to_owned(),
    }]);
    let mut pump = AdapterPump::new(
        codex,
        SqliteAdapterBatchJournal::new(handle.clone(), intent.clone()),
        mapper.unwrap(),
        Arc::new(NoopPublisher),
        intent.clone(),
    )
    .unwrap();
    pump.queue_prompt(
        sage_acp_core::Prompt::new("prompt", "Tidy up").unwrap(),
        &intent.active_turn.client_message_id,
        SessionAccessMode::Ask,
    )
    .unwrap();
    pump.flush_one(&mut Written::default()).unwrap();
    pump
}

#[tokio::test]
async fn codex_patches_that_delete_create_and_move_files_keep_the_turn() {
    let temp = sage_test_support::temp_dir::TestTempDir::new("sage-codex-patches");
    let root = temp.path().canonicalize().unwrap();
    let (db, intent, owner, _) = setup_running_turn();
    {
        let mut connection = db.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        insert_root(&transaction, "p1", "root-1", &root, 0).unwrap();
        transaction.commit().unwrap();
    }
    let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(db.clone()));
    let runner_task = tokio::task::spawn_blocking(move || runner.run_blocking());
    let now = sage_core::time::now_millis();
    let mut pump = prompted_codex(&handle, &intent, "root-1", &root).await;
    let native = |name: &str| {
        let path = root.join(name).to_str().unwrap().to_owned();
        path.trim_start_matches(r"\\?\").to_owned()
    };
    let elsewhere = sage_test_support::temp_dir::TestTempDir::new("sage-codex-elsewhere");
    let outside = elsewhere.path().canonicalize().unwrap().join("outside.txt");
    let outside = outside.to_str().unwrap().to_owned();
    let long = format!("{0}/{0}/{0}/long.txt", "d".repeat(200));
    std::fs::create_dir_all(root.join(&long).parent().unwrap()).unwrap();
    for name in [
        &long,
        &outside,
        "old.txt",
        "first.txt",
        "second.txt",
        "vanishing.txt",
    ] {
        std::fs::write(root.join(name), "text\n").unwrap();
    }
    let change = |kind: Value, name: &str| json!({"path":native(name),"kind":kind,"diff":"text\n"});
    let add = |name| change(json!({"type":"add"}), name);
    let delete = |name| change(json!({"type":"delete"}), name);
    let rename = |from, to| change(json!({"type":"update","move_path":native(to)}), from);
    let edit = |name| change(json!({"type":"update","move_path":null}), name);
    let remove = |name: &str| std::fs::remove_file(root.join(name)).unwrap();
    let write = |name: &str| std::fs::write(root.join(name), "text\n").unwrap();
    type Patch<'a> = (Vec<Value>, Box<dyn Fn() + 'a>);
    let patches: Vec<Patch> = vec![
        (vec![delete(&long)], Box::new(|| remove(&long))),
        (vec![delete(&outside)], Box::new(|| remove(&outside))),
        (vec![delete("old.txt")], Box::new(|| remove("old.txt"))),
        (vec![add("old.txt")], Box::new(|| write("old.txt"))),
        (
            vec![rename("old.txt", "new.txt")],
            Box::new(|| std::fs::rename(root.join("old.txt"), root.join("new.txt")).unwrap()),
        ),
        (
            vec![add("added.txt"), delete("first.txt"), delete("second.txt")],
            Box::new(|| {
                write("added.txt");
                remove("first.txt");
                remove("second.txt");
            }),
        ),
        (
            vec![edit("vanishing.txt")],
            Box::new(|| remove("vanishing.txt")),
        ),
    ];
    let started = json!({"method":"turn/started","params":{"threadId":"parent-session-1",
        "turn":{"id":"turn-1","status":"inProgress"}}});
    type Step<'a> = (Value, Option<&'a dyn Fn()>);
    let item = |id: &str, (method, status): (&str, &str), changes: &[Value]| {
        json!({"method":method,"params":{"threadId":"parent-session-1","turnId":"turn-1","item":{
            "type":"fileChange","id":id,"status":status,"changes":changes}}})
    };
    let begun = ("item/started", "inProgress");
    let done = ("item/completed", "completed");
    let mut frames: Vec<Step> = vec![
        (started, None),
        (item("mixed-up", begun, &[edit("first.txt")]), None),
        (item("mixed-up", done, &[edit("second.txt")]), None),
    ];
    for (index, (changes, apply)) in patches.iter().enumerate() {
        let id = format!("patch-{index}");
        frames.push((item(&id, begun, changes), None));
        frames.push((item(&id, done, changes), Some(apply)));
    }
    let mut refused = None;
    for (frame, before) in frames {
        if let Some(apply) = before {
            apply();
        }
        let line = format!("{frame}\n");
        if let Err(error) = pump.push_stdout_chunk(line.as_bytes(), now).await {
            refused = Some(format!("{error:?} on {frame}"));
            break;
        }
    }
    drop(pump);
    handle.shutdown();
    let _ = runner_task.await;
    assert_eq!(refused, None);
    let (project, chat) = (owner.project_id.clone(), owner.chat_id.clone());
    let page = load_chat_page(&db.connection(), project, chat, None).unwrap();
    let files: Vec<_> = page
        .turns
        .as_slice()
        .iter()
        .flat_map(|turn| turn.items.as_slice())
        .filter_map(|item| match &item.content {
            ItemContent::FileChangeDiff { changes, .. } => {
                let summary = changes.as_slice()[0].summary.as_str();
                Some((summary.to_owned(), item.lifecycle))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        files[0],
        ("Edited first.txt".into(), ItemLifecycle::Started)
    );
    let finished = files[1..].iter().map(|(summary, lifecycle)| {
        assert_eq!(*lifecycle, ItemLifecycle::Completed);
        summary.as_str()
    });
    assert_eq!(
        finished.collect::<Vec<_>>(),
        [
            "Deleted file",
            "Deleted file",
            "Deleted old.txt",
            "Created old.txt",
            "Edited new.txt",
            "Created added.txt",
            "Deleted first.txt",
            "Deleted second.txt",
            "Edited vanishing.txt",
        ]
    );
}

#[tokio::test]
async fn files_a_codex_command_changes_are_reported_and_other_edits_are_not() {
    let root = sage_git::test_fixture::committed_repository("sage-codex-command", "first");
    let root = root.canonicalize().unwrap();
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
    let git = |args: &[&str]| sage_git::test_fixture::git(&root, args);
    write("gone.txt", "text\n");
    write("dirty.txt", "committed\n");
    write("unix.txt", "one\ntwo\nthree\n");
    write("windows.txt", "one\r\ntwo\r\nthree\r\n");
    write("mixed.txt", "one\ntwo\nthree\n");
    git(&["config", "core.autocrlf", "true"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "second"]);
    write("dirty.txt", "mine\n");
    let (db, intent, owner, _) = setup_running_turn();
    {
        let mut connection = db.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        insert_root(&transaction, "p1", "root-1", &root, 0).unwrap();
        transaction.commit().unwrap();
    }
    let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(db.clone()));
    let runner_task = tokio::task::spawn_blocking(move || runner.run_blocking());
    let mut pump = prompted_codex(&handle, &intent, "root-1", &root).await;
    let frame = |method: &str, item: Value| {
        json!({"method":method,"params":{"threadId":"parent-session-1","turnId":"turn-1",
            "turn":{"id":"turn-1","status":"inProgress"},"item":item}})
    };
    let command = |id: &str, status: &str| {
        json!({"type":"commandExecution","id":id,"status":status,"command":"pwsh -c 'tidy'",
            "commandActions":[{"type":"unknown","command":"tidy"}]})
    };
    let path = root.join("readme.txt").to_str().unwrap().to_owned();
    let patch = |status: &str| {
        json!({"type":"fileChange","id":"patch","status":status,"changes":[{
            "path":path.trim_start_matches(r"\\?\"),"kind":{"type":"update","move_path":null},
            "diff":"@@ -1 +1 @@\n-again\n+patched\n"}]})
    };
    let by_command: [(&str, &dyn Fn()); 3] = [
        ("one", &|| {
            write("readme.txt", "again\n");
            write("dirty.txt", "mine\ntheirs\n");
            write("made.txt", "new\n");
            write("unix.txt", "one\n2\nthree\n");
            write("windows.txt", "one\r\n2\r\nthree\r\n");
            write("mixed.txt", "one\ntwo\nthree\nfour\r\n");
            std::fs::remove_file(root.join("gone.txt")).unwrap();
        }),
        ("two", &|| write("readme.txt", "patched\nand more\n")),
        ("three", &|| git(&["commit", "-q", "-a", "-m", "third"])),
    ];
    let now = sage_core::time::now_millis();
    let mut push = async |frame: Value| {
        let line = format!("{frame}\n");
        pump.push_stdout_chunk(line.as_bytes(), now).await.unwrap();
    };
    let tasks = tokio::runtime::Handle::current().metrics();
    let tasks_before = tasks.num_alive_tasks();
    let folder_is_read = async || {
        while tasks.num_alive_tasks() > tasks_before {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    push(frame("turn/started", Value::Null)).await;
    folder_is_read().await;
    for (id, change) in by_command {
        push(frame("item/started", command(id, "inProgress"))).await;
        change();
        push(frame("item/completed", command(id, "completed"))).await;
        folder_is_read().await;
        if id == "one" {
            push(frame("item/started", patch("inProgress"))).await;
            write("readme.txt", "patched\n");
            push(frame("item/completed", patch("completed"))).await;
            write("dirty.txt", "mine again\n");
        }
        tokio::time::sleep(std::time::Duration::from_millis(2_100)).await;
    }
    push(
        json!({"method":"turn/completed","params":{"threadId":"parent-session-1",
        "turn":{"id":"turn-1","status":"completed"}}}),
    )
    .await;
    drop(pump);
    handle.shutdown();
    let _ = runner_task.await;
    let (project, chat) = (owner.project_id.clone(), owner.chat_id.clone());
    let page = load_chat_page(&db.connection(), project, chat, None).unwrap();
    let files: Vec<_> = page
        .turns
        .as_slice()
        .iter()
        .flat_map(|turn| turn.items.as_slice())
        .filter_map(|item| match &item.content {
            ItemContent::FileChangeDiff { changes, .. } => {
                let change = &changes.as_slice()[0];
                let by = ["tool", "command"][usize::from(change.by_command)];
                let summary = format!("{} by {by}", change.summary.as_str());
                Some((summary, change.additions, change.deletions))
            }
            _ => None,
        })
        .collect();
    let _ = std::fs::remove_dir_all(&root);
    let expected = [
        ("Edited dirty.txt by command", 1, 0),
        ("Deleted gone.txt by command", 0, 1),
        ("Created made.txt by command", 1, 0),
        ("Edited mixed.txt by command", 1, 0),
        ("Edited readme.txt by command", 1, 1),
        ("Edited unix.txt by command", 1, 1),
        ("Edited windows.txt by command", 1, 1),
        ("Edited readme.txt by tool", 1, 1),
        ("Edited readme.txt by command", 1, 0),
    ];
    assert_eq!(
        files,
        expected.map(|(name, added, gone)| (name.to_owned(), Some(added), Some(gone)))
    );
}

#[tokio::test]
async fn a_branch_switch_waits_for_an_agent_in_the_same_folder_but_not_in_another_worktree() {
    use sage_acp_runtime::repository_mutation_guard::{RepositoryOperation, with_idle_repository};
    let root = sage_git::test_fixture::committed_repository("sage-switch", "first");
    let root = root.canonicalize().unwrap();
    let other = root.join("other");
    sage_git::test_fixture::git(&root, &["worktree", "add", "-q", "-b", "other", "other"]);
    let (db, ..) = setup_running_turn();
    let switch = async |folder: &Path| {
        let workspace = sage_workspace::Workspace::open("p1", "root-1", folder).unwrap();
        let operation = RepositoryOperation::SWITCH_BRANCHES;
        with_idle_repository(&db, &workspace, operation, async || Ok(())).await
    };
    {
        let mut connection = db.write_connection().unwrap();
        let transaction = connection.transaction().unwrap();
        insert_root(&transaction, "p1", "root-1", &root, 0).unwrap();
        transaction.commit().unwrap();
    }
    let refused = switch(&root).await.unwrap_err().to_string();
    let elsewhere = switch(&other).await;
    let _ = std::fs::remove_dir_all(&root);
    assert!(refused.contains("while an agent is working"), "{refused}");
    elsewhere.unwrap();
}

struct AnotherProjectOpen(std::sync::Mutex<Vec<u64>>);

impl NotificationSink for AnotherProjectOpen {
    fn observe_turn_notice(&self, event: &ProjectionChangedV1) {
        self.0.lock().unwrap().push(event.child_projection_epoch);
    }

    fn publish<'a>(&'a self, _: ProjectionChangedV1) -> NotificationSinkFuture<'a> {
        Box::pin(async { panic!("its project is not the open one") })
    }
}

#[tokio::test]
async fn a_subagent_working_after_its_parent_is_told_to_a_project_that_is_not_open() {
    let (db, intent, owner, _) = setup_running_turn();
    let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(db));
    let runner_task = tokio::task::spawn_blocking(move || runner.run_blocking());
    let sink = Arc::new(AnotherProjectOpen(std::sync::Mutex::default()));
    let notifier = Arc::new(ProjectionNotifier::start(sink.clone()));
    notifier.set_active_project(SageProjectId::parse("another-project").unwrap());
    let now = sage_core::time::now_millis();
    let mut pump = prompted_claude(&handle, &intent, &owner, notifier).await;
    let [spawn, started, _] = subagent_asks("one", "Bash", json!({}));
    let ended = json!({"type":"result","subtype":"success","is_error":false,"usage":{}});
    for frame in [spawn, started, ended] {
        pump.push_stdout_chunk(format!("{frame}\n").as_bytes(), now)
            .await
            .unwrap();
    }
    assert_eq!(sink.0.lock().unwrap().len(), 1, "the parent ended");
    let mut idle = pump.try_into_completed_parts().map_err(|f| f.1).unwrap();
    for text in ["Looking", "Still looking"] {
        let said = json!({"type":"assistant","parent_tool_use_id":"one","uuid":text,
            "message":{"id":text,"content":[{"type":"text","text":text}]}});
        idle.accept_idle_stdout_chunk(format!("{said}\n").as_bytes(), now, &mut Written::default())
            .await
            .unwrap();
    }
    assert_eq!(
        sink.0.lock().unwrap().len(),
        2,
        "its first words show it works"
    );
    let finished = json!({"type":"system","subtype":"task_notification","task_id":"agent-one",
        "tool_use_id":"one","status":"completed","summary":"Looked"});
    idle.accept_idle_stdout_chunk(
        format!("{finished}\n").as_bytes(),
        now + 1,
        &mut Written::default(),
    )
    .await
    .unwrap();
    let notices = sink.0.lock().unwrap().clone();
    assert!(notices.len() > 2 && notices[1..].iter().all(|child| *child > 0));

    drop(idle);
    handle.shutdown();
    let _ = runner_task.await;
}
