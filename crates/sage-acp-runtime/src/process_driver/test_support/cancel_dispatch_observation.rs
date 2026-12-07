#[cfg(feature = "fixture")]
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[cfg(feature = "fixture")]
use sage_acp_core::{process::TreeExit, prompt::Prompt, transport::IncrementalFrameDecoder};
#[cfg(feature = "fixture")]
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{ClientIntentId, ProjectGeneration},
};
#[cfg(feature = "fixture")]
use sage_acp_store::store::{DatabaseAcpStore, PrepareTurnCommand, SendObservation};

#[cfg(any(test, feature = "fixture"))]
pub(crate) mod support;
#[cfg(feature = "fixture")]
use support::{
    Authority, CancelSnapshot, CancelTransport, Mapper, NoChildProcessControl, ThreadCleanup,
    cancel_adapter, cancel_snapshot, mailbox_deadline, seed_activated_session,
    wait_for_queued_control,
};

#[cfg(feature = "fixture")]
use super::super::{
    CompletedActivationDriverParts, ControlMessage, DriverClock, DriverMailbox, DriverStep,
    FirstTurnWorkerContext, FirstTurnWorkerState, MailboxError, ProcessLivePort, SystemDriverClock,
    WorkerCommand, worker_command::WorkerDeadlineAbort,
};
#[cfg(feature = "fixture")]
use crate::{
    ActivatedSession, BoundedThread, HostCancelIntent, HostError, HostPromptIntent,
    IdleActivationParts, LiveRuntimePort, LiveWrite, SendCoordinator,
};

#[cfg(feature = "fixture")]
pub struct CancelDispatchObservation {
    pub cancel_dispatch_ms_maximum: u64,
    pub control_capacity_borrowed: bool,
}

#[cfg(feature = "fixture")]
pub fn observe_process_live_port_cancel_at_capacity(
    root: &std::path::Path,
    messages: u64,
    bytes: u64,
    deadline_ms: u64,
) -> CancelDispatchObservation {
    let root = root.to_path_buf();
    let wait_budget = Duration::from_secs(10);
    tokio::runtime::Runtime::new().unwrap().block_on(async move {
        let seeded = seed_activated_session(
            &root,
            "chat-first-turn",
            "First Turn",
            "first-turn-journal",
            "binding-test",
            "11",
            "22",
            "intent-start",
            "intent-activate",
            "external-session",
            |db| DatabaseAcpStore::new(db.clone()),
        )
        .await;
        let database = seeded.database;
        let project_id = seeded.project_id;
        let chat_id = seeded.chat_id;
        let now_millis = seeded.now_millis;
        let publisher = seeded.publisher;
        let journal = seeded.journal;
        let journal_task = seeded.journal_task;
        let scheduler = seeded.scheduler;
        let started = seeded.started;
        let epoch = seeded.epoch;
        let capabilities = seeded.capabilities;
        let external_session = seeded.external_session;
        let activation_journal = seeded.activation_journal;
        let ready_projection_revision = seeded.ready_projection_revision;
        let owner = seeded.owner;
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let writes = Arc::new(AtomicUsize::new(0));
        let zero_checks = Arc::new(AtomicUsize::new(0));
        let completed = CompletedActivationDriverParts {
            parts: IdleActivationParts::new(
                cancel_adapter(Arc::clone(&cancel_count)),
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
            idle_decoder: IncrementalFrameDecoder::new(),
            transport: CancelTransport {
                writes: Arc::clone(&writes),
            },
            control: NoChildProcessControl {
                zero_checks: Arc::clone(&zero_checks),
            },
            owner: owner.clone(),
            clock: Arc::new(SystemDriverClock) as Arc<dyn DriverClock>,
        };
        let authority = Arc::new(Authority(sage_acp_core::test_support::idle_intent_snapshot(
            &owner,
            ready_projection_revision,
        )));
        let mailbox = Arc::new(DriverMailbox::new().unwrap());
        let context = FirstTurnWorkerContext {
            owner: owner.clone(),
            coordinator: SendCoordinator::new(authority, journal.clone(), publisher.clone()),
            journal: journal.clone(),
            publisher,
            clock: Arc::new(SystemDriverClock) as Arc<dyn DriverClock>,
            mailbox: Arc::clone(&mailbox),
            session_recovery: None,
            zero_sequence: std::sync::atomic::AtomicU64::new(0),
        };
        let caller_mailbox = Arc::clone(&mailbox);
        let caller_owner = owner.clone();
        let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
        let (go_sender, go_receiver) = mpsc::sync_channel(1);
        let (caller_result_sender, caller_result_receiver) = mpsc::sync_channel(1);
        let caller = BoundedThread::spawn("saturated-cancel-caller", move || {
            let mut port = ProcessLivePort::new(
                caller_owner.clone(),
                caller_mailbox,
                Arc::new(|_| panic!("successful cancel dispatch must not abort the process")),
            );
            let turn_id = port
                .prepare_prompt(&HostPromptIntent {
                    command: PrepareTurnCommand {
                        project_id: caller_owner.project_id.clone(),
                        project_generation: ProjectGeneration::ZERO,
                        chat_id: caller_owner.chat_id.clone(),
                        session_id: caller_owner.session_id.clone(),
                        runtime_epoch: caller_owner.runtime_epoch,
                        expected_projection_revision: ready_projection_revision,
                        client_intent_id: ClientIntentId::parse("intent-saturated-turn").unwrap(),
                        prompt: Prompt::new("prompt", "saturated cancel").unwrap(),
                        now_millis: now_millis + 3,
                    },
                    access_mode: SessionAccessMode::ReadOnly,
                })
                .unwrap();
            assert_eq!(port.dispatch_prompt(&caller_owner, &turn_id), Ok(LiveWrite::Complete));
            port.observe_send(&caller_owner, &turn_id, SendObservation::CompleteBytes)
                .unwrap();
            let cancel = HostCancelIntent {
                owner: caller_owner,
                turn_id: turn_id.clone(),
                client_intent_id: ClientIntentId::parse("intent-saturated-cancel").unwrap(),
                now_millis: now_millis + 4,
            };
            port.begin_cancel(&cancel).unwrap();
            ready_sender.send((turn_id, cancel.clone())).unwrap();
            go_receiver
                .recv_timeout(Duration::from_millis(
                    sage_core::limits::LIMITS.deadlines_ms.explicit_close,
                ))
                .expect("cancel dispatch release before close deadline");
            let started = Instant::now();
            let result = port.dispatch_cancel(&cancel);
            caller_result_sender.send((result, started.elapsed())).unwrap();
        })
        .unwrap();
        let mut caller = ThreadCleanup {
            thread: Some(caller),
            release: Some(go_sender),
            mailbox: Arc::clone(&mailbox),
        };
        let mut state = FirstTurnWorkerState::Idle(Box::new(completed));
        for timeout_millis in [
            sage_core::limits::LIMITS.deadlines_ms.ordinary_rpc,
            sage_core::limits::LIMITS.deadlines_ms.ordinary_rpc,
            sage_core::limits::LIMITS.deadlines_ms.ordinary_rpc,
            sage_core::limits::LIMITS.deadlines_ms.explicit_close,
        ] {
            let next = mailbox
                .wait_next_until(
                    Some(mailbox_deadline(context.clock.as_ref(), timeout_millis)),
                    context.clock.as_ref(),
                )
                .unwrap()
                .expect("first-turn worker command");
            let ControlMessage::Worker(envelope) = next else {
                panic!("expected first-turn worker command")
            };
            state = state.handle(&context, envelope).await;
        }
        let (turn_id, cancel) = ready_receiver
            .recv_timeout(Duration::from_millis(
                sage_core::limits::LIMITS.deadlines_ms.explicit_close,
            ))
            .expect("cancel intent before close deadline");
        let durable_before = cancel_snapshot(&database, &turn_id);
        assert_eq!(
            durable_before,
            CancelSnapshot {
                state: "cancelling".into(),
                delivery_state: "completeBytes".into(),
                turn_revision: 3,
                session_projection_revision: 7,
                chat_projection_revision: 7,
                cancelling_facts: 1,
                cancel_intent_facts: 1,
            }
        );
        assert_eq!(messages, sage_core::limits::LIMITS.queues.driver_data_messages);
        assert_eq!(bytes, messages);
        for _ in 0..messages {
            mailbox.try_push_chunk(vec![b'x']).unwrap();
        }
        let saturated_before = matches!(mailbox.try_push_chunk(vec![b'x']), Err(MailboxError::Full));
        assert_eq!(mailbox.retained_usage().0, (messages as usize, bytes as usize));
        caller.release();
        wait_for_queued_control(mailbox.as_ref());

        let FirstTurnWorkerState::Active(mut active) = state else {
            panic!("cancel dispatch requires active first-turn state")
        };
        let step = active.turn.driver.run_next_step(mailbox.as_ref()).await.unwrap();
        let DriverStep::YieldWorker { envelope, .. } = step else {
            panic!("reserved cancel must yield the live worker")
        };
        assert!(matches!(&envelope.command, WorkerCommand::DispatchCancel(intent) if intent == &cancel));
        state = FirstTurnWorkerState::Active(active).handle(&context, envelope).await;
        let (dispatch, elapsed) = caller_result_receiver
            .recv_timeout(wait_budget)
            .expect("cancel dispatch returned");
        caller.wait();
        assert_eq!(dispatch, Ok(()));
        assert!(elapsed <= Duration::from_millis(deadline_ms));
        assert!(matches!(state, FirstTurnWorkerState::Active(_)));
        assert_eq!(cancel_count.load(Ordering::SeqCst), 1);
        assert_eq!(writes.load(Ordering::SeqCst), 2);
        assert_eq!(zero_checks.load(Ordering::SeqCst), 0);
        assert_eq!(mailbox.retained_usage(), ((256, 256), (0, 0)));
        let saturated_after = matches!(mailbox.try_push_chunk(vec![b'x']), Err(MailboxError::Full));
        assert_eq!(cancel_snapshot(&database, &turn_id), durable_before);

        let exits = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&exits);
        let timeout_mailbox = Arc::clone(&mailbox);
        let timeout_owner = owner.clone();
        let timeout_cancel = cancel.clone();
        let (timeout_result_sender, timeout_result_receiver) = mpsc::sync_channel(1);
        let timeout = BoundedThread::spawn("saturated-cancel-timeout", move || {
            let abort: Arc<dyn WorkerDeadlineAbort> = Arc::new(move |reason| {
                recorded.lock().unwrap().push(reason);
            });
            let mut port =
                ProcessLivePort::new_with_timeout(timeout_owner, timeout_mailbox, abort, 50);
            let started = Instant::now();
            timeout_result_sender
                .send((port.dispatch_cancel(&timeout_cancel), started.elapsed()))
                .unwrap();
        })
        .unwrap();
        let mut timeout = ThreadCleanup {
            thread: Some(timeout),
            release: None,
            mailbox: Arc::clone(&mailbox),
        };
        wait_for_queued_control(mailbox.as_ref());
        let queued = mailbox.submit_worker(WorkerCommand::Shutdown).unwrap();
        let (timeout_result, timeout_elapsed) = timeout_result_receiver
            .recv_timeout(wait_budget)
            .expect("timed-out cancel dispatch returned");
        timeout.wait();
        assert_eq!(timeout_result, Err(HostError::Deadline));
        assert!(timeout_elapsed < Duration::from_secs(1));
        assert!(matches!(
            queued.recv_timeout(Duration::from_secs(1)),
            Ok(Err(HostError::Closed))
        ));
        assert!(matches!(mailbox.try_push_chunk(vec![b'x']), Err(MailboxError::Closed)));
        assert_eq!(*exits.lock().unwrap(), [TreeExit::Deadline]);
        assert_eq!(cancel_snapshot(&database, &turn_id), durable_before);
        assert_eq!(writes.load(Ordering::SeqCst), 2);

        drop(state);
        drop(context);
        drop(scheduler);
        drop(journal);
        drop(database);
        journal_task.finish();
        drop(root);

        CancelDispatchObservation {
            cancel_dispatch_ms_maximum: deadline_ms,
            control_capacity_borrowed: !(saturated_before && saturated_after),
        }
    })
}
