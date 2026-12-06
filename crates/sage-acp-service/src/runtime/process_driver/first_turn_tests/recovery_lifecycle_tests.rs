use super::*;
use crate::runtime::{
    EgressTransport, JournalHandle, JournalLane, ProjectionMailbox, ProjectionPublisher,
    SendCoordinator,
};
use sage_acp_core::terminal_detail;
use sage_acp_protocol::scheduler::{Scheduler, SchedulerError};
use sage_acp_store::store::{
    AcpStore, RecoverRuntimeCommand, StoreCommit, StoreError, StoreMutation, StoreMutationResult,
};

struct ClosingTransport {
    writes: Arc<AtomicUsize>,
    closes: Arc<AtomicUsize>,
}

impl EgressTransport for ClosingTransport {
    fn write(&mut self, _: &OutboundFrame) -> FrameWriteOutcome {
        self.writes.fetch_add(1, Ordering::SeqCst);
        FrameWriteOutcome::Complete
    }
}

impl StdinTransport for ClosingTransport {
    fn close(&mut self) {
        self.closes.fetch_add(1, Ordering::SeqCst);
    }
}

struct CommitUnknownStore;

impl AcpStore for CommitUnknownStore {
    fn commit(&mut self, batch: &[StoreMutation]) -> Result<StoreCommit, StoreError> {
        match batch {
            [StoreMutation::LookupTurn(_)] => Ok(StoreCommit {
                projection_revision: ProjectionRevision::new(1).unwrap(),
                results: vec![StoreMutationResult::Lookup(None)],
            }),
            [StoreMutation::PrepareTurn(_)] => Err(StoreError::CommitUnknown),
            _ => Err(StoreError::BatchShape),
        }
    }
}

struct Harness {
    database: Database,
    project_id: SageProjectId,
    chat_id: SageChatId,
    session_id: sage_acp_protocol::contract::SageAgentSessionId,
    epoch: RuntimeEpoch,
    ready_projection_revision: ProjectionRevision,
    now_millis: i64,
    owner: RuntimeOwner,
    journal: JournalHandle,
    journal_task: JournalThreadCleanup,
    scheduler: Scheduler,
    sessions: SessionCoordinator,
    mailbox: Arc<DriverMailbox>,
    context: FirstTurnWorkerContext<Authority>,
    root: TempRoot,
}

impl Harness {
    async fn start<T: StdinTransport>(
        terminal_states: VecDeque<TurnState>,
        transport: T,
    ) -> (
        Self,
        FirstTurnWorkerState<SequencedAdapter, Mapper, T, NoChildProcessControl>,
    ) {
        let FirstTurnFixture {
            database,
            project_id,
            chat_id,
            now_millis,
            publisher,
            journal,
            journal_task,
            scheduler,
            sessions,
            started,
            epoch,
            activation_journal,
            capabilities,
            external_session,
            owner,
            ready_projection_revision,
            root,
        } = prepare_first_turn_fixture().await;
        let adapter = SequencedAdapter {
            binding_digest: [0x11; 32],
            runtime_epoch: epoch,
            session_id: started.session_id.clone(),
            external_session_id: external_session.clone(),
            pending_message: None,
            prompt_ids: Arc::new(Mutex::new(Vec::new())),
            cancel_count: Arc::new(AtomicUsize::new(0)),
            terminal_states: Arc::new(Mutex::new(terminal_states)),
            next_request: 0,
            next_external_turn: 0,
        };
        let completed = CompletedActivationDriverParts {
            parts: IdleActivationParts::new(
                adapter,
                activation_journal,
                Mapper,
                ActivatedSession {
                    binding_digest: [0x11; 32],
                    project_id: project_id.clone(),
                    chat_id: chat_id.clone(),
                    session_id: started.session_id.clone(),
                    external_session_id: external_session,
                    runtime_epoch: epoch,
                    capabilities,
                    models: Vec::new(),
                    next_model_cursor: None,
                },
            ),
            idle_decoder: sage_acp_core::transport::IncrementalFrameDecoder::new(),
            transport,
            control: NoChildProcessControl {
                zero_checks: Arc::new(AtomicUsize::new(0)),
                harness_error: None,
            },
            owner: owner.clone(),
            clock: Arc::new(SystemDriverClock),
        };
        let mailbox = Arc::new(DriverMailbox::new().unwrap());
        let concrete_publisher: Arc<ProjectionMailbox> = Arc::clone(&publisher);
        let publisher: Arc<dyn ProjectionPublisher> = concrete_publisher;
        let authority = Arc::new(Authority(IntentSnapshot {
            project_id: project_id.clone(),
            project_generation: ProjectGeneration::ZERO,
            chat_id: chat_id.clone(),
            projection_revision: ready_projection_revision,
            intent_revision: ready_projection_revision,
            session_id: Some(started.session_id.clone()),
            runtime_epoch: Some(epoch),
            turn_id: None,
            turn_state: None,
            turn_revision: None,
        }));
        let context = FirstTurnWorkerContext {
            owner: owner.clone(),
            coordinator: SendCoordinator::new(authority, journal.clone(), Arc::clone(&publisher)),
            journal: journal.clone(),
            publisher,
            clock: Arc::new(SystemDriverClock),
            mailbox: Arc::clone(&mailbox),
            session_recovery: None,
            zero_sequence: std::sync::atomic::AtomicU64::new(0),
        };
        let harness = Self {
            database,
            project_id,
            chat_id,
            session_id: started.session_id,
            epoch,
            ready_projection_revision,
            now_millis,
            owner,
            journal,
            journal_task,
            scheduler,
            sessions,
            mailbox,
            context,
            root,
        };
        (harness, FirstTurnWorkerState::Idle(Box::new(completed)))
    }

    fn prepare_prompt_command(&self, intent_id: &str, text: &str, offset_ms: i64) -> WorkerCommand {
        WorkerCommand::PreparePrompt(HostPromptIntent {
            command: PrepareTurnCommand {
                project_id: self.project_id.clone(),
                project_generation: ProjectGeneration::ZERO,
                chat_id: self.chat_id.clone(),
                session_id: self.session_id.clone(),
                runtime_epoch: self.epoch,
                expected_projection_revision: self.ready_projection_revision,
                client_intent_id: ClientIntentId::parse(intent_id).unwrap(),
                prompt: Prompt::new("prompt", text).unwrap(),
                now_millis: self.now_millis + offset_ms,
            },
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        })
    }

    async fn step<T: StdinTransport>(
        &self,
        state: FirstTurnWorkerState<SequencedAdapter, Mapper, T, NoChildProcessControl>,
    ) -> FirstTurnWorkerState<SequencedAdapter, Mapper, T, NoChildProcessControl> {
        let ControlMessage::Worker(envelope) = self
            .mailbox
            .wait_next_until(None, self.context.clock.as_ref())
            .unwrap()
            .expect("queued worker command")
        else {
            panic!("expected worker command");
        };
        state.handle(&self.context, envelope).await
    }

    async fn drive_reusable<T: StdinTransport>(
        &self,
        state: FirstTurnWorkerState<SequencedAdapter, Mapper, T, NoChildProcessControl>,
        intent_id: &str,
    ) -> FirstTurnWorkerState<SequencedAdapter, Mapper, T, NoChildProcessControl> {
        let prepare = self
            .mailbox
            .submit_worker(self.prepare_prompt_command(intent_id, "turn-1", 3))
            .unwrap();
        let mut state = self.step(state).await;
        let WorkerReply::Prepared(turn_id) = prepare.recv().unwrap().unwrap() else {
            panic!("turn must prepare");
        };
        let dispatch = self
            .mailbox
            .submit_worker(WorkerCommand::DispatchPrompt {
                owner: self.owner.clone(),
                turn_id: turn_id.clone(),
            })
            .unwrap();
        state = self.step(state).await;
        assert!(matches!(
            dispatch.recv().unwrap(),
            Ok(WorkerReply::Write(LiveWrite::Complete))
        ));
        let observe = self
            .mailbox
            .submit_worker(WorkerCommand::ObserveSend {
                owner: self.owner.clone(),
                turn_id,
                observation: sage_acp_store::store::SendObservation::CompleteBytes,
            })
            .unwrap();
        state = self.step(state).await;
        assert!(matches!(observe.recv().unwrap(), Ok(WorkerReply::Unit)));
        self.mailbox.try_push_chunk(b"{}\n".to_vec()).unwrap();
        let FirstTurnWorkerState::Active(mut active) = state else {
            panic!("expected Active state");
        };
        active
            .turn
            .driver
            .run_next(self.mailbox.as_ref())
            .await
            .expect("active driver must ingest terminal chunk");
        let cursor = active
            .turn
            .driver
            .latest_durable_turn_cursor()
            .cloned()
            .expect("turn did not record durable terminal");
        let state = FirstTurnWorkerState::Active(active);
        let accept = self
            .mailbox
            .submit_worker(WorkerCommand::AcceptTerminal {
                owner: self.owner.clone(),
                cursor,
            })
            .unwrap();
        let state = self.step(state).await;
        assert!(matches!(accept.recv().unwrap(), Ok(WorkerReply::Unit)));
        assert!(
            matches!(state, FirstTurnWorkerState::Reusable(_)),
            "AcceptTerminal must hand off to Reusable"
        );
        state
    }

    fn finish(self) {
        drop(self.context);
        drop(self.sessions);
        drop(self.scheduler);
        drop(self.journal);
        self.journal_task.finish();
        drop(self.database);
        drop(self.root);
    }
}

#[test]
fn halted_bind_failure_closes_transport_and_retains_scheduler_lease_until_recovered() {
    sage_test_support::test_wait::guarded("halted bind failure RAII guard", async {
        let writes = Arc::new(AtomicUsize::new(0));
        let closes = Arc::new(AtomicUsize::new(0));
        let (harness, state) = Harness::start(
            VecDeque::new(),
            ClosingTransport {
                writes: Arc::clone(&writes),
                closes: Arc::clone(&closes),
            },
        )
        .await;

        let prepare = harness
            .mailbox
            .submit_worker(harness.prepare_prompt_command("intent-halted-bind-1", "hello", 3))
            .unwrap();
        let state = harness.step(state).await;
        let WorkerReply::Prepared(turn_id) = prepare.recv().unwrap().unwrap() else {
            panic!("prepared turn expected");
        };
        let FirstTurnWorkerState::Prepared {
            mut turn,
            prompt,
            access_mode,
        } = state
        else {
            panic!("expected Prepared state");
        };
        turn.parts
            .accept_idle_stdout_chunk(b"{\"partial\":")
            .unwrap();
        let state = FirstTurnWorkerState::Prepared {
            turn,
            prompt,
            access_mode,
        };
        let dispatch = harness
            .mailbox
            .submit_worker(WorkerCommand::DispatchPrompt {
                owner: harness.owner.clone(),
                turn_id,
            })
            .unwrap();
        let state = harness.step(state).await;
        assert!(matches!(
            dispatch.recv().unwrap(),
            Err(HostError::RecoveryRequired)
        ));
        let FirstTurnWorkerState::Recovery(ref recovery) = state else {
            panic!("worker must enter Recovery");
        };
        let FirstTurnWorkerRecovery::Halted(ref guard) = **recovery else {
            panic!("expected RetainedRecoveryGuard in Halted recovery");
        };
        assert_eq!(guard.phase(), "bind-precondition");
        assert_eq!(closes.load(Ordering::SeqCst), 0);

        let rejected = harness
            .mailbox
            .submit_worker(harness.prepare_prompt_command("intent-halted-bind-2", "rejected", 4))
            .unwrap();
        let state = harness.step(state).await;
        assert!(matches!(
            rejected.recv().unwrap(),
            Err(HostError::RecoveryRequired)
        ));
        assert!(matches!(
            state,
            FirstTurnWorkerState::Recovery(ref recovery)
                if matches!(**recovery, FirstTurnWorkerRecovery::Halted(_))
        ));
        assert_eq!(closes.load(Ordering::SeqCst), 0);

        drop(state);
        assert_eq!(
            closes.load(Ordering::SeqCst),
            1,
            "dropping RetainedRecoveryGuard must close transport stdin once"
        );
        assert_eq!(writes.load(Ordering::SeqCst), 0);
        assert!(
            harness.scheduler.active().is_some(),
            "scheduler lease must remain fail-closed until zero-process recovery"
        );
        harness
            .scheduler
            .recover_owner_after_zero_process(&harness.owner)
            .unwrap();
        assert!(harness.scheduler.active().is_none());
        harness.finish();
    });
}

#[test]
fn non_completed_reusable_rejects_begin_park_and_park_retains_proof() {
    sage_test_support::test_wait::guarded(
        "non-completed reusable BeginPark and proof retention",
        async {
            let writes = Arc::new(AtomicUsize::new(0));
            let closes = Arc::new(AtomicUsize::new(0));
            let (harness, state) = Harness::start(
                VecDeque::from([TurnState::Cancelled]),
                ClosingTransport {
                    writes: Arc::clone(&writes),
                    closes: Arc::clone(&closes),
                },
            )
            .await;
            let state = harness
                .drive_reusable(state, "intent-cancelled-reusable")
                .await;

            let begin_park = harness
                .mailbox
                .submit_worker(WorkerCommand::BeginPark)
                .unwrap();
            let state = harness.step(state).await;
            assert!(matches!(begin_park.recv().unwrap(), Err(HostError::State)));
            let FirstTurnWorkerState::Reusable(parts) = state else {
                panic!("BeginPark refusal must keep worker Reusable");
            };
            assert_eq!(parts.terminal_cursor().state(), TurnState::Cancelled);

            let Ok(closing) = ReusableCloseBeginState::begin_park(*parts).await else {
                panic!("begin_park must succeed");
            };
            let Ok(zero) = closing.converge_zero(1) else {
                panic!("converge_zero must succeed");
            };
            let Err(first_err) = zero.park().await else {
                panic!("park must fail on non-completed cursor");
            };
            assert!(matches!(first_err.error, CloseError::Intent));
            let Err(second_err) = first_err.state.park().await else {
                panic!("second park must still reject");
            };
            assert!(
                matches!(second_err.error, CloseError::Intent),
                "proof must remain retained across CloseError::Intent rather than failing with CloseError::Proof"
            );
            drop(second_err);
            assert!(
                harness.scheduler.active().is_some(),
                "scheduler lease must remain fail-closed until recovered"
            );
            harness
                .scheduler
                .recover_owner_after_zero_process(&harness.owner)
                .unwrap();
            harness.finish();
        },
    );
}

#[test]
fn completed_reusable_zero_park_retains_proof_on_coordinator_rejection() {
    sage_test_support::test_wait::guarded("reusable zero park proof retention", async {
        let (harness, state) = Harness::start(
            VecDeque::from([TurnState::Completed]),
            ClosingTransport {
                writes: Arc::new(AtomicUsize::new(0)),
                closes: Arc::new(AtomicUsize::new(0)),
            },
        )
        .await;
        let FirstTurnWorkerState::Reusable(parts) = harness
            .drive_reusable(state, "intent-completed-park-fail")
            .await
        else {
            panic!("expected Reusable");
        };
        let Ok(closing) = ReusableCloseBeginState::begin_park(*parts).await else {
            panic!("begin_park must succeed");
        };
        let Ok(zero) = closing.converge_zero(1) else {
            panic!("converge_zero must succeed");
        };

        harness
            .journal
            .enqueue_one(
                JournalLane::Control,
                StoreMutation::RecoverRuntimeAfterZero(RecoverRuntimeCommand {
                    project_id: harness.project_id.clone(),
                    chat_id: harness.chat_id.clone(),
                    session_id: harness.session_id.clone(),
                    runtime_epoch: harness.epoch,
                    terminal_reason: terminal_detail::runtime_lost(TreeExit::Cancelled, None, None),
                    now_millis: harness.now_millis + 50,
                }),
                u64::try_from(sage_core::time::now_millis()).unwrap() + 5_000,
            )
            .unwrap()
            .committed()
            .await
            .unwrap();

        let Err(first_err) = zero.park().await else {
            panic!("park must fail after session recovery");
        };
        assert!(matches!(first_err.error, CloseError::Session(_)));
        let Err(second_err) = first_err.state.park().await else {
            panic!("second park must still see coordinator rejection");
        };
        assert!(
            matches!(second_err.error, CloseError::Session(_)),
            "zero-process proof must be preserved on SessionCoordinatorError"
        );
        drop(second_err);
        harness
            .scheduler
            .recover_owner_after_zero_process(&harness.owner)
            .unwrap();
        harness.finish();
    });
}

#[test]
fn configuration_shutdown_after_durable_completed_closes_stdin_only_once() {
    sage_test_support::test_wait::guarded(
        "single close_stdin across configuration and shutdown",
        async {
            let writes = Arc::new(AtomicUsize::new(0));
            let closes = Arc::new(AtomicUsize::new(0));
            let (harness, state) = Harness::start(
                VecDeque::from([TurnState::Completed]),
                ClosingTransport {
                    writes: Arc::clone(&writes),
                    closes: Arc::clone(&closes),
                },
            )
            .await;
            let state = harness
                .drive_reusable(state, "intent-single-close-stdin")
                .await;
            let writes_before_shutdown = writes.load(Ordering::SeqCst);
            assert_eq!(closes.load(Ordering::SeqCst), 0);

            let _shutdown_reply = harness
                .mailbox
                .submit_worker(WorkerCommand::Shutdown)
                .unwrap();
            let (mut exit_state, reason) =
                super::super::live_runner::drive_for_test(state, &harness.context).await;
            assert_eq!(reason, TreeExit::Cancelled);
            assert_eq!(
                closes.load(Ordering::SeqCst),
                0,
                "drive/configuration must defer closing stdin to live_runner shutdown"
            );
            assert_eq!(writes.load(Ordering::SeqCst), writes_before_shutdown);
            assert!(exit_state.close_stdin_for_shutdown());
            assert_eq!(
                closes.load(Ordering::SeqCst),
                1,
                "shutdown must close stdin exactly once"
            );
            assert_eq!(
                writes.load(Ordering::SeqCst),
                writes_before_shutdown + 1,
                "shutdown must write CloseSession at most once"
            );

            drop(exit_state);
            harness
                .scheduler
                .recover_owner_after_zero_process(&harness.owner)
                .unwrap();
            harness.finish();
        },
    );
}

#[test]
fn prepare_recovery_release_keeps_scheduler_slot_charged_until_zero_recovery() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let project_id = SageProjectId::new();
        let chat_id = SageChatId::new();
        let session_id = sage_acp_protocol::contract::SageAgentSessionId::new();
        let epoch = RuntimeEpoch::new(1).unwrap();
        let owner = RuntimeOwner {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            session_id: session_id.clone(),
            runtime_epoch: epoch,
        };
        let (handle, runner) = JournalHandle::new(CommitUnknownStore);
        let runner = runner.spawn();
        let coordinator = SendCoordinator::new(
            Arc::new(Authority(IntentSnapshot {
                project_id: project_id.clone(),
                project_generation: ProjectGeneration::ZERO,
                chat_id: chat_id.clone(),
                projection_revision: ProjectionRevision::new(1).unwrap(),
                intent_revision: ProjectionRevision::new(1).unwrap(),
                session_id: Some(session_id.clone()),
                runtime_epoch: Some(epoch),
                turn_id: None,
                turn_state: None,
                turn_revision: None,
            })),
            handle.clone(),
            Arc::new(ProjectionMailbox::default()),
        );
        let scheduler = Scheduler::new();
        let tree = scheduler.reserve_tree(owner.clone()).unwrap();
        let err = coordinator
            .prepare(
                &tree,
                PrepareTurnCommand {
                    project_id,
                    project_generation: ProjectGeneration::ZERO,
                    chat_id,
                    session_id,
                    runtime_epoch: epoch,
                    expected_projection_revision: ProjectionRevision::new(1).unwrap(),
                    client_intent_id: ClientIntentId::parse("intent-prepare-release").unwrap(),
                    prompt: Prompt::new("prompt", "ambiguous").unwrap(),
                    now_millis: sage_core::time::now_millis(),
                },
            )
            .await
            .err()
            .expect("commit unknown must fail prepare");
        let recovery = err.recovery.expect("must retain ambiguous recovery");
        assert_eq!(recovery.kind(), "ambiguous");
        recovery.release();
        assert!(matches!(
            tree.reserve_turn(),
            Err(SchedulerError::TurnCapacity)
        ));
        assert!(scheduler.active().is_some());

        handle.close_when_drained();
        runner.await.unwrap();
        handle.release_unknown_reservations();
        drop(tree);
        scheduler.recover_owner_after_zero_process(&owner).unwrap();
        assert!(scheduler.active().is_none());
    });
}
