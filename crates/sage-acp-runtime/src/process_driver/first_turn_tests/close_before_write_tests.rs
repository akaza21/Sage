use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CloseBeforeWriteCase {
    EarlyStdoutBeforeObservation,
    Idle,
    IdleReaderEofPrompt,
    IdleReaderEofClose,
    IdleReaderEofConfigure,
    IdleReaderEofThenProcessExitDeadline,
    IdleReaderEofDeadline,
    IdlePendingConfigReaderEofDeadline,
    IdleExpiredUsageRead,
    PreparedReaderEofDispatch,
    PreparedEarlyStdout,
    PreparedEarlyFailedStdout,
    PreparedUnexpectedStdout,
    ActiveProcessExitDeadline,
    ActiveReadyForWriteProcessExitDeadline,
    ActiveReaderEofThenProcessExitDeadline,
    ReusableReaderEofThenProcessExitDeadline,
    ReusableReaderEofDeadline,
    ReusablePendingConfigReaderEofDeadline,
    ReusableDeclinedHarnessStarts,
    Prepared,
    BeginSendAppliedUnknown,
    BeginSendNotAppliedUnknown,
    FinalStdoutAppliedUnknown,
    FinalStdoutNotAppliedUnknown,
}

impl CloseBeforeWriteCase {
    fn prepares_turn(self) -> bool {
        !matches!(
            self,
            Self::Idle
                | Self::IdleReaderEofPrompt
                | Self::IdleReaderEofClose
                | Self::IdleReaderEofConfigure
                | Self::IdleReaderEofThenProcessExitDeadline
                | Self::IdleReaderEofDeadline
                | Self::IdlePendingConfigReaderEofDeadline
                | Self::IdleExpiredUsageRead
        )
    }

    fn begin_send_injection(self) -> Option<bool> {
        match self {
            Self::BeginSendAppliedUnknown => Some(true),
            Self::BeginSendNotAppliedUnknown => Some(false),
            _ => None,
        }
    }

    fn final_stdout_injection(self) -> Option<bool> {
        match self {
            Self::FinalStdoutAppliedUnknown => Some(true),
            Self::FinalStdoutNotAppliedUnknown => Some(false),
            _ => None,
        }
    }

    fn dispatches_prompt(self) -> bool {
        matches!(
            self,
            Self::EarlyStdoutBeforeObservation
                | Self::ActiveProcessExitDeadline
                | Self::ActiveReadyForWriteProcessExitDeadline
                | Self::ActiveReaderEofThenProcessExitDeadline
                | Self::ReusableReaderEofThenProcessExitDeadline
                | Self::ReusableReaderEofDeadline
                | Self::ReusablePendingConfigReaderEofDeadline
                | Self::ReusableDeclinedHarnessStarts
                | Self::PreparedReaderEofDispatch
        ) || self.begin_send_injection().is_some()
            || self.final_stdout_injection().is_some()
    }

    fn uses_deadline_clock(self) -> bool {
        matches!(
            self,
            Self::ActiveProcessExitDeadline
                | Self::ActiveReadyForWriteProcessExitDeadline
                | Self::ActiveReaderEofThenProcessExitDeadline
                | Self::IdleReaderEofThenProcessExitDeadline
                | Self::IdleReaderEofDeadline
                | Self::IdlePendingConfigReaderEofDeadline
                | Self::ReusableReaderEofThenProcessExitDeadline
                | Self::ReusableReaderEofDeadline
                | Self::ReusablePendingConfigReaderEofDeadline
        )
    }

    fn needs_final_stdout(self) -> bool {
        self.final_stdout_injection().is_some()
            || matches!(
                self,
                Self::ReusableReaderEofThenProcessExitDeadline
                    | Self::EarlyStdoutBeforeObservation
                    | Self::ReusableReaderEofDeadline
                    | Self::ReusablePendingConfigReaderEofDeadline
                    | Self::ReusableDeclinedHarnessStarts
            )
    }

    fn harness_error(self) -> Option<&'static str> {
        (self == Self::ActiveReaderEofThenProcessExitDeadline).then_some("usage limit reached")
    }
}

macro_rules! close_before_write_tests {
    ($($name:ident => $case:ident),+ $(,)?) => {
        $(
            #[test]
            fn $name() {
                close_before_first_write(CloseBeforeWriteCase::$case);
            }
        )+
    };
}

close_before_write_tests! {
    activated_idle_session_closes_without_fabricating_a_turn => Idle,
    idle_reader_eof_blocks_a_queued_prompt_without_fabricating_a_turn => IdleReaderEofPrompt,
    idle_reader_eof_allows_a_queued_close_to_complete => IdleReaderEofClose,
    idle_reader_eof_blocks_configuration_before_it_writes => IdleReaderEofConfigure,
    idle_reader_eof_preserves_a_queued_process_exit_at_its_deadline => IdleReaderEofThenProcessExitDeadline,
    idle_reader_eof_deadline_exits_without_spinning => IdleReaderEofDeadline,
    idle_pending_config_reader_eof_fails_at_its_deadline => IdlePendingConfigReaderEofDeadline,
    an_expired_usage_read_is_abandoned_and_admits_the_next_read => IdleExpiredUsageRead,
    prepared_reader_eof_blocks_a_queued_prompt_dispatch_without_writing => PreparedReaderEofDispatch,
    active_non_stdout_process_exit_resolves_at_its_deadline => ActiveProcessExitDeadline,
    active_ready_for_write_process_exit_resolves_at_its_deadline => ActiveReadyForWriteProcessExitDeadline,
    active_reader_eof_preserves_a_queued_process_exit_at_its_deadline => ActiveReaderEofThenProcessExitDeadline,
    reusable_reader_eof_preserves_a_queued_process_exit_at_its_deadline => ReusableReaderEofThenProcessExitDeadline,
    reusable_reader_eof_deadline_exits_without_spinning => ReusableReaderEofDeadline,
    reusable_pending_config_reader_eof_fails_at_its_deadline => ReusablePendingConfigReaderEofDeadline,
    harness_starts_buffered_in_one_chunk_are_all_declined_before_the_runner_waits => ReusableDeclinedHarnessStarts,
    prepared_turn_closes_as_cancelled_without_writing_prompt_or_cancel => Prepared,
    prepared_runner_accepts_early_mcp_status_before_dispatch => PreparedEarlyStdout,
    prepared_runner_buffers_early_browser_failure_before_dispatch => PreparedEarlyFailedStdout,
    prepared_runner_rejects_unrelated_non_ignorable_stdout => PreparedUnexpectedStdout,
    applied_begin_send_commit_unknown_reconciles_without_prompt_replay => BeginSendAppliedUnknown,
    absent_begin_send_commit_unknown_reconciles_without_prompt_replay => BeginSendNotAppliedUnknown,
    final_stdout_commit_unknown_after_process_exit_reconciles_before_terminalizing => FinalStdoutAppliedUnknown,
    absent_final_stdout_commit_unknown_after_process_exit_reconciles_before_terminalizing => FinalStdoutNotAppliedUnknown,
}

pub(super) fn close_before_first_write(case: CloseBeforeWriteCase) {
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(run_close_before_write_case(case));
        })
        .unwrap()
        .join()
        .unwrap();
}

struct CloseHarness {
    root: TempRoot,
    database: Database,
    project_id: SageProjectId,
    chat_id: SageChatId,
    now: i64,
    journal: JournalHandle,
    journal_task: JournalThreadCleanup,
    scheduler: Scheduler,
    sessions: SessionCoordinator,
    started: SessionMutation,
    epoch: RuntimeEpoch,
    owner: RuntimeOwner,
    ready: ActivationReceipt,
    zero_checks: Arc<AtomicUsize>,
    cancel_count: Arc<AtomicUsize>,
    deadline_clock: Arc<DeadlineClock>,
    begin_send_injection: Arc<Mutex<Option<bool>>>,
    inbound_injection: Arc<Mutex<Option<bool>>>,
    active_turn_lookups: Arc<AtomicUsize>,
    mailbox: Arc<DriverMailbox>,
    context: Option<FirstTurnWorkerContext<Authority>>,
    state: TestWorkerState,
}

impl CloseHarness {
    async fn new(case: CloseBeforeWriteCase) -> Self {
        let root = TempRoot::new("sage-idle-close");
        fs::create_dir_all(root.path()).unwrap();
        let begin_send_injection = Arc::new(Mutex::new(None));
        let inbound_injection = Arc::new(Mutex::new(None));
        let active_turn_lookups = Arc::new(AtomicUsize::new(0));
        let (bs, ib, lk) = (
            Arc::clone(&begin_send_injection),
            Arc::clone(&inbound_injection),
            Arc::clone(&active_turn_lookups),
        );
        let seeded = seed_activated_session(
            root.path(),
            "chat-idle-close",
            "Idle Close",
            "idle-close-journal",
            "binding-idle",
            "33",
            "44",
            "intent-idle-start",
            "intent-idle-activate",
            "external-idle",
            move |db| CommitUnknownOnceStore {
                inner: DatabaseAcpStore::new(db.clone()),
                begin_send: bs,
                adapter_inbound_batch: ib,
                active_turn_lookups: lk,
            },
        )
        .await;
        let zero_checks = Arc::new(AtomicUsize::new(0));
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let deadline_clock = Arc::new(DeadlineClock::default());
        deadline_clock.set(seeded.now_millis);
        let clock: Arc<dyn DriverClock> = if case.uses_deadline_clock() {
            Arc::clone(&deadline_clock) as Arc<dyn DriverClock>
        } else {
            Arc::new(SystemDriverClock)
        };
        let make_id = |turn_id| AdapterIdentity {
            binding_digest: [0x33; 32],
            runtime_epoch: seeded.epoch,
            session_id: seeded.started.session_id.clone(),
            external_id: seeded.external_session.clone(),
            turn_id,
            turn_client_message_id: None,
        };
        let final_stdout = case.needs_final_stdout().then(|| {
            make_id(Some(
                ExternalId::new("externalTurn", "final-stdout").unwrap(),
            ))
        });
        let harness_session =
            (case == CloseBeforeWriteCase::ReusableDeclinedHarnessStarts).then(|| make_id(None));
        let digest = if case == CloseBeforeWriteCase::Prepared {
            [0; 32]
        } else {
            [0x33; 32]
        };
        let completed = CompletedActivationDriverParts {
            parts: IdleActivationParts::new(
                first_turn_adapter(Arc::clone(&cancel_count), final_stdout, harness_session),
                seeded.activation_journal,
                Mapper,
                ActivatedSession::for_test(
                    seeded.owner.clone(),
                    digest,
                    seeded.external_session,
                    capabilities(),
                ),
            ),
            idle_decoder: sage_acp_core::IncrementalFrameDecoder::new(),
            transport: Transport(Mutex::new(VecDeque::new())),
            control: NoChildProcessControl {
                zero_checks: Arc::clone(&zero_checks),
                harness_error: case.harness_error(),
            },
            owner: seeded.owner.clone(),
            clock: Arc::clone(&clock),
        };
        let authority = Arc::new(Authority(idle_intent_snapshot(
            &seeded.owner,
            seeded.ready_projection_revision,
        )));
        let mailbox = Arc::new(DriverMailbox::new().unwrap());
        let context = FirstTurnWorkerContext {
            owner: seeded.owner.clone(),
            coordinator: SendCoordinator::new(
                authority,
                seeded.journal.clone(),
                seeded.publisher.clone(),
            ),
            journal: seeded.journal.clone(),
            publisher: seeded.publisher,
            clock,
            mailbox: Arc::clone(&mailbox),
            session_recovery: None,
            zero_sequence: std::sync::atomic::AtomicU64::new(0),
        };
        Self {
            root,
            database: seeded.database,
            project_id: seeded.project_id,
            chat_id: seeded.chat_id,
            now: seeded.now_millis,
            journal: seeded.journal,
            journal_task: seeded.journal_task,
            scheduler: seeded.scheduler,
            sessions: seeded.sessions,
            started: seeded.started,
            epoch: seeded.epoch,
            owner: seeded.owner,
            ready: ActivationReceipt {
                projection_revision: seeded.ready_projection_revision,
            },
            zero_checks,
            cancel_count,
            deadline_clock,
            begin_send_injection,
            inbound_injection,
            active_turn_lookups,
            mailbox,
            context: Some(context),
            state: FirstTurnWorkerState::Idle(Box::new(completed)),
        }
    }

    fn ctx(&self) -> &FirstTurnWorkerContext<Authority> {
        self.context.as_ref().unwrap()
    }

    async fn step(
        &mut self,
        command: WorkerCommand,
        label: &str,
    ) -> Result<WorkerReply, HostError> {
        let state = std::mem::replace(&mut self.state, FirstTurnWorkerState::Closed);
        let (next, reply) =
            submit_worker_step_with(&self.mailbox, self.ctx(), state, command, label).await;
        self.state = next;
        reply
    }

    fn prepared_turn_id(&self) -> sage_acp_protocol::contract::SageTurnId {
        let FirstTurnWorkerState::Prepared { turn, .. } = &self.state else {
            panic!("expected prepared state");
        };
        turn.dispatch.turn_id().clone()
    }

    fn active_turn_id(&self) -> sage_acp_protocol::contract::SageTurnId {
        let FirstTurnWorkerState::Active(active) = &self.state else {
            panic!("expected active state");
        };
        active.turn.dispatch.turn_id().clone()
    }

    async fn drive_eof_deadline(&mut self, with_process_exit: bool, label: &str) {
        let deadline = self.now + tree_termination_millis();
        self.mailbox
            .signal_reader_terminal(ReaderTerminal::Eof)
            .unwrap();
        let reads_before = self.deadline_clock.read_count();
        if with_process_exit {
            self.deadline_clock
                .advance_after_next_read_with_process_exit(Arc::clone(&self.mailbox), deadline);
        } else {
            self.deadline_clock.advance_after_next_read(deadline);
        }
        let state = std::mem::replace(&mut self.state, FirstTurnWorkerState::Closed);
        let (next, reason) = tokio::time::timeout(
            Duration::from_millis(50),
            super::super::live_runner::drive_for_test(state, self.ctx()),
        )
        .await
        .expect(label);
        self.state = next;
        assert_eq!(self.deadline_clock.hook_read(), reads_before + 1);
        assert_eq!(
            reason,
            TreeExit::Exited {
                code: with_process_exit.then_some(17),
            }
        );
    }

    fn run_pending_config_eof_deadline(&mut self) {
        let state = std::mem::replace(&mut self.state, FirstTurnWorkerState::Closed);
        let reason = configured_runner_reaches_reader_eof_deadline(
            state,
            self.context.take().unwrap(),
            Arc::clone(&self.mailbox),
            self.owner.clone(),
            Arc::clone(&self.deadline_clock),
            self.now + tree_termination_millis(),
        );
        assert_eq!(reason, TreeExit::Exited { code: None });
    }

    async fn advance_active_to_reusable(&mut self) {
        let turn_id = self.active_turn_id();
        let reply = self
            .step(
                WorkerCommand::ObserveSend {
                    owner: self.owner.clone(),
                    turn_id,
                    observation: SendObservation::CompleteBytes,
                },
                "complete-byte observation",
            )
            .await;
        assert!(matches!(reply, Ok(WorkerReply::Unit)));
        let state = std::mem::replace(&mut self.state, FirstTurnWorkerState::Closed);
        let (next, cursor) = drive_active_to_terminal(&self.mailbox, state).await;
        self.state = next;
        let reply = self
            .step(
                WorkerCommand::AcceptTerminal {
                    owner: self.owner.clone(),
                    cursor,
                },
                "accept terminal",
            )
            .await;
        assert!(matches!(reply, Ok(WorkerReply::Unit)));
        assert!(matches!(self.state, FirstTurnWorkerState::Reusable(_)));
    }

    fn finish(self) {
        drop(self.state);
        drop(self.context);
        drop(self.sessions);
        drop(self.scheduler);
        drop(self.journal);
        self.journal_task.finish();
        drop(self.database);
        drop(self.root);
    }
}

async fn run_close_before_write_case(case: CloseBeforeWriteCase) {
    let mut h = CloseHarness::new(case).await;
    run_close_before_write_body(&mut h, case).await;
    h.finish();
}

async fn run_close_before_write_body(h: &mut CloseHarness, case: CloseBeforeWriteCase) {
    match case {
        CloseBeforeWriteCase::IdlePendingConfigReaderEofDeadline => {
            h.run_pending_config_eof_deadline();
            return;
        }
        CloseBeforeWriteCase::IdleReaderEofThenProcessExitDeadline
        | CloseBeforeWriteCase::IdleReaderEofDeadline => {
            h.drive_eof_deadline(
                case == CloseBeforeWriteCase::IdleReaderEofThenProcessExitDeadline,
                "idle runner reaches the reader EOF deadline",
            )
            .await;
            return;
        }
        CloseBeforeWriteCase::IdleReaderEofPrompt => {
            let cmd = build_prepare_prompt_cmd(
                &h.owner,
                h.ready.projection_revision,
                ClientIntentId::parse("intent-eof-prompt").unwrap(),
                "must-not-write-after-eof",
                h.now + 3,
            );
            let rx = h.mailbox.submit_worker(cmd).unwrap();
            let Some(ControlMessage::Worker(env)) = h
                .mailbox
                .wait_next_until(None, h.ctx().clock.as_ref())
                .unwrap()
            else {
                panic!("worker command")
            };
            signal_eof_and_expect(&h.mailbox, h.ctx().clock.as_ref());
            let state = std::mem::replace(&mut h.state, FirstTurnWorkerState::Closed);
            h.state = state.handle(h.ctx(), env).await;
            assert!(matches!(
                rx.recv_timeout(tree_termination_deadline()),
                Ok(Err(HostError::RecoveryRequired))
            ));
            assert!(matches!(h.state, FirstTurnWorkerState::Idle(_)));
            let turns: i64 = h
                .database
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM turns WHERE session_id=?1",
                    [h.started.session_id.as_str()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(turns, 0);
            return;
        }
        CloseBeforeWriteCase::IdleReaderEofClose => {
            let close = build_close_cmd(
                &h.owner,
                h.ready.projection_revision,
                "intent-eof-close",
                h.now + 3,
            );
            signal_eof_and_expect(&h.mailbox, h.ctx().clock.as_ref());
            let state = std::mem::replace(&mut h.state, FirstTurnWorkerState::Closed);
            h.state = close_sequence(&h.mailbox, h.ctx(), state, close, &h.owner).await;
            return;
        }
        CloseBeforeWriteCase::IdleExpiredUsageRead => {
            let host = std::thread::spawn({
                let mailbox = Arc::clone(&h.mailbox);
                let owner = h.owner.clone();
                move || {
                    let read = |deadline: Duration| {
                        let (sender, completion) = mpsc::sync_channel(1);
                        let rx = mailbox
                            .submit_worker_until(
                                WorkerCommand::NativeRpc {
                                    intent: sage_acp_core::NativeRpcIntent {
                                        owner: owner.clone(),
                                        request: sage_acp_core::NativeRpcRequest::UsageRead,
                                    },
                                    completion: crate::NativeRpcCompletionSink::new(move |res| {
                                        drop(sender.send(res))
                                    }),
                                },
                                Instant::now() + deadline,
                            )
                            .unwrap();
                        (rx, completion)
                    };
                    let (first, expired) = read(Duration::from_millis(250));
                    assert!(matches!(
                        first.recv_timeout(tree_termination_deadline()),
                        Ok(Ok(WorkerReply::Unit))
                    ));
                    assert_eq!(
                        expired.recv_timeout(tree_termination_deadline()),
                        Ok(Err(HostError::Deadline))
                    );
                    let (second, _pending) = read(tree_termination_deadline());
                    let admitted = second.recv_timeout(tree_termination_deadline());
                    drop(mailbox.submit_worker(WorkerCommand::Shutdown).unwrap());
                    admitted
                }
            });
            let state = std::mem::replace(&mut h.state, FirstTurnWorkerState::Closed);
            let (next, reason) = tokio::time::timeout(
                tree_termination_deadline(),
                super::super::live_runner::drive_for_test(state, h.ctx()),
            )
            .await
            .expect("idle runner settles the expired read before shutdown");
            h.state = next;
            assert!(matches!(host.join().unwrap(), Ok(Ok(WorkerReply::Unit))));
            assert_eq!(reason, TreeExit::ParentShutdown);
            return;
        }
        CloseBeforeWriteCase::IdleReaderEofConfigure => {
            let obs = Arc::new(Mutex::new(None));
            let obs_clone = Arc::clone(&obs);
            let rx = h
                .mailbox
                .submit_worker(WorkerCommand::ConfigureSession {
                    intent: config_mode_intent(h.owner.clone()),
                    completion: crate::ConfigCompletionSink::new(move |res| {
                        *obs_clone.lock().unwrap() = Some(res);
                    }),
                })
                .unwrap();
            let Some(ControlMessage::Worker(cmd)) = h
                .mailbox
                .wait_next_until(None, h.ctx().clock.as_ref())
                .unwrap()
            else {
                panic!("worker command")
            };
            signal_eof_and_expect(&h.mailbox, h.ctx().clock.as_ref());
            let (WorkerCommand::ConfigureSession { intent, completion }, responder) =
                cmd.into_parts()
            else {
                panic!("configuration command")
            };
            let result = h.state.begin_configure(
                h.context.as_ref().unwrap(),
                &intent,
                Instant::now() + tree_termination_deadline(),
            );
            responder.respond(result.clone().map(|()| WorkerReply::Unit));
            completion.complete(result);
            assert!(matches!(
                rx.recv_timeout(tree_termination_deadline()),
                Ok(Err(HostError::RecoveryRequired))
            ));
            assert_eq!(
                obs.lock().unwrap().take(),
                Some(Err(HostError::RecoveryRequired))
            );
            assert!(!h.state.config_pending());
            return;
        }
        _ => {}
    }

    let expected_rev = if case.prepares_turn() {
        let cmd = build_prepare_prompt_cmd(
            &h.owner,
            h.ready.projection_revision,
            ClientIntentId::parse("intent-prepared-close-turn").unwrap(),
            "must-not-write",
            h.now + 3,
        );
        let reply = h.step(cmd, "prepared close command").await;
        assert!(matches!(reply, Ok(WorkerReply::Prepared(_))));
        assert!(matches!(h.state, FirstTurnWorkerState::Prepared { .. }));
        load_chat_page(
            &h.database.connection(),
            h.project_id.clone(),
            h.chat_id.clone(),
            None,
        )
        .unwrap()
        .projection_revision
    } else {
        h.ready.projection_revision
    };

    let early_stdout_frame: Option<(&[u8], bool)> = match case {
        CloseBeforeWriteCase::PreparedEarlyStdout => Some((
            br#"{"method":"mcpServer/startupStatus/updated","params":{"name":"sage-browser","threadId":"external-idle","status":"starting","error":null,"failureReason":null}}"#,
            true,
        )),
        CloseBeforeWriteCase::PreparedEarlyFailedStdout => Some((
            br#"{"method":"mcpServer/startupStatus/updated","params":{"name":"sage-browser","threadId":"external-idle","status":"failed","error":"browser helper unavailable","failureReason":null}}"#,
            true,
        )),
        CloseBeforeWriteCase::PreparedUnexpectedStdout => Some((
            br#"{"method":"turn/started","params":{"threadId":"external-idle","turn":{"id":"unexpected","status":"inProgress"}}}"#,
            false,
        )),
        _ => None,
    };
    if let Some((frame, expect_active)) = early_stdout_frame {
        let mut chunk = frame.to_vec();
        chunk.push(b'\n');
        h.mailbox.try_push_chunk(chunk).unwrap();
        let shutdown = expect_active.then(|| {
            let mailbox = Arc::clone(&h.mailbox);
            let owner = h.owner.clone();
            let turn_id = h.prepared_turn_id();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(10));
                let dispatch = mailbox
                    .submit_worker(WorkerCommand::DispatchPrompt { owner, turn_id })
                    .unwrap();
                assert!(matches!(
                    dispatch.recv_timeout(tree_termination_deadline()),
                    Ok(Ok(WorkerReply::Write(LiveWrite::Complete)))
                ));
                mailbox.submit_worker(WorkerCommand::Shutdown).unwrap()
            })
        });
        let state = std::mem::replace(&mut h.state, FirstTurnWorkerState::Closed);
        let (next, reason) = tokio::time::timeout(
            Duration::from_millis(200),
            super::super::live_runner::drive_for_test(state, h.ctx()),
        )
        .await
        .expect("prepared runner handles early status before shutdown");
        h.state = next;
        if let Some(shutdown) = shutdown {
            drop(shutdown.join().unwrap());
            assert_eq!(reason, TreeExit::ParentShutdown);
            assert!(matches!(h.state, FirstTurnWorkerState::Active(_)));
        } else {
            assert_eq!(reason, TreeExit::ProtocolFailure);
            assert!(matches!(h.state, FirstTurnWorkerState::Prepared { .. }));
        }
        return;
    }

    if case == CloseBeforeWriteCase::PreparedReaderEofDispatch {
        let turn_id = h.prepared_turn_id();
        let rx = h
            .mailbox
            .submit_worker(WorkerCommand::DispatchPrompt {
                owner: h.owner.clone(),
                turn_id,
            })
            .unwrap();
        let Some(ControlMessage::Worker(cmd)) = h
            .mailbox
            .wait_next_until(None, h.ctx().clock.as_ref())
            .unwrap()
        else {
            panic!("worker command")
        };
        signal_eof_and_expect(&h.mailbox, h.ctx().clock.as_ref());
        let state = std::mem::replace(&mut h.state, FirstTurnWorkerState::Closed);
        h.state = state.handle(h.ctx(), cmd).await;
        assert!(matches!(
            rx.recv_timeout(tree_termination_deadline()),
            Ok(Err(HostError::RecoveryRequired))
        ));
        assert!(matches!(h.state, FirstTurnWorkerState::Prepared { .. }));
        assert_eq!(
            query_turn_state(&h.database, h.started.session_id.as_str()),
            ("queued".to_owned(), "notWritten".to_owned())
        );
        return;
    }

    if case.dispatches_prompt() {
        if let Some(applied) = case.begin_send_injection() {
            *h.begin_send_injection.lock().unwrap() = Some(applied);
        }
        let turn_id = h.prepared_turn_id();
        let reply = h
            .step(
                WorkerCommand::DispatchPrompt {
                    owner: h.owner.clone(),
                    turn_id,
                },
                "commit-unknown dispatch command",
            )
            .await;
        if case.begin_send_injection().is_some() {
            assert!(matches!(reply, Err(HostError::RecoveryRequired)));
            assert!(matches!(
                &h.state,
                FirstTurnWorkerState::Active(active) if active.durable_mutation_unknown()
            ));
        } else {
            assert!(matches!(reply, Ok(WorkerReply::Write(_))));
            assert!(matches!(&h.state, FirstTurnWorkerState::Active(_)));
        }
    }

    if case == CloseBeforeWriteCase::EarlyStdoutBeforeObservation {
        let state = std::mem::replace(&mut h.state, FirstTurnWorkerState::Closed);
        write_observation_tests::early_stdout_before_observation(
            state,
            h.context.as_mut().unwrap(),
            &h.database,
        )
        .await;
        return;
    }

    match case {
        CloseBeforeWriteCase::ActiveProcessExitDeadline
        | CloseBeforeWriteCase::ActiveReadyForWriteProcessExitDeadline => {
            if case == CloseBeforeWriteCase::ActiveReadyForWriteProcessExitDeadline {
                let turn_id = h.active_turn_id();
                let reply = h
                    .step(
                        WorkerCommand::ObserveSend {
                            owner: h.owner.clone(),
                            turn_id,
                            observation: SendObservation::ZeroBytes,
                        },
                        "zero-byte observation",
                    )
                    .await;
                assert!(matches!(reply, Ok(WorkerReply::Unit)));
                assert!(matches!(
                    &h.state,
                    FirstTurnWorkerState::Active(a) if a.ready_for_write() && !a.stdout_allowed()
                ));
            } else {
                assert!(matches!(
                    &h.state,
                    FirstTurnWorkerState::Active(a) if !a.ready_for_write() && !a.stdout_allowed()
                ));
            }
            h.mailbox
                .signal_process_exit(TreeExit::Exited { code: Some(17) })
                .unwrap();
            let FirstTurnWorkerState::Active(active) = &mut h.state else {
                panic!("active state")
            };
            active
                .turn
                .driver
                .run_next(h.mailbox.as_ref())
                .await
                .unwrap();
            let deadline = active
                .turn
                .driver
                .pending_exit_deadline_millis()
                .expect("pending exit deadline");
            h.deadline_clock.set(deadline);
            let state = std::mem::replace(&mut h.state, FirstTurnWorkerState::Closed);
            let (next, reason) = tokio::time::timeout(
                Duration::from_millis(50),
                super::super::live_runner::drive_for_test(state, h.ctx()),
            )
            .await
            .expect("runner exits at the process-exit deadline");
            h.state = next;
            assert_eq!(reason, TreeExit::Exited { code: Some(17) });
            return;
        }
        CloseBeforeWriteCase::ActiveReaderEofThenProcessExitDeadline => {
            assert!(matches!(
                &h.state,
                FirstTurnWorkerState::Active(a) if !a.ready_for_write() && !a.stdout_allowed()
            ));
            h.drive_eof_deadline(
                true,
                "runner exits after the queued process exit is reconciled",
            )
            .await;
            let FirstTurnWorkerState::Active(active) = &h.state else {
                panic!("active state")
            };
            assert_eq!(
                active.turn.driver.terminal_outcome().unwrap().reason,
                TurnTerminalReason::HarnessExited
            );
            assert_eq!(
                query_terminal_reason(&h.database, h.started.session_id.as_str()),
                (
                    "harnessExited".to_owned(),
                    Some("harness process exited with code 17: usage limit reached".to_owned()),
                )
            );
            return;
        }
        CloseBeforeWriteCase::ReusableReaderEofThenProcessExitDeadline
        | CloseBeforeWriteCase::ReusableReaderEofDeadline
        | CloseBeforeWriteCase::ReusablePendingConfigReaderEofDeadline
        | CloseBeforeWriteCase::ReusableDeclinedHarnessStarts => {
            h.advance_active_to_reusable().await;
            if case == CloseBeforeWriteCase::ReusableDeclinedHarnessStarts {
                let before = h.cancel_count.load(Ordering::SeqCst);
                h.mailbox
                    .try_push_chunk(
                        b"{\"method\":\"harness/started\"}\n{\"method\":\"harness/started\"}\n"
                            .to_vec(),
                    )
                    .unwrap();
                let shutdown = std::thread::spawn({
                    let mailbox = Arc::clone(&h.mailbox);
                    let cancel_count = Arc::clone(&h.cancel_count);
                    move || {
                        let deadline = Instant::now() + tree_termination_deadline();
                        while cancel_count.load(Ordering::SeqCst) < before + 2
                            && Instant::now() < deadline
                        {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        mailbox.submit_worker(WorkerCommand::Shutdown).unwrap()
                    }
                });
                let state = std::mem::replace(&mut h.state, FirstTurnWorkerState::Closed);
                let (next, reason) = tokio::time::timeout(
                    tree_termination_deadline() * 2,
                    super::super::live_runner::drive_for_test(state, h.ctx()),
                )
                .await
                .expect("the runner shuts down once asked");
                h.state = next;
                drop(shutdown.join().unwrap());
                assert_eq!(
                    h.cancel_count.load(Ordering::SeqCst),
                    before + 2,
                    "both buffered starts are declined without further input"
                );
                assert_eq!(reason, TreeExit::Cancelled);
                assert!(matches!(h.state, FirstTurnWorkerState::Reusable(_)));
                return;
            }
            if case == CloseBeforeWriteCase::ReusablePendingConfigReaderEofDeadline {
                h.run_pending_config_eof_deadline();
                return;
            }
            h.drive_eof_deadline(
                case == CloseBeforeWriteCase::ReusableReaderEofThenProcessExitDeadline,
                "reusable runner reaches the reader EOF deadline",
            )
            .await;
            assert!(matches!(h.state, FirstTurnWorkerState::Reusable(_)));
            return;
        }
        CloseBeforeWriteCase::FinalStdoutAppliedUnknown
        | CloseBeforeWriteCase::FinalStdoutNotAppliedUnknown => {
            let applied = case == CloseBeforeWriteCase::FinalStdoutAppliedUnknown;
            let turn_id = h.active_turn_id();
            let reply = h
                .step(
                    WorkerCommand::ObserveSend {
                        owner: h.owner.clone(),
                        turn_id,
                        observation: SendObservation::CompleteBytes,
                    },
                    "observe send command",
                )
                .await;
            assert!(matches!(reply, Ok(WorkerReply::Unit)));
            assert!(matches!(
                &h.state,
                FirstTurnWorkerState::Active(a) if a.stdout_allowed()
            ));
            *h.inbound_injection.lock().unwrap() = Some(applied);
            h.mailbox
                .signal_process_exit(TreeExit::Exited { code: Some(17) })
                .unwrap();
            let FirstTurnWorkerState::Active(active) = &mut h.state else {
                panic!("active state")
            };
            active
                .turn
                .driver
                .run_next(h.mailbox.as_ref())
                .await
                .unwrap();
            assert!(active.turn.driver.teardown_cause().is_none());
            h.mailbox.try_push_chunk(b"{}\n".to_vec()).unwrap();
            let state = std::mem::replace(&mut h.state, FirstTurnWorkerState::Closed);
            let (next, reason) = super::super::live_runner::drive_for_test(state, h.ctx()).await;
            h.state = next;
            assert_eq!(reason, TreeExit::Exited { code: Some(17) });
            assert!(h.inbound_injection.lock().unwrap().is_none());
            let FirstTurnWorkerState::Active(active) = &h.state else {
                panic!("active state")
            };
            assert_eq!(
                active.turn.driver.terminal_outcome().unwrap().reason,
                TurnTerminalReason::HarnessExited
            );
            assert!(!active.durable_mutation_unknown());
            assert_eq!(h.active_turn_lookups.load(Ordering::SeqCst), 1);
            let expected = if applied {
                ("completed".to_owned(), "correlated".to_owned())
            } else {
                ("deliveryUnknown".to_owned(), "completeBytes".to_owned())
            };
            let sid = h.started.session_id.as_str();
            assert_eq!(query_turn_state(&h.database, sid), expected);
            if !applied {
                assert_eq!(
                    query_terminal_reason(&h.database, sid),
                    (
                        "harnessExited".to_owned(),
                        Some("harness process exited with code 17".to_owned()),
                    )
                );
                let page = load_chat_page(
                    &h.database.connection(),
                    h.project_id.clone(),
                    h.chat_id.clone(),
                    None,
                )
                .unwrap();
                assert_eq!(
                    page.turns.as_slice()[0].terminal_reason,
                    Some(TurnTerminalReasonProjection {
                        kind: TurnTerminalReason::HarnessExited,
                        message: Some("harness process exited with code 17".to_owned()),
                        remediation: None,
                        resets_at_ms: None,
                    })
                );
            }
            assert_eq!(h.cancel_count.load(Ordering::SeqCst), 0);
            return;
        }
        _ => {}
    }

    let close = build_close_cmd(&h.owner, expected_rev, "intent-idle-close", h.now + 4);
    if case == CloseBeforeWriteCase::Prepared {
        let mut foreign = close.clone();
        foreign.runtime_epoch = RuntimeEpoch::new(2).unwrap();
        let reply = h
            .step(WorkerCommand::BeginClose(foreign), "foreign prepared close")
            .await;
        assert!(matches!(reply, Err(HostError::Intent)));
        assert!(matches!(h.state, FirstTurnWorkerState::Prepared { .. }));
    }
    let state = std::mem::replace(&mut h.state, FirstTurnWorkerState::Closed);
    h.state = close_sequence(&h.mailbox, h.ctx(), state, close, &h.owner).await;
    assert_eq!(h.zero_checks.load(Ordering::SeqCst), 1);
    assert_eq!(h.cancel_count.load(Ordering::SeqCst), 0);
    assert!(h.scheduler.active().is_none());
    let sid = h.started.session_id.as_str();
    let session: (String, String) = h
        .database
        .connection()
        .query_row(
            "SELECT state,residency FROM agent_sessions WHERE id=?1",
            [sid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(session, ("closed".to_owned(), "cold".to_owned()));
    let epoch_state: (String, Option<String>) = h
        .database
        .connection()
        .query_row(
            "SELECT state,exit_kind FROM session_runtime_epochs WHERE session_id=?1 AND runtime_epoch=?2",
            rusqlite::params![sid, h.epoch.get() as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        epoch_state,
        ("exited".to_owned(), Some("userClose".to_owned()))
    );
    let turns: i64 = h
        .database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM turns WHERE session_id=?1",
            [sid],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(turns, i64::from(case.prepares_turn()));
    assert_eq!(count_facts(&h.database, sid, "sessionCloseIntent"), 1);
    assert_eq!(count_facts(&h.database, sid, "closeFinalized"), 1);
    assert_eq!(count_facts(&h.database, sid, "turnCancelIntent"), 0);
    if case.prepares_turn() {
        let expected = if case == CloseBeforeWriteCase::BeginSendAppliedUnknown {
            ("deliveryUnknown".to_owned(), "possibleBytes".to_owned())
        } else {
            ("cancelled".to_owned(), "notWritten".to_owned())
        };
        assert_eq!(query_turn_state(&h.database, sid), expected);
    }
    assert_eq!(
        count_facts(&h.database, sid, "sendStarted"),
        i64::from(case == CloseBeforeWriteCase::BeginSendAppliedUnknown)
    );
}
