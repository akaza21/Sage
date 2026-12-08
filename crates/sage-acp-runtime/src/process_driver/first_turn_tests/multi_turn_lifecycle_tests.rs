use super::*;

#[test]
fn first_turn_retry_cancel_and_close_recovery_keep_one_exact_identity() {
    let whole_test_deadline = Instant::now() + Duration::from_secs(60);
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(
                remaining_before(whole_test_deadline),
                first_turn_retry_cancel_and_close_recovery_scenario(whole_test_deadline),
            )
            .await
            .expect("recovery scenario exceeded its whole-test deadline");
        });
}

async fn first_turn_retry_cancel_and_close_recovery_scenario(whole_test_deadline: Instant) {
    let fixture = prepare_first_turn_fixture().await;
    let zero_checks = Arc::new(AtomicUsize::new(0));
    let cancel_count = Arc::new(AtomicUsize::new(0));
    let (live, completed) = fixture.into_completed(
        first_turn_adapter(Arc::clone(&cancel_count), None, None),
        Transport(Mutex::new(VecDeque::from([
            FrameWriteOutcome::ZeroByteFailure,
            FrameWriteOutcome::Complete,
            FrameWriteOutcome::DeliveryUnknown { bytes_written: 1 },
        ]))),
        NoChildProcessControl {
            zero_checks: Arc::clone(&zero_checks),
            harness_error: None,
        },
    );
    let database_ownership = live.database.connection_ownership_probe();
    let (mailbox, context) = live.idle_worker_context();
    let caller_mailbox = Arc::clone(&mailbox);
    let caller_owner = live.owner.clone();
    let ready_rev = live.ready_projection_revision;
    let now = live.now_millis;
    let (caller_finished, caller_completion) = mpsc::sync_channel(1);
    let caller = std::thread::Builder::new()
        .name("first-turn-recovery-caller".into())
        .spawn(move || {
            let mut port = ProcessLivePort::new_with_timeout(
                caller_owner.clone(),
                caller_mailbox,
                Arc::new(|_| {}),
                1_000,
            );
            let turn_id = port
                .prepare_prompt(&HostPromptIntent {
                    command: PrepareTurnCommand {
                        project_id: caller_owner.project_id.clone(),
                        project_generation: ProjectGeneration::ZERO,
                        chat_id: caller_owner.chat_id.clone(),
                        session_id: caller_owner.session_id.clone(),
                        runtime_epoch: caller_owner.runtime_epoch,
                        expected_projection_revision: ready_rev,
                        client_intent_id: ClientIntentId::parse("intent-turn").unwrap(),
                        prompt: Prompt::new("prompt", "hello").unwrap(),
                        now_millis: now + 3,
                    },
                    access_mode: SessionAccessMode::ReadOnly,
                })
                .unwrap();
            assert_eq!(
                port.dispatch_prompt(&caller_owner, &turn_id),
                Err(HostError::RecoveryRequired)
            );
            let first = port.dispatch_prompt(&caller_owner, &turn_id).unwrap();
            port.observe_send(&caller_owner, &turn_id, SendObservation::ZeroBytes)
                .unwrap();
            let retry = port.dispatch_prompt(&caller_owner, &turn_id).unwrap();
            assert_eq!(
                port.observe_send(&caller_owner, &turn_id, SendObservation::CompleteBytes),
                Err(HostError::RecoveryRequired)
            );
            port.observe_send(&caller_owner, &turn_id, SendObservation::CompleteBytes)
                .unwrap();
            let cancel = HostCancelIntent {
                owner: caller_owner.clone(),
                turn_id: turn_id.clone(),
                client_intent_id: ClientIntentId::parse("intent-cancel-turn").unwrap(),
                now_millis: now + 4,
            };
            assert_eq!(port.begin_cancel(&cancel), Err(HostError::RecoveryRequired));
            port.begin_cancel(&cancel).unwrap();
            assert_eq!(
                port.dispatch_cancel(&cancel),
                Err(HostError::RecoveryRequired)
            );
            let close = build_close_cmd(
                &caller_owner,
                ProjectionRevision::new(9).unwrap(),
                "intent-close-turn",
                now + 5,
            );
            assert_eq!(port.begin_close(&close), Err(HostError::RecoveryRequired));
            port.begin_close(&close).unwrap();
            assert_eq!(
                port.wait_zero(&caller_owner),
                Err(HostError::RecoveryRequired)
            );
            let proof = port.wait_zero(&caller_owner).unwrap();
            let (error, proof) = port
                .finalize_close(&close, proof)
                .expect_err("the injected projection conflict requires recovery");
            assert_eq!(error, HostError::RecoveryRequired);
            port.finalize_close(&close, proof).unwrap();
            drop(port);
            caller_finished.send(()).unwrap();
            (turn_id, first, retry)
        })
        .expect("spawn recovery caller");

    let next_cmd = || {
        let msg = mailbox
            .wait_next_until(
                Some(mailbox_deadline_before(
                    context.clock.as_ref(),
                    whole_test_deadline,
                )),
                context.clock.as_ref(),
            )
            .unwrap()
            .expect("worker command before recovery-test deadline");
        let ControlMessage::Worker(cmd) = msg else {
            panic!("worker command")
        };
        cmd
    };
    let mut state = FirstTurnWorkerState::Idle(Box::new(completed))
        .handle(&context, next_cmd())
        .await;
    let FirstTurnWorkerState::Prepared { turn, .. } = &state else {
        panic!("prepared worker state")
    };
    assert_eq!(turn.active_turn.external_turn_id, None);
    assert_eq!(
        turn.active_turn.client_message_id.as_str(),
        turn.dispatch.turn_id().as_str()
    );
    assert_eq!(turn.parts.owner, live.owner);

    for idx in 0..15 {
        let cmd = next_cmd();
        let inject = matches!(idx, 0 | 4 | 6 | 9 | 11 | 13);
        if inject {
            while live.publisher.take().is_some() {}
            live.publisher
                .publish_committed(sage_acp_core::ProjectionChangedV1 {
                    project_id: live.project_id.clone(),
                    chat_id: SageChatId::parse("chat-foreign").unwrap(),
                    session_id: live.started.session_id.clone(),
                    projection_revision: ProjectionRevision::new(1).unwrap(),
                    child_projection_epoch: 0,
                })
                .unwrap();
        }
        state = state.handle(&context, cmd).await;
        if inject {
            assert!(matches!(state, FirstTurnWorkerState::Recovery(_)));
            assert!(live.publisher.take().is_some());
        }
    }
    caller_completion
        .recv_timeout(remaining_before(whole_test_deadline))
        .expect("recovery caller exceeded the whole-test deadline");
    let (turn_id, first, retry) = caller.join().expect("recovery caller thread joined");
    assert!(matches!(state, FirstTurnWorkerState::Closed));
    assert_eq!((first, retry), (LiveWrite::ZeroBytes, LiveWrite::Complete));
    assert_eq!(cancel_count.load(Ordering::SeqCst), 1);
    assert_eq!(zero_checks.load(Ordering::SeqCst), 1);
    assert!(live.scheduler.active().is_none());
    let durable: (String, String, Option<i64>) = live
        .database
        .connection()
        .query_row(
            "SELECT state,delivery_state,terminal_at FROM turns WHERE id=?1",
            [turn_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (durable.0.as_str(), durable.1.as_str()),
        ("deliveryUnknown", "completeBytes")
    );
    assert!(durable.2.is_some());
    let session_state: String = live
        .database
        .connection()
        .query_row(
            "SELECT state FROM agent_sessions WHERE id=?1",
            [live.started.session_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(session_state, "closed");
    let sid = live.started.session_id.as_str();
    assert_eq!(count_facts(&live.database, sid, "turnCancelIntent"), 1);
    assert_eq!(count_facts(&live.database, sid, "sendStarted"), 2);
    assert_eq!(count_facts(&live.database, sid, "sendCompleteBytes"), 1);
    assert_eq!(count_facts(&live.database, sid, "sessionCloseIntent"), 1);

    drop(state);
    drop(context);
    drop(live.sessions);
    drop(live.scheduler);
    drop(live.journal);
    live.journal_task.finish_before(whole_test_deadline);
    assert_eq!(database_ownership.strong_count(), 1);
    drop(live.database);
    assert_eq!(database_ownership.strong_count(), 0);
    assert!(database_ownership.upgrade().is_none());
    drop(live.root);
}

#[test]
fn live_worker_refuses_repository_busy_then_reuses_the_same_session_and_closes() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = TempRoot::new("sage-two-turns");
        fs::create_dir_all(root.path()).unwrap();
        let seeded = seed_activated_session(
            root.path(),
            "chat-two-turns",
            "Two Turns",
            "two-turns-journal",
            "binding-two",
            "55",
            "66",
            "intent-two-start",
            "intent-two-activate",
            "external-two",
            |db| DatabaseAcpStore::new(db.clone()),
        )
        .await;
        let prompt_ids = Arc::new(Mutex::new(Vec::new()));
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let zero_checks = Arc::new(AtomicUsize::new(0));
        let completed = CompletedActivationDriverParts {
            parts: IdleActivationParts::new(
                sequenced_adapter(
                    [0x55; 32],
                    seeded.epoch,
                    seeded.started.session_id.clone(),
                    seeded.external_session.clone(),
                    Arc::clone(&prompt_ids),
                    Arc::clone(&cancel_count),
                    Arc::new(Mutex::new(VecDeque::from([
                        TurnState::Completed,
                        TurnState::Cancelled,
                    ]))),
                ),
                seeded.activation_journal,
                Mapper,
                ActivatedSession::for_test(
                    seeded.owner.clone(),
                    [0x55; 32],
                    seeded.external_session,
                    capabilities(),
                ),
            ),
            idle_decoder: sage_acp_core::IncrementalFrameDecoder::new(),
            transport: Transport(Mutex::new(VecDeque::from([
                FrameWriteOutcome::Complete,
                FrameWriteOutcome::Complete,
            ]))),
            control: NoChildProcessControl {
                zero_checks: Arc::clone(&zero_checks),
                harness_error: None,
            },
            owner: seeded.owner.clone(),
            clock: Arc::new(SystemDriverClock),
        };
        let authority_state = Arc::new(Mutex::new(idle_intent_snapshot(
            &seeded.owner,
            seeded.ready_projection_revision,
        )));
        let authority = Arc::new(MutableAuthority(Arc::clone(&authority_state)));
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
            clock: Arc::new(SystemDriverClock),
            mailbox: Arc::clone(&mailbox),
            session_recovery: None,
            zero_sequence: std::sync::atomic::AtomicU64::new(0),
        };
        let owner = seeded.owner.clone();
        let now = seeded.now_millis;
        let mut state = FirstTurnWorkerState::Idle(Box::new(completed));

        let prepare = |intent: &str, expected: ProjectionRevision, at: i64| {
            build_prepare_prompt_cmd(
                &owner,
                expected,
                ClientIntentId::parse(intent).unwrap(),
                &format!("prompt-{intent}"),
                at,
            )
        };
        let (next, reply) = submit_worker_step_with(
            &mailbox,
            &context,
            state,
            prepare("intent-turn-one", seeded.ready_projection_revision, now + 3),
            "turn 1 prepare",
        )
        .await;
        state = next;
        let Ok(WorkerReply::Prepared(turn_one)) = reply else {
            panic!("first prepared reply");
        };
        assert!(matches!(state, FirstTurnWorkerState::Prepared { .. }));
        let (next, reply) = submit_worker_step_with(
            &mailbox,
            &context,
            state,
            WorkerCommand::DispatchPrompt {
                owner: owner.clone(),
                turn_id: turn_one.clone(),
            },
            "turn 1 dispatch",
        )
        .await;
        state = next;
        assert!(matches!(reply, Ok(WorkerReply::Write(LiveWrite::Complete))));
        let (next, reply) = submit_worker_step_with(
            &mailbox,
            &context,
            state,
            WorkerCommand::ObserveSend {
                owner: owner.clone(),
                turn_id: turn_one.clone(),
                observation: SendObservation::CompleteBytes,
            },
            "turn 1 observe",
        )
        .await;
        state = next;
        assert!(matches!(reply, Ok(WorkerReply::Unit)));
        let (next, cursor_one) = drive_active_to_terminal(&mailbox, state).await;
        state = next;
        assert_eq!(cursor_one.turn_id(), &turn_one);
        assert_eq!(cursor_one.state(), TurnState::Completed);
        assert_eq!(cursor_one.delivery_state(), DeliveryState::Correlated);
        authority_state.lock().unwrap().projection_revision = cursor_one.projection_revision();

        let first_cancel = HostCancelIntent {
            owner: owner.clone(),
            turn_id: turn_one.clone(),
            client_intent_id: ClientIntentId::parse("intent-terminal-first-cancel").unwrap(),
            now_millis: now + 4,
        };
        for cmd in [
            WorkerCommand::BeginCancel(first_cancel.clone()),
            WorkerCommand::DispatchCancel(first_cancel),
        ] {
            let (next, reply) =
                submit_worker_step_with(&mailbox, &context, state, cmd, "terminal cancel").await;
            state = next;
            assert!(matches!(reply, Ok(WorkerReply::Unit)));
        }
        assert_eq!(cancel_count.load(Ordering::SeqCst), 0);

        let term_rx = mailbox
            .submit_worker(WorkerCommand::AcceptTerminal {
                owner: owner.clone(),
                cursor: cursor_one.clone(),
            })
            .unwrap();
        let shut_rx = mailbox.submit_worker(WorkerCommand::Shutdown).unwrap();
        for expected in [&term_rx, &shut_rx] {
            let Some(ControlMessage::Worker(env)) = mailbox
                .wait_next_until(None, context.clock.as_ref())
                .unwrap()
            else {
                panic!("worker envelope");
            };
            state = state.handle(&context, env).await;
            assert!(matches!(
                expected.recv().unwrap(),
                Err(HostError::RecoveryRequired)
            ));
            assert!(matches!(state, FirstTurnWorkerState::Recovery(_)));
        }
        let (next, reply) = submit_worker_step_with(
            &mailbox,
            &context,
            state,
            WorkerCommand::AcceptTerminal {
                owner: owner.clone(),
                cursor: cursor_one.clone(),
            },
            "accept terminal 1",
        )
        .await;
        state = next;
        assert!(matches!(reply, Ok(WorkerReply::Unit)));
        assert!(matches!(state, FirstTurnWorkerState::Reusable(_)));

        let workspace =
            sage_workspace::Workspace::open(seeded.project_id.as_str(), "root", root.path())
                .unwrap();
        state = crate::repository_mutation_guard::with_idle_repository(
            &seeded.database,
            &workspace,
            crate::repository_mutation_guard::RepositoryOperation::SWITCH_BRANCHES,
            || async {
                let (next, reply) = submit_worker_step_with(
                    &mailbox,
                    &context,
                    state,
                    prepare("intent-busy", cursor_one.projection_revision(), now + 4),
                    "busy prepare",
                )
                .await;
                assert!(matches!(
                    reply,
                    Err(HostError::RepositoryBusy(
                        sage_acp_store::RepositoryPause::ChangingFiles
                    ))
                ));
                assert!(matches!(next, FirstTurnWorkerState::Reusable(_)));
                let turns: i64 = seeded
                    .database
                    .connection()
                    .query_row("SELECT count(*) FROM turns", [], |row| row.get(0))
                    .unwrap();
                assert_eq!(turns, 1, "the refused prompt never opens a turn");
                Ok(next)
            },
        )
        .await
        .unwrap();

        let (next, reply) = submit_worker_step_with(
            &mailbox,
            &context,
            state,
            prepare("intent-turn-two", cursor_one.projection_revision(), now + 4),
            "turn 2 prepare",
        )
        .await;
        state = next;
        let Ok(WorkerReply::Prepared(turn_two)) = reply else {
            panic!("second prepared reply");
        };
        assert_ne!(turn_one, turn_two);
        let (next, reply) = submit_worker_step_with(
            &mailbox,
            &context,
            state,
            WorkerCommand::DispatchPrompt {
                owner: owner.clone(),
                turn_id: turn_two.clone(),
            },
            "turn 2 dispatch",
        )
        .await;
        state = next;
        assert!(matches!(reply, Ok(WorkerReply::Write(LiveWrite::Complete))));
        let (next, reply) = submit_worker_step_with(
            &mailbox,
            &context,
            state,
            WorkerCommand::ObserveSend {
                owner: owner.clone(),
                turn_id: turn_two.clone(),
                observation: SendObservation::CompleteBytes,
            },
            "turn 2 observe",
        )
        .await;
        state = next;
        assert!(matches!(reply, Ok(WorkerReply::Unit)));
        let between_cancel = HostCancelIntent {
            owner: owner.clone(),
            turn_id: turn_two.clone(),
            client_intent_id: ClientIntentId::parse("intent-terminal-between-cancel").unwrap(),
            now_millis: now + 5,
        };
        let (next, reply) = submit_worker_step_with(
            &mailbox,
            &context,
            state,
            WorkerCommand::BeginCancel(between_cancel.clone()),
            "turn 2 begin cancel",
        )
        .await;
        state = next;
        assert!(matches!(reply, Ok(WorkerReply::Unit)));
        let (next, cursor_two) = drive_active_to_terminal(&mailbox, state).await;
        state = next;
        assert_eq!(cursor_two.turn_id(), &turn_two);
        assert_eq!(cursor_two.state(), TurnState::Cancelled);
        authority_state.lock().unwrap().projection_revision = cursor_two.projection_revision();
        for cmd in [
            WorkerCommand::DispatchCancel(between_cancel),
            WorkerCommand::AcceptTerminal {
                owner: owner.clone(),
                cursor: cursor_two.clone(),
            },
        ] {
            let (next, reply) =
                submit_worker_step_with(&mailbox, &context, state, cmd, "turn 2 settle").await;
            state = next;
            assert!(matches!(reply, Ok(WorkerReply::Unit)));
        }
        assert_eq!(cancel_count.load(Ordering::SeqCst), 0);
        assert!(matches!(state, FirstTurnWorkerState::Reusable(_)));

        let close = build_close_cmd(
            &owner,
            cursor_two.projection_revision(),
            "intent-two-close",
            now + 6,
        );
        let _closed = close_sequence(&mailbox, &context, state, close, &owner).await;

        assert_eq!(
            *prompt_ids.lock().unwrap(),
            [turn_one.as_str().to_owned(), turn_two.as_str().to_owned()]
        );
        assert_eq!(zero_checks.load(Ordering::SeqCst), 1);
        assert!(seeded.scheduler.active().is_none());
        {
            let conn = seeded.database.connection();
            let mut stmt = conn
                .prepare(
                    "SELECT id,state,delivery_state,terminal_at FROM turns
                     WHERE session_id=?1 ORDER BY ordinal LIMIT 3",
                )
                .unwrap();
            let rows = stmt
                .query_map([seeded.started.session_id.as_str()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                    ))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].0, turn_one.as_str());
            assert_eq!(rows[1].0, turn_two.as_str());
            assert_eq!(
                (rows[0].1.as_str(), rows[0].2.as_str()),
                ("completed", "correlated")
            );
            assert_eq!(
                (rows[1].1.as_str(), rows[1].2.as_str()),
                ("cancelled", "completeBytes")
            );
            assert!(rows[0].3.is_some() && rows[1].3.is_some());
        }
        let sid = seeded.started.session_id.as_str();
        assert_eq!(count_facts(&seeded.database, sid, "sessionCloseIntent"), 1);
        assert_eq!(count_facts(&seeded.database, sid, "turnCancelIntent"), 1);

        drop(seeded.scheduler);
        drop(seeded.journal);
        drop(seeded.database);
        seeded.journal_task.finish();
        drop(root);
    });
}
