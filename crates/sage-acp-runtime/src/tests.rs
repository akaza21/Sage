use std::sync::{Arc, Mutex};

use super::{journal::now_millis, *};
use sage_acp_core::{IntentSnapshot, Prompt};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ClientIntentId, EntityRevision, ProjectGeneration, ProjectionRevision, RuntimeEpoch,
        SageAgentSessionId, SageChatId, SageItemId, SageProjectId, SageTurnId,
    },
    lifecycle::{DeliveryState, TurnState},
    scheduler::{RuntimeOwner, Scheduler, SchedulerError, TreeLease},
};
use sage_acp_store::{
    AcpStore, AdapterTurnCursor, MutationDisposition, PrepareTurnCommand, PreparedTurn,
    SendObservation, StoreCommit, StoreError, StoreMutation, StoreMutationResult, TurnMutation,
    TurnMutationCommand,
};

#[derive(Clone)]
struct Authority(IntentSnapshot);
impl ProjectIntentAuthority for Authority {
    fn current_snapshot(&self, _: &PrepareTurnCommand) -> Option<IntentSnapshot> {
        Some(self.0.clone())
    }

    fn harness_turn_mode(&self, _: &RuntimeOwner) -> Option<&'static str> {
        Some("default")
    }

    fn harness_turn_access(&self, _: &RuntimeOwner) -> Option<SessionAccessMode> {
        Some(SessionAccessMode::Ask)
    }
}

struct FakeStore {
    order: Arc<Mutex<Vec<String>>>,
    duplicate: Option<PreparedTurn>,
    fail_prepare: bool,
    cancel: Option<(ClientIntentId, TurnMutation)>,
}

impl AcpStore for FakeStore {
    fn commit(&mut self, batch: &[StoreMutation]) -> Result<StoreCommit, StoreError> {
        let [mutation] = batch else {
            return Err(StoreError::BatchShape);
        };
        match mutation {
            StoreMutation::LookupTurn(_) => Ok(StoreCommit {
                projection_revision: self
                    .duplicate
                    .as_ref()
                    .map_or(ProjectionRevision::ZERO, |value| value.projection_revision),
                results: vec![StoreMutationResult::Lookup(self.duplicate.clone())],
            }),
            StoreMutation::PrepareTurn(command) => {
                self.order
                    .lock()
                    .unwrap()
                    .push(command.client_intent_id.as_str().into());
                if self.fail_prepare {
                    return Err(StoreError::Capacity {
                        resource: "history",
                        limit: 1,
                    });
                }
                let prepared = prepared(1);
                Ok(StoreCommit {
                    projection_revision: prepared.projection_revision,
                    results: vec![StoreMutationResult::Prepared(prepared)],
                })
            }
            StoreMutation::BeginSend(command) => {
                self.order
                    .lock()
                    .unwrap()
                    .push(command.turn_id.as_str().into());
                let turn = TurnMutation {
                    state: TurnState::Sending,
                    delivery_state: DeliveryState::Writing,
                    revision: command.expected_revision.next().unwrap(),
                    projection_revision: ProjectionRevision::new(2).unwrap(),
                    disposition: MutationDisposition::Applied,
                };
                Ok(StoreCommit {
                    projection_revision: turn.projection_revision,
                    results: vec![StoreMutationResult::Turn(turn)],
                })
            }
            StoreMutation::ObserveSend {
                command,
                observation,
                ..
            } => {
                let terminal = matches!(
                    observation,
                    SendObservation::PossibleBytes | SendObservation::ProcessLost
                );
                let turn = TurnMutation {
                    state: if terminal {
                        TurnState::DeliveryUnknown
                    } else {
                        TurnState::Running
                    },
                    delivery_state: if terminal {
                        DeliveryState::PossibleBytes
                    } else {
                        DeliveryState::Correlated
                    },
                    revision: command.expected_revision.next().unwrap(),
                    projection_revision: ProjectionRevision::new(3).unwrap(),
                    disposition: MutationDisposition::Applied,
                };
                Ok(StoreCommit {
                    projection_revision: turn.projection_revision,
                    results: vec![StoreMutationResult::Turn(turn)],
                })
            }
            StoreMutation::BeginCancel(command) => {
                self.order
                    .lock()
                    .unwrap()
                    .push(format!("cancel:{}", command.client_intent_id.as_str()));
                if let Some((intent, mutation)) = self.cancel.as_ref() {
                    if intent != &command.client_intent_id {
                        return Err(StoreError::Conflict {
                            resource: "cancelIntent",
                        });
                    }
                    let mut duplicate = mutation.clone();
                    duplicate.disposition = MutationDisposition::Duplicate;
                    return Ok(StoreCommit {
                        projection_revision: duplicate.projection_revision,
                        results: vec![StoreMutationResult::Turn(duplicate)],
                    });
                }
                let mutation = TurnMutation {
                    state: TurnState::Cancelling,
                    delivery_state: DeliveryState::Correlated,
                    revision: command.turn.expected_revision.next().unwrap(),
                    projection_revision: ProjectionRevision::new(4).unwrap(),
                    disposition: MutationDisposition::Applied,
                };
                self.cancel = Some((command.client_intent_id.clone(), mutation.clone()));
                Ok(StoreCommit {
                    projection_revision: mutation.projection_revision,
                    results: vec![StoreMutationResult::Turn(mutation)],
                })
            }
            _ => Err(StoreError::BatchShape),
        }
    }
}

fn command() -> PrepareTurnCommand {
    PrepareTurnCommand {
        project_id: SageProjectId::parse("project-one").unwrap(),
        project_generation: ProjectGeneration::new(4).unwrap(),
        chat_id: SageChatId::parse("chat-one").unwrap(),
        session_id: SageAgentSessionId::parse("session-one").unwrap(),
        runtime_epoch: RuntimeEpoch::new(2).unwrap(),
        expected_projection_revision: ProjectionRevision::ZERO,
        client_intent_id: ClientIntentId::parse("intent-one").unwrap(),
        prompt: Prompt::new("prompt", "hello").unwrap(),
        now_millis: now_millis() as i64,
    }
}

fn snapshot(turn_id: Option<SageTurnId>) -> IntentSnapshot {
    let command = command();
    IntentSnapshot {
        project_id: command.project_id,
        project_generation: command.project_generation,
        chat_id: command.chat_id,
        projection_revision: command.expected_projection_revision,
        intent_revision: command.expected_projection_revision,
        session_id: Some(command.session_id),
        runtime_epoch: Some(command.runtime_epoch),
        turn_id,
        turn_state: None,
        turn_revision: None,
    }
}

fn prepared(revision: u64) -> PreparedTurn {
    PreparedTurn {
        turn_id: SageTurnId::parse("turn-one").unwrap(),
        item_id: SageItemId::parse("item-one").unwrap(),
        turn_revision: EntityRevision::ZERO,
        projection_revision: ProjectionRevision::new(revision).unwrap(),
        disposition: MutationDisposition::Applied,
    }
}

fn begin_mutation(id: &str) -> StoreMutation {
    StoreMutation::BeginSend(TurnMutationCommand {
        project_id: SageProjectId::parse("project-one").unwrap(),
        chat_id: SageChatId::parse("chat-one").unwrap(),
        session_id: SageAgentSessionId::parse("session-one").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        turn_id: SageTurnId::parse(id).unwrap(),
        expected_revision: EntityRevision::ZERO,
        now_millis: 0,
    })
}

fn fake(
    duplicate: Option<PreparedTurn>,
    fail_prepare: bool,
) -> (
    JournalHandle,
    JournalRunner<FakeStore>,
    Arc<Mutex<Vec<String>>>,
) {
    let order = Arc::new(Mutex::new(Vec::new()));
    let (handle, runner) = JournalHandle::new(FakeStore {
        order: Arc::clone(&order),
        duplicate,
        fail_prepare,
        cancel: None,
    });
    (handle, runner, order)
}

fn owner() -> RuntimeOwner {
    let command = command();
    RuntimeOwner {
        project_id: command.project_id,
        chat_id: command.chat_id,
        session_id: command.session_id,
        runtime_epoch: command.runtime_epoch,
    }
}

fn sender(
    journal: &JournalHandle,
    current: IntentSnapshot,
) -> (SendCoordinator<Authority>, TreeLease) {
    let coordinator = SendCoordinator::new(
        Arc::new(Authority(current)),
        journal.clone(),
        Arc::new(ProjectionMailbox::default()),
    );
    (coordinator, Scheduler::new().reserve_tree(owner()).unwrap())
}

async fn running_turn(
    coordinator: &SendCoordinator<Authority>,
    tree: &TreeLease,
    now: i64,
) -> ActiveDispatch {
    let PrepareDispatch::Applied(mut active) = coordinator.prepare(tree, command()).await.unwrap()
    else {
        panic!("new Turn must apply")
    };
    active.begin_send(now).await.unwrap();
    active
        .observe(SendObservation::Correlated, None, now + 1)
        .await
        .unwrap();
    *active
}

fn assert_turn_held(tree: &TreeLease) {
    assert!(matches!(
        tree.reserve_turn(),
        Err(SchedulerError::TurnCapacity)
    ));
}

fn assert_turn_free(tree: &TreeLease) {
    let turn = tree.reserve_turn().unwrap();
    turn.abort_before_durable_commit().unwrap();
}

#[test]
fn data_saturation_preserves_the_eight_batch_control_reserve() {
    let (handle, _runner, _) = fake(None, false);
    let data: Vec<_> = (0..120)
        .map(|_| handle.batch(JournalLane::Data).unwrap())
        .collect();
    assert!(matches!(
        handle.batch(JournalLane::Data),
        Err(JournalError::Capacity { lane: "data" })
    ));
    let control: Vec<_> = (0..8)
        .map(|_| handle.batch(JournalLane::Control).unwrap())
        .collect();
    assert!(matches!(
        handle.batch(JournalLane::Control),
        Err(JournalError::Capacity { lane: "control" })
    ));
    drop((data, control));
}

#[test]
fn batch_reserves_before_push_and_rejects_fact_limit_plus_one() {
    let (handle, _runner, _) = fake(None, false);
    let mut batch = handle.batch(JournalLane::Data).unwrap();
    for _ in 0..128 {
        batch.push(begin_mutation("turn-one")).unwrap();
    }
    assert!(matches!(
        batch.push(begin_mutation("turn-over")),
        Err(JournalError::BatchLimit)
    ));
}

#[test]
fn control_uses_earliest_deadline_then_fifo_before_data() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (handle, runner, order) = fake(None, false);
        let base = now_millis();
        let data = handle
            .enqueue_one(JournalLane::Data, begin_mutation("data"), 0)
            .unwrap();
        let late = handle
            .enqueue_one(
                JournalLane::Control,
                begin_mutation("late"),
                base.saturating_add(30_000),
            )
            .unwrap();
        let early = handle
            .enqueue_one(
                JournalLane::Control,
                begin_mutation("early"),
                base.saturating_add(10_000),
            )
            .unwrap();
        handle.close_when_drained();
        runner.spawn().await.unwrap();
        let _ = (
            data.committed().await,
            late.committed().await,
            early.committed().await,
        );
        assert_eq!(&*order.lock().unwrap(), &["early", "late", "data"]);
    });
}

#[test]
fn queued_ticket_timeout_is_definitely_uncommitted_and_skipped_by_the_runner() {
    let (handle, runner, order) = fake(None, false);
    let ticket = handle
        .enqueue_one(
            JournalLane::Data,
            begin_mutation("queued-timeout"),
            now_millis().saturating_add(20),
        )
        .unwrap();
    assert!(matches!(
        ticket.blocking_committed(),
        Err(JournalError::Deadline)
    ));
    handle.close_when_drained();
    runner.run_blocking();
    assert!(order.lock().unwrap().is_empty());
    assert_eq!(handle.retained_counts().0, 0);
}

struct BlockingCommitStore {
    gate: Arc<(std::sync::Condvar, Mutex<(bool, bool)>)>,
}

impl AcpStore for BlockingCommitStore {
    fn commit(&mut self, _: &[StoreMutation]) -> Result<StoreCommit, StoreError> {
        let (ready, state) = &*self.gate;
        let mut state = state.lock().unwrap();
        state.0 = true;
        ready.notify_all();
        while !state.1 {
            let (next, timed) = ready
                .wait_timeout(state, sage_test_support::test_wait::HANG_GUARD)
                .unwrap();
            state = next;
            assert!(
                !timed.timed_out() || state.1,
                "the blocking commit store was never released by its test"
            );
        }
        Ok(StoreCommit {
            projection_revision: ProjectionRevision::new(1).unwrap(),
            results: Vec::new(),
        })
    }
}

#[test]
fn in_flight_ticket_timeout_is_commit_unknown_and_retains_capacity() {
    let gate = Arc::new((std::sync::Condvar::new(), Mutex::new((false, false))));
    let (handle, runner) = JournalHandle::new(BlockingCommitStore {
        gate: Arc::clone(&gate),
    });
    let mut ticket = handle
        .enqueue_one(
            JournalLane::Data,
            begin_mutation("in-flight-timeout"),
            now_millis().saturating_add(
                u64::try_from(sage_test_support::test_wait::BUDGET.as_millis()).unwrap(),
            ),
        )
        .unwrap();
    let thread = std::thread::spawn(move || runner.run_blocking());
    let (ready, state_lock) = &*gate;
    let mut state = state_lock.lock().unwrap();
    while !state.0 {
        let (next, timed) = ready
            .wait_timeout(state, sage_test_support::test_wait::HANG_GUARD)
            .unwrap();
        state = next;
        assert!(
            !timed.timed_out() || state.0,
            "the journal runner never entered the blocking commit store"
        );
    }
    drop(state);

    ticket.expire_deadline_for_test();
    assert!(matches!(
        ticket.blocking_committed(),
        Err(JournalError::Store(StoreError::CommitUnknown))
    ));
    let mut state = state_lock.lock().unwrap();
    state.1 = true;
    ready.notify_all();
    drop(state);
    handle.close_when_drained();
    thread.join().unwrap();
    assert_eq!(handle.retained_counts().0, 1);
    handle.release_unknown_reservations();
    assert_eq!(handle.retained_counts().0, 0);
}

struct PrepareCommitUnknownStore;

impl AcpStore for PrepareCommitUnknownStore {
    fn commit(&mut self, batch: &[StoreMutation]) -> Result<StoreCommit, StoreError> {
        match batch {
            [StoreMutation::LookupTurn(_)] => Ok(StoreCommit {
                projection_revision: ProjectionRevision::ZERO,
                results: vec![StoreMutationResult::Lookup(None)],
            }),
            [StoreMutation::PrepareTurn(_)] => Err(StoreError::CommitUnknown),
            _ => Err(StoreError::BatchShape),
        }
    }
}

#[test]
fn prepare_commit_unknown_retains_the_exact_turn_reservation_until_lookup_resolution() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (handle, runner) = JournalHandle::new(PrepareCommitUnknownStore);
        let runner = runner.spawn();
        let (coordinator, tree) = sender(&handle, snapshot(None));

        let Err(mut failure) = coordinator.prepare(&tree, command()).await else {
            panic!("commit-unknown must retain recovery")
        };
        assert!(matches!(
            failure.error,
            CoordinatorError::Journal(JournalError::Store(StoreError::CommitUnknown))
        ));
        let recovery = failure.recovery.take().expect("exact reserved Turn");
        let ambiguous = recovery.ambiguous().expect("lookup required");
        assert!(matches!(
            ambiguous.mutation(),
            StoreMutation::PrepareTurn(prepared)
                if prepared.client_intent_id == command().client_intent_id
        ));
        assert_turn_held(&tree);
        handle.close_when_drained();
        runner.await.unwrap();
        assert_eq!(handle.retained_counts().0, 1);
        let PrepareRecovery::Ambiguous(ambiguous) = recovery else {
            panic!("ambiguous recovery")
        };
        ambiguous.abort_proven_absent().unwrap();
        handle.release_unknown_reservations();
        assert_eq!(handle.retained_counts().0, 0);
        assert_turn_free(&tree);
    });
}

#[test]
fn post_commit_bootstrap_failure_retains_dispatch_and_terminal_release() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (handle, runner, _) = fake(None, false);
        let mailbox = Arc::new(ProjectionMailbox::default());
        mailbox
            .publish_committed(sage_acp_core::ProjectionChangedV1 {
                project_id: SageProjectId::parse("project-foreign").unwrap(),
                chat_id: SageChatId::parse("chat-foreign").unwrap(),
                session_id: SageAgentSessionId::parse("session-foreign").unwrap(),
                projection_revision: ProjectionRevision::new(1).unwrap(),
                child_projection_epoch: 0,
            })
            .unwrap();
        let coordinator =
            SendCoordinator::new(Arc::new(Authority(snapshot(None))), handle.clone(), mailbox);
        let tree = Scheduler::new().reserve_tree(owner()).unwrap();
        let runner = runner.spawn();

        let Err(mut failure) = coordinator.prepare(&tree, command()).await else {
            panic!("bootstrap failure must retain recovery")
        };
        assert!(matches!(failure.error, CoordinatorError::BootstrapRequired));
        let recovery = failure.recovery.take().expect("committed dispatch");
        let mut dispatch = match recovery.committed_dispatch() {
            Ok(dispatch) => dispatch,
            Err(_) => panic!("known Turn"),
        };
        assert_eq!(dispatch.turn_id(), &SageTurnId::parse("turn-one").unwrap());
        assert_turn_held(&tree);
        assert!(matches!(
            dispatch
                .observe(SendObservation::ProcessLost, None, now_millis() as i64)
                .await,
            Err(CoordinatorError::BootstrapRequired)
        ));
        assert_turn_free(&tree);
        handle.close_when_drained();
        runner.await.unwrap();
    });
}

#[test]
fn a_turn_the_chat_no_longer_allows_is_refused_before_journal_or_scheduler() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (handle, _runner, order) = fake(None, false);
        let (coordinator, tree) = sender(&handle, snapshot(None));
        use SessionAccessMode;
        use sage_acp_core::HarnessTurnAuthority;
        for mode in [
            Some(HarnessTurnAuthority::SessionMode("bypassPermissions")),
            Some(HarnessTurnAuthority::Access(SessionAccessMode::FullAccess)),
            None,
        ] {
            assert!(matches!(
                coordinator.open_harness_turn(&tree, mode, 1).await,
                Err(failure) if matches!(failure.error, CoordinatorError::Intent)
            ));
        }
        assert_turn_free(&tree);
        assert!(order.lock().unwrap().is_empty());
    });
}

#[test]
fn exact_duplicate_bypasses_an_occupied_turn_slot() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut duplicate = prepared(7);
        duplicate.disposition = MutationDisposition::Duplicate;
        let (handle, runner, _) = fake(Some(duplicate.clone()), false);
        let (coordinator, tree) = sender(&handle, snapshot(Some(duplicate.turn_id.clone())));
        let _occupied = tree
            .reserve_turn()
            .unwrap()
            .bind(duplicate.turn_id.clone())
            .unwrap();
        let runner_task = runner.spawn();
        assert!(matches!(
            coordinator.prepare(&tree, command()).await.unwrap(),
            PrepareDispatch::Duplicate
        ));
        handle.close_when_drained();
        runner_task.await.unwrap();
    });
}

#[test]
fn known_atomic_store_rejection_releases_only_the_turn_reservation() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (handle, runner, _) = fake(None, true);
        let (coordinator, tree) = sender(&handle, snapshot(None));
        let runner_task = runner.spawn();
        let result = coordinator.prepare(&tree, command()).await;
        assert!(matches!(
            result,
            Err(failure) if matches!(
                failure.error,
                CoordinatorError::Journal(JournalError::Store(StoreError::Capacity { .. }))
            )
        ));
        assert_turn_free(&tree);
        handle.close_when_drained();
        runner_task.await.unwrap();
    });
}

#[test]
fn adapter_cursor_progression_releases_capacity_only_after_exact_durable_terminal() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (handle, runner, _) = fake(None, false);
        let (coordinator, tree) = sender(&handle, snapshot(None));
        let runner_task = runner.spawn();
        let now = now_millis() as i64;
        let mut active = running_turn(&coordinator, &tree, now).await;

        let waiting = cursor("turn-one", TurnState::WaitingModel, 3, 4);
        assert_eq!(
            active.accept_adapter_commit(&waiting).unwrap(),
            MutationDisposition::Applied
        );
        assert_turn_held(&tree);

        let foreign = cursor("turn-foreign", TurnState::Completed, 4, 5);
        assert!(matches!(
            active.accept_adapter_commit(&foreign),
            Err(CoordinatorError::AdapterCursorForeign)
        ));
        assert_turn_held(&tree);

        let completed = cursor("turn-one", TurnState::Completed, 4, 5);
        assert_eq!(
            active.accept_adapter_commit(&completed).unwrap(),
            MutationDisposition::Applied
        );
        assert_eq!(
            active.accept_adapter_commit(&completed).unwrap(),
            MutationDisposition::Duplicate
        );
        assert_turn_free(&tree);
        assert!(matches!(
            active.accept_adapter_commit(&waiting),
            Err(CoordinatorError::AdapterCursorStale)
        ));
        handle.close_when_drained();
        runner_task.await.unwrap();
    });
}

#[test]
fn cancel_intent_commits_on_control_lane_before_adapter_queue_and_replays_once() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (handle, runner, order) = fake(None, false);
        let (coordinator, tree) = sender(&handle, snapshot(None));
        let runner_task = runner.spawn();
        let now = now_millis() as i64;
        let mut active = running_turn(&coordinator, &tree, now).await;
        let intent = ClientIntentId::parse("cancel-one").unwrap();
        let first = active
            .begin_cancel(intent.clone(), now.saturating_add(2))
            .await
            .unwrap();
        order.lock().unwrap().push("adapterCancelQueued".into());
        let duplicate = active
            .begin_cancel(intent, now.saturating_add(3))
            .await
            .unwrap();
        assert_eq!(first.disposition, MutationDisposition::Applied);
        assert_eq!(duplicate.disposition, MutationDisposition::Duplicate);
        assert_eq!(first.revision, duplicate.revision);
        assert_eq!(
            order.lock().unwrap()[2..],
            [
                "cancel:cancel-one",
                "adapterCancelQueued",
                "cancel:cancel-one"
            ]
        );
        assert!(matches!(
            active
                .begin_cancel(
                    ClientIntentId::parse("cancel-other").unwrap(),
                    now.saturating_add(4),
                )
                .await,
            Err(CoordinatorError::Journal(JournalError::Store(
                StoreError::Conflict {
                    resource: "cancelIntent"
                }
            )))
        ));
        assert_turn_held(&tree);
        handle.close_when_drained();
        runner_task.await.unwrap();
    });
}

fn cursor(turn_id: &str, state: TurnState, revision: u64, projection: u64) -> AdapterTurnCursor {
    AdapterTurnCursor::test_only(
        SageTurnId::parse(turn_id).unwrap(),
        state,
        DeliveryState::Correlated,
        EntityRevision::new(revision).unwrap(),
        ProjectionRevision::new(projection).unwrap(),
    )
}
