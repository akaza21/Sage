use crate::process_driver::mailbox::ReceiveMode;
use std::{
    collections::VecDeque,
    future::Future,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicI64, Ordering},
    },
    thread,
};

use crate::{
    AdapterBatchJournal, AdapterPump, DurableAdapterEvent, JournalReceipt, NonfatalRefusal,
    ProjectionPublishError, ProjectionPublishStatus, ProjectionPublisher, PumpJournalError,
    SessionPumpIntent,
};
use sage_acp_core::{
    ActiveTurnIntent, AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterIdentity,
    AdapterRuntimeError, EgressToken, EgressTransport, FrameWriteOutcome, OutboundFrame,
    PumpIntent, TreeExit,
};
use sage_acp_protocol::{
    contract::{
        ProjectionRevision, RequiredText, RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId,
        SageProjectId, SageRootId, SageServerRequestId, SageTurnId,
    },
    intent::{
        CapabilitySnapshotV1, ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload,
        SafeResourceLocation, SafeResourceRef,
    },
    lifecycle::{
        DeliveryState, ItemLifecycle, ServerRequestState, TurnState, TurnTerminalOutcome,
        TurnTerminalReason,
    },
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};
use sage_acp_store::SendObservation;
use sage_core::limits::LIMITS;
use sage_process::error::LaunchError;

use super::DriverError::TeardownRequired;
use super::*;

const EXIT: TreeExit = TreeExit::Exited { code: Some(17) };
const CLEANUP_DEADLINE: i64 = 100 + LIMITS.deadlines_ms.tree_termination as i64;

#[derive(Default)]
struct SharedState {
    batches: VecDeque<AdapterBatch>,
    ingest_outcomes: VecDeque<Result<(), AdapterRuntimeError>>,
    command_error: Option<AdapterRuntimeError>,
    commit_error: Option<PumpJournalError>,
    permission_states: Vec<ServerRequestState>,
    durable: Vec<Vec<DurableAdapterEvent>>,
    rebound_turns: Vec<SageTurnId>,
    delivered: Option<AdapterBatch>,
    capabilities: Option<CapabilitySnapshotV1>,
    worker_mailbox: Option<Arc<DriverMailbox>>,
}

#[derive(Clone)]
struct Shared(Arc<Mutex<SharedState>>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, SharedState> {
        self.0.lock().expect("shared")
    }

    fn permission_request_id(&self) -> SageServerRequestId {
        let state = self.lock();
        let mut events = state.durable.iter().flatten();
        events
            .find_map(|event| match event {
                DurableAdapterEvent::PermissionRequest { intent, .. } => {
                    Some(intent.request_id.clone())
                }
                _ => None,
            })
            .expect("durable permission request")
    }
}

type FakeAdapter = sage_acp_core::test_support::ScriptedAdapter;

fn fake_adapter(shared: &Shared) -> FakeAdapter {
    let [capabilities, commands, ingest, delivered] = std::array::from_fn(|_| shared.clone());
    FakeAdapter::new()
        .with_capabilities_fn(move || capabilities.lock().capabilities.clone())
        .on_command(move |_, command| {
            if let Some(error) = commands.lock().command_error.take() {
                return Err(error);
            }
            let token = match command {
                AdapterCommand::ResolvePermission { request_id, .. } => {
                    EgressToken::permission_allow(
                        ExternalId::new("permissionRequest", request_id.as_str()).expect("request"),
                    )
                }
                AdapterCommand::Cancel => EgressToken::cancel_request(2),
                _ => EgressToken::request(1),
            };
            let frame = OutboundFrame::new(b"{}".to_vec()).expect("frame");
            Ok(AdapterEgress::new(frame, token))
        })
        .on_ingest(move |_, _| {
            let mut state = ingest.lock();
            state.ingest_outcomes.pop_front().unwrap_or(Ok(()))?;
            if let Some(mailbox) = state.worker_mailbox.take() {
                mailbox
                    .submit_worker(WorkerCommand::ObserveSend {
                        owner: owner(),
                        turn_id: turn("one"),
                        observation: SendObservation::CompleteBytes,
                    })
                    .map(drop)
                    .expect("worker command");
            }
            state
                .batches
                .pop_front()
                .ok_or(AdapterRuntimeError::Operation)
        })
        .on_answers_delivered(move |_| Ok(delivered.lock().delivered.take()))
}

struct FakeJournal {
    shared: Shared,
    next_revision: u64,
    turn_id: SageTurnId,
    turn_state: TurnState,
    turn_revision: u64,
}

impl AdapterBatchJournal for FakeJournal {
    fn commit(
        &mut self,
        events: Vec<DurableAdapterEvent>,
        _: usize,
    ) -> impl Future<Output = Result<JournalReceipt, PumpJournalError>> + Send {
        let result = if let Some(error) = self.shared.lock().commit_error.take() {
            Err(error)
        } else {
            self.next_revision += 1;
            for event in &events {
                if let DurableAdapterEvent::Turn { state, .. } = event
                    && *state != self.turn_state
                {
                    self.turn_state = *state;
                    self.turn_revision += 1;
                }
            }
            let turn_cursor = sage_acp_store::AdapterTurnCursor::test_only(
                self.turn_id.clone(),
                self.turn_state,
                DeliveryState::Correlated,
                sage_acp_protocol::contract::EntityRevision::new(self.turn_revision)
                    .expect("turn revision"),
                ProjectionRevision::new(self.next_revision).expect("projection revision"),
            );
            self.shared.lock().durable.push(events);
            let projection_revision =
                ProjectionRevision::new(self.next_revision).expect("revision");
            Ok(JournalReceipt::committed(projection_revision, turn_cursor))
        };
        std::future::ready(result)
    }

    fn try_rebind(mut self, intent: PumpIntent) -> Result<Self, (Self, PumpJournalError)> {
        self.shared
            .lock()
            .rebound_turns
            .push(intent.active_turn.turn_id.clone());
        self.turn_id = intent.active_turn.turn_id;
        self.turn_state = TurnState::Sending;
        self.turn_revision = 1;
        Ok(self)
    }

    fn transition_permission(
        &mut self,
        _: &sage_acp_protocol::permissions::PermissionIntent,
        state: ServerRequestState,
        _: i64,
    ) -> impl Future<Output = Result<ProjectionRevision, PumpJournalError>> + Send {
        self.next_revision += 1;
        self.shared.lock().permission_states.push(state);
        let revision = ProjectionRevision::new(self.next_revision).expect("revision");
        std::future::ready(Ok(revision))
    }
}

struct FakePublisher;

impl ProjectionPublisher for FakePublisher {
    fn publish_committed(
        &self,
        _: sage_acp_core::ProjectionChangedV1,
    ) -> Result<ProjectionPublishStatus, ProjectionPublishError> {
        Ok(ProjectionPublishStatus::Published)
    }
}

use sage_acp_core::test_support::UnsupportedResources as Mapper;

#[derive(Default)]
struct FakeTransport {
    outcomes: VecDeque<FrameWriteOutcome>,
    writes: usize,
    closes: usize,
}

impl EgressTransport for FakeTransport {
    fn write(&mut self, _: &OutboundFrame) -> FrameWriteOutcome {
        self.writes += 1;
        self.outcomes
            .pop_front()
            .unwrap_or(FrameWriteOutcome::Complete)
    }
}

impl StdinTransport for FakeTransport {
    fn close(&mut self) {
        self.closes += 1;
    }
}

#[derive(Default)]
struct ControlState {
    requested: Vec<TreeExit>,
    termination_error: bool,
    zero: bool,
}

#[derive(Clone)]
struct FakeControl(Arc<Mutex<ControlState>>);

impl ProcessTreeControl for FakeControl {
    type ZeroProof = ();

    fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        let mut state = self.0.lock().expect("control");
        state.requested.push(reason);
        if state.termination_error {
            return Err(LaunchError::Deadline);
        }
        Ok(())
    }

    fn observe_root_exit(&self) -> Result<TreeExit, LaunchError> {
        Err(LaunchError::Deadline)
    }

    fn wait_zero(&self) -> Result<(TreeExit, Self::ZeroProof), LaunchError> {
        if self.0.lock().expect("control").zero {
            Ok((TreeExit::ProtocolFailure, ()))
        } else {
            Err(LaunchError::Deadline)
        }
    }
}

struct FakeLease(RuntimeOwner);

impl TreeLeaseOwner for FakeLease {
    fn runtime_owner(&self) -> &RuntimeOwner {
        &self.0
    }
}

#[derive(Default)]
struct FakeClock(AtomicI64);

impl FakeClock {
    fn set(&self, value: i64) {
        self.0.store(value, Ordering::SeqCst);
    }
}

impl DriverClock for FakeClock {
    fn now_millis(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

type TestDriver = ProcessAdapterDriver<
    ProcessOf<FakeAdapter, Mapper, FakeTransport, FakeControl>,
    FakeJournal,
    FakeLease,
>;

async fn drive_to_teardown(driver: &mut TestDriver, mailbox: &DriverMailbox) -> DriverError {
    for _ in 0..8 {
        if let Err(error) = driver.run_next(mailbox).await {
            return error;
        }
    }
    panic!("the driver never latched teardown");
}

fn build_driver(
    batches: impl Into<VecDeque<AdapterBatch>>,
    outcomes: impl Into<VecDeque<FrameWriteOutcome>>,
) -> (TestDriver, Shared, Arc<FakeClock>, Arc<Mutex<ControlState>>) {
    let shared = Shared(Arc::new(Mutex::new(SharedState {
        batches: batches.into(),
        ..SharedState::default()
    })));
    let pump = AdapterPump::new(
        fake_adapter(&shared),
        FakeJournal {
            shared: shared.clone(),
            next_revision: 0,
            turn_id: turn("one"),
            turn_state: TurnState::Sending,
            turn_revision: 1,
        },
        Mapper,
        Arc::new(FakePublisher),
        session_intent().bind_turn(active_turn("one", "external-turn-one", "message-one")),
    )
    .expect("pump");
    let clock = Arc::new(FakeClock::default());
    clock.set(100);
    let control = Arc::new(Mutex::new(ControlState::default()));
    let owner = owner();
    let driver = TestDriver::new(
        pump,
        FakeTransport {
            outcomes: outcomes.into(),
            ..FakeTransport::default()
        },
        FakeControl(Arc::clone(&control)),
        FakeLease(owner.clone()),
        owner,
        clock.clone(),
    )
    .expect("driver");
    (driver, shared, clock, control)
}

fn mailbox(stdout: &[u8]) -> DriverMailbox {
    let mailbox = DriverMailbox::new().expect("mailbox");
    if !stdout.is_empty() {
        mailbox.try_push_chunk(stdout.to_vec()).expect("stdout");
    }
    mailbox
}

fn process_exits(mailbox: &DriverMailbox) {
    mailbox.signal_process_exit(EXIT).expect("exit");
}

fn reader_ends(mailbox: &DriverMailbox) {
    mailbox
        .signal_reader_terminal(ReaderTerminal::Eof)
        .expect("eof");
}

fn send_prompt(driver: &mut TestDriver, message: &str) -> Result<DriverProgress, DriverError> {
    driver.dispatch_prompt(
        sage_acp_core::Prompt::new("prompt", "hello").expect("prompt"),
        RequiredText::new("message", message).expect("message"),
    )
}

#[test]
fn fragmented_multi_frame_chunks_coalesce_and_flush_on_the_single_deadline_wake() {
    runtime().block_on(async {
        let (mut driver, shared, clock, _) = build_driver([text("one"), text("two")], []);
        let mailbox = mailbox(b"{");
        mailbox.try_push_chunk(b"}\n{}\n".to_vec()).expect("rest");

        for accepted in [0, 2] {
            let progress = driver.run_next(&mailbox).await.expect("chunk");
            assert_eq!(progress.accepted_frames, accepted);
        }
        assert!(shared.lock().durable.is_empty());
        clock.set(150);
        let progress = driver.run_next(&mailbox).await.expect("deadline flush");
        assert_eq!(progress.deferred_flushes, 1);
        assert_eq!(shared.lock().durable.len(), 1);
    });
}

#[test]
fn start_up_noise_read_together_with_a_message_does_not_hold_the_message_back() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver([text("one"), text("two")], []);
        let mailbox = mailbox(b"loading\nready\n{}\n");
        mailbox.try_push_chunk(b"{}\n".to_vec()).expect("next");

        for _ in 0..2 {
            driver.run_next(&mailbox).await.expect("chunk");
        }
        assert!(shared.lock().batches.is_empty());
    });
}

fn finished_edit(name: &str, wrote: bool) -> AdapterEvent {
    let resource = SafeResourceRef::new(SageRootId::parse("root").expect("root"), name);
    AdapterEvent::Item {
        id: identity_one(name),
        lifecycle: ItemLifecycle::Completed,
        tool_state: None,
        payload: NormalizedPayload::file_summary_only(
            FileChangeFacts {
                resource: SafeResourceLocation::Resource {
                    resource: resource.expect("resource"),
                },
                summary: SafeText::new("summary", name).expect("summary"),
                additions: None,
                deletions: None,
                operation: FileChangeOperation::Updated,
            },
            wrote,
        ),
    }
}

#[test]
fn an_edit_that_failed_or_came_from_a_command_is_not_recorded_as_the_agents_write() {
    runtime().block_on(async {
        let mut by_command = finished_edit("by-command.rs", true);
        if let AdapterEvent::Item { payload, .. } = &mut by_command {
            *payload = payload.clone().found_by_command(true);
        }
        let batch = owned(vec![
            finished_edit("failed.rs", false),
            finished_edit("written.rs", true),
            by_command,
        ]);
        let (mut driver, shared, clock, _) = build_driver([batch], []);
        let mut capabilities = sage_acp_core::test_support::default_capabilities();
        capabilities.rewind.effects.file_preview = true;
        shared.lock().capabilities = Some(capabilities);
        let mailbox = mailbox(b"{}\n");
        driver.run_next(&mailbox).await.expect("edits");
        clock.set(150);
        driver.run_next(&mailbox).await.expect("deadline flush");

        let shared = shared.lock();
        let written: Vec<_> = shared
            .durable
            .iter()
            .flatten()
            .filter_map(|event| match event {
                DurableAdapterEvent::AgentWrite { resource, .. } => {
                    Some(resource.relative_path.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(written, ["written.rs"]);
    });
}

#[test]
fn a_refused_change_or_sign_in_keeps_the_frames_around_it_and_the_session() {
    runtime().block_on(async {
        for (error, refusal) in [
            (
                AdapterRuntimeError::ConfigMutationRejected,
                NonfatalRefusal::ConfigMutation,
            ),
            (AdapterRuntimeError::SignInRequired, NonfatalRefusal::SignIn),
        ] {
            let (mut driver, shared, _, control) =
                build_driver(["after", "before", "behind", "later"].map(text), []);
            shared.lock().ingest_outcomes =
                [Err(error), Err(error), Ok(()), Ok(()), Err(error)].into();
            let mailbox = mailbox(b"{}\n{}\n{}\n");
            assert_eq!(
                driver.run_next(&mailbox).await,
                Err(DriverError::Refused(refusal))
            );
            assert_eq!(shared.lock().batches.len(), 3, "after {refusal:?}");
            mailbox
                .try_push_chunk(b"{}\n{}\n{}\n".to_vec())
                .expect("around");
            assert_eq!(
                driver.run_next(&mailbox).await,
                Err(DriverError::Refused(refusal))
            );
            assert_eq!(shared.lock().batches.len(), 1, "around {refusal:?}");
            mailbox.try_push_chunk(b"{}\n".to_vec()).expect("later");
            let progress = driver.run_next(&mailbox).await.expect("still usable");
            assert_eq!(progress.accepted_frames, 1, "{refusal:?}");
            assert_eq!(driver.teardown_cause(), None);
            assert!(control.lock().expect("control").requested.is_empty());
            assert_eq!(driver.transport.closes, 0);
        }
    });
}

#[test]
fn a_broken_frame_after_a_rejection_keeps_the_facts_before_it_and_ends_the_session() {
    runtime().block_on(async {
        for stdout in [&b"{}\n{}\n{]\n"[..], b"{}\n{}\n\0\n"] {
            let (mut driver, shared, _, control) = build_driver([text("before")], []);
            shared.lock().ingest_outcomes =
                [Err(AdapterRuntimeError::ConfigMutationRejected)].into();

            assert_eq!(
                driver.run_next(&mailbox(stdout)).await,
                Err(TeardownRequired(TeardownCause::ProtocolFailure))
            );
            assert_eq!(driver.transport.closes, 1);
            assert_eq!(control.lock().expect("control").requested.len(), 1);
            assert!(matches!(
                shared.lock().durable.as_slice(),
                [batch] if matches!(batch.as_slice(), [DurableAdapterEvent::Item { .. }])
            ));
        }
    });
}

#[test]
fn a_rejection_read_with_the_turns_end_and_the_harness_next_run_leaves_that_run_unread() {
    runtime().block_on(async {
        let started = AdapterIdentity {
            external_id: ExternalId::new("session", "external-session").expect("session"),
            turn_id: None,
            turn_client_message_id: None,
            ..identity_one("session")
        };
        let (mut driver, shared, _, control) = build_driver(
            [
                owned(vec![terminal(identity_one("end"), TurnState::Completed)]),
                owned(vec![AdapterEvent::TurnStarted { id: started }]),
            ],
            [],
        );
        shared.lock().ingest_outcomes = [Err(AdapterRuntimeError::ConfigMutationRejected)].into();
        let mailbox = mailbox(b"{}\n{}\n{}\n{}\n");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::Refused(NonfatalRefusal::ConfigMutation))
        );
        assert!(control.lock().expect("control").requested.is_empty());
        let Ok(completed) = driver.try_complete_turn(&mailbox) else {
            panic!("the turn ended");
        };
        assert!(completed.turn_started());
        assert!(shared.lock().batches.is_empty());
    });
}

#[test]
fn a_finished_turn_is_handed_over_while_the_harness_is_still_writing() {
    for (read, still_to_come) in [("{}\n{}\n", ""), ("{}\n{", "}\n")] {
        runtime().block_on(async {
            let end = owned(vec![terminal(identity_one("end"), TurnState::Completed)]);
            let (mut driver, shared, _, _) = build_driver([end, text("late")], []);
            let mailbox = Arc::new(mailbox(read.as_bytes()));
            driver.run_next(&mailbox).await.expect("the turn's end");
            let harness = Arc::clone(&mailbox);
            let writing = std::thread::spawn(move || {
                let _ = harness.push_chunk_blocking(still_to_come.into());
            });
            let patience = std::time::Duration::from_secs(5);
            while driver
                .read_handoff_stdout(&mailbox, patience)
                .await
                .expect("readable")
            {}
            writing.join().expect("harness");
            assert!(shared.lock().batches.is_empty());
            assert!(driver.try_complete_turn(&mailbox).is_ok());
        });
    }
}

#[test]
fn a_full_mailbox_still_hands_over_a_worker_command_ahead_of_a_process_exit() {
    let mailbox = mailbox(b"");
    for _ in 0..LIMITS.queues.driver_data_messages {
        mailbox.try_push_chunk(vec![b'x']).expect("within bound");
    }
    assert_eq!(mailbox.try_push_chunk(vec![b'x']), Err(MailboxError::Full));
    process_exits(&mailbox);
    let _shutdown = mailbox
        .submit_worker(WorkerCommand::Shutdown)
        .expect("shutdown");
    assert!(matches!(
        mailbox.wait_until(ReceiveMode::Control, None, &SystemDriverClock),
        Ok(Some(ControlMessage::Worker(_)))
    ));
}

#[test]
fn a_cancel_written_not_at_all_can_be_retried_but_a_partly_written_one_ends_the_session() {
    runtime().block_on(async {
        let (mut driver, _, _, control) = build_driver(
            [],
            [
                FrameWriteOutcome::ZeroByteFailure,
                FrameWriteOutcome::DeliveryUnknown { bytes_written: 3 },
            ],
        );
        let intent = cancel("one", "message-one");
        let first = driver.dispatch_cancel(intent.clone()).await;
        assert_eq!(first.expect("known zero").zero_byte_failures, 1);
        assert!(!driver.delivery_unknown());

        for _ in ["partly written", "never replayed"] {
            assert_eq!(
                driver.dispatch_cancel(intent.clone()).await,
                Err(TeardownRequired(TeardownCause::DeliveryUnknown))
            );
        }
        assert!(driver.delivery_unknown());
        assert_eq!(driver.transport.writes, 2);
        assert_eq!(control.lock().expect("control").requested.len(), 1);
    });
}

#[test]
fn a_prompt_reports_exactly_what_reached_the_harness() {
    let unknown = FrameWriteOutcome::DeliveryUnknown { bytes_written: 2 };
    let signed_out = Some(AdapterRuntimeError::SignInRequired);
    let lost = TeardownRequired(TeardownCause::DeliveryUnknown);
    let refused = DriverError::Refused(NonfatalRefusal::SignIn);
    let complete = FrameWriteOutcome::Complete;
    for (message, outcome, command_error, expected, writes) in [
        ("message-one", complete, None, Ok(1), 1),
        (
            "foreign",
            complete,
            None,
            Err(DriverError::RejectedIntent),
            0,
        ),
        ("message-one", unknown, None, Err(lost.clone()), 1),
        ("message-one", complete, signed_out, Err(refused), 0),
    ] {
        let (mut driver, shared, _, control) = build_driver([], [outcome]);
        shared.lock().command_error = command_error;
        let sent = send_prompt(&mut driver, message).map(|progress| progress.written_frames);
        assert_eq!(sent, expected);
        assert_eq!(driver.transport.writes, writes, "{expected:?}");
        let ended = usize::from(expected == Err(lost.clone()));
        assert_eq!(
            control.lock().expect("control").requested.len(),
            ended,
            "{expected:?}"
        );
    }
}

fn permission_request_event() -> AdapterEvent {
    AdapterEvent::PermissionRequest {
        turn_id: identity_one("turn-envelope"),
        item_id: identity_one("permission-item"),
        external_request_id: ExternalId::new("permissionRequest", "request-allow")
            .expect("request"),
        payload: NormalizedPayload::PermissionRequest {
            user_input: None,
            category: sage_acp_protocol::intent::ToolCategory::Other,
            summary: SafeText::new("summary", "permission").expect("summary"),
            always_allow_scopes: Default::default(),
            accepts_deny_reason: false,
            offered_option_kinds: None,
            reason: None,
            is_plan_approval: false,
        },
        request_payload_digest: [3; 32],
    }
}

fn harness_exited_outcome() -> Option<TurnTerminalOutcome> {
    Some(TurnTerminalOutcome {
        reason: TurnTerminalReason::HarnessExited,
        message: Some("harness process exited with code 17".to_owned()),
        remediation: None,
        resets_at_ms: None,
    })
}

#[test]
fn a_written_answer_settles_the_request_and_ends_a_turn_that_only_waited_on_it() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) =
            build_driver([owned(vec![permission_request_event()])], []);
        driver
            .run_next(&mailbox(b"{}\n"))
            .await
            .expect("permission journaled");
        let end = terminal(identity_one("end"), TurnState::Completed);
        shared.lock().delivered = Some(owned(vec![end]));

        driver
            .resolve_permission(
                &shared.permission_request_id(),
                PermissionDecision::AllowOnce,
            )
            .await
            .expect("allow written");

        let state = shared.lock();
        assert_eq!(driver.transport.writes, 1);
        assert_eq!(
            state.permission_states,
            [
                ServerRequestState::AllowCommitted,
                ServerRequestState::ResponseQueued,
                ServerRequestState::ResolvedAllowed,
            ]
        );
        assert!(state.durable.iter().flatten().any(|event| matches!(
            event,
            DurableAdapterEvent::Turn { state, .. } if state.is_terminal()
        )));
    });
}

#[test]
fn an_answer_to_a_closed_or_unknown_request_is_never_sent() {
    runtime().block_on(async {
        let closed = AdapterEvent::PermissionResolved {
            turn_id: identity_one("turn-envelope"),
            external_request_id: ExternalId::new("permissionRequest", "request-allow")
                .expect("request"),
            state: ServerRequestState::Cancelled,
        };
        let (mut driver, shared, _, _) = build_driver(
            [owned(vec![permission_request_event()]), owned(vec![closed])],
            [],
        );
        driver
            .run_next(&mailbox(b"{}\n{}\n"))
            .await
            .expect("ingress journaled");
        let raw = SageServerRequestId::parse("request-allow").expect("raw external ID");
        for (request_id, expected) in [
            (
                shared.permission_request_id(),
                DriverError::PermissionWithdrawn,
            ),
            (raw, TeardownRequired(TeardownCause::PumpFailure)),
        ] {
            assert_eq!(driver.teardown_cause(), None, "the session goes on");
            assert_eq!(
                driver
                    .resolve_permission(&request_id, PermissionDecision::AllowOnce)
                    .await,
                Err(expected)
            );
        }
        assert!(shared.lock().permission_states.is_empty());
        assert_eq!(driver.transport.writes, 0);
    });
}

#[test]
fn worker_control_yields_between_two_decoded_frames_before_the_second_frame() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver([text("one"), text("two")], []);
        let mailbox = Arc::new(mailbox(b"{}\n{}\n"));
        shared.lock().worker_mailbox = Some(Arc::clone(&mailbox));

        let yielded = driver.run_next_step(&mailbox).await.unwrap();
        assert!(matches!(yielded, DriverStep::YieldWorker { .. }));
        assert_eq!(
            shared.lock().batches.len(),
            1,
            "the second decoded frame stays buffered"
        );

        let resumed = driver.resume_after_worker_control(&mailbox).await.unwrap();
        assert!(matches!(
            resumed,
            DriverStep::Progress(progress) if progress.accepted_frames == 1
        ));
        assert!(shared.lock().batches.is_empty());
    });
}

#[test]
fn an_undeliverable_denial_or_a_prompt_taken_into_a_running_turn_ends_the_session() {
    runtime().block_on(async {
        for (error, cause, message) in [
            (
                AdapterRuntimeError::MandatoryDenyTeardown,
                TeardownCause::MandatoryDenyFailure,
                None,
            ),
            (
                AdapterRuntimeError::HarnessTurnRefused,
                TeardownCause::PumpFailure,
                Some(crate::adapter_pump::JOINED_TURN_REFUSED),
            ),
        ] {
            let (mut driver, shared, _, control) = build_driver([], []);
            shared.lock().ingest_outcomes = [Err(error)].into();
            assert_eq!(
                driver.run_next(&mailbox(b"{}\n")).await,
                Err(TeardownRequired(cause))
            );
            assert_eq!(
                control.lock().expect("control").requested,
                [TreeExit::ProtocolFailure]
            );
            let shown = driver
                .terminal_outcome()
                .and_then(|outcome| outcome.message);
            if message.is_some() {
                assert_eq!(shown.as_deref(), message);
            }
        }
    });
}

#[test]
fn process_exit_admits_stdout_the_reader_has_not_delivered_yet() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver([text("late")], []);
        let mailbox = Arc::new(mailbox(b""));
        process_exits(&mailbox);
        let reader = Arc::clone(&mailbox);
        let delivered = thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(100));
            reader
                .push_chunk_blocking(b"{}\n".to_vec())
                .expect("late chunk");
            reader_ends(&reader);
        });

        let observed = drive_to_teardown(&mut driver, &mailbox).await;
        delivered.join().expect("reader thread");

        assert_eq!(observed, TeardownRequired(TeardownCause::ProcessExit));
        assert!(
            !shared.lock().durable.is_empty(),
            "the late observation must be durable before teardown"
        );
        assert_eq!(driver.terminal_outcome(), harness_exited_outcome());
    });
}

#[test]
fn reader_eof_waits_for_the_exit_code_until_the_cleanup_deadline() {
    runtime().block_on(async {
        for (exits, cause) in [
            (true, TeardownCause::ProcessExit),
            (false, TeardownCause::ReaderEof),
        ] {
            let (mut driver, _, clock, control) = build_driver([], []);
            let mailbox = mailbox(b"");
            reader_ends(&mailbox);
            driver.run_next(&mailbox).await.expect("eof is pending");
            assert_eq!(driver.teardown_cause(), None);
            if exits {
                process_exits(&mailbox);
            } else {
                clock.set(CLEANUP_DEADLINE);
            }

            assert_eq!(
                driver.run_next(&mailbox).await,
                Err(TeardownRequired(cause))
            );
            let code = exits.then_some(17);
            assert_eq!(
                control.lock().expect("control").requested,
                [TreeExit::Exited { code }]
            );
        }
    });
}

#[test]
fn an_exit_ends_the_tree_at_once_and_settles_at_the_cleanup_deadline_without_eof() {
    runtime().block_on(async {
        for (termination_error, expected, requests) in [
            (false, TeardownRequired(TeardownCause::ProcessExit), 1),
            (true, DriverError::Tree, 2),
        ] {
            let (mut driver, _, clock, control) = build_driver([], []);
            control.lock().expect("control").termination_error = termination_error;
            let mailbox = mailbox(b"");
            process_exits(&mailbox);
            driver.run_next(&mailbox).await.expect("exit is pending");
            assert_eq!(control.lock().expect("control").requested, [EXIT]);

            clock.set(CLEANUP_DEADLINE);
            assert_eq!(driver.run_next(&mailbox).await, Err(expected));
            assert_eq!(
                control.lock().expect("control").requested,
                vec![EXIT; requests]
            );
            assert_eq!(driver.terminal_outcome(), harness_exited_outcome());
        }
    });
}

#[test]
fn nothing_is_written_to_a_process_that_has_exited() {
    runtime().block_on(async {
        for action in ["cancel", "prompt", "close", "answer"] {
            let (mut driver, shared, _, _) =
                build_driver([owned(vec![permission_request_event()])], []);
            let mailbox = mailbox(b"{}\n");
            driver.run_next(&mailbox).await.expect("request journaled");
            process_exits(&mailbox);
            driver.run_next(&mailbox).await.expect("exit is pending");

            let refused = match action {
                "cancel" => driver
                    .dispatch_cancel(cancel("one", "message-one"))
                    .await
                    .map(|_| ()),
                "prompt" => send_prompt(&mut driver, "message-one").map(|_| ()),
                "close" => driver.dispatch_close_session().map(|_| ()),
                _ => {
                    let request_id = shared.permission_request_id();
                    driver
                        .resolve_permission(&request_id, PermissionDecision::AllowOnce)
                        .await
                }
            };
            assert_eq!(
                refused,
                Err(TeardownRequired(TeardownCause::ProcessExit)),
                "{action}"
            );
            assert_eq!(driver.transport.writes, 0, "{action}");
            assert_eq!(driver.terminal_outcome(), harness_exited_outcome());
        }
    });
}

#[test]
fn a_failing_last_save_or_write_cannot_replace_the_known_process_exit() {
    runtime().block_on(async {
        for case in ["save at the deadline", "save at the end", "write"] {
            let egress = AdapterEgress::new(
                OutboundFrame::new(br#"{"ack":true}"#.to_vec()).expect("frame"),
                EgressToken::protocol_notification(),
            );
            let batch = AdapterBatch::new(vec![item(identity_one("last"))], vec![egress]);
            let outcome = match case {
                "write" => FrameWriteOutcome::DeliveryUnknown { bytes_written: 1 },
                _ => FrameWriteOutcome::Complete,
            };
            let (mut driver, shared, clock, _) = build_driver([batch.expect("batch")], [outcome]);
            let mailbox = mailbox(b"");
            process_exits(&mailbox);
            driver.run_next(&mailbox).await.expect("exit is pending");
            mailbox.try_push_chunk(b"{}\n".to_vec()).expect("chunk");
            if case != "write" {
                driver.run_next(&mailbox).await.expect("late chunk");
                shared.lock().commit_error = Some(PumpJournalError::CommitUnknown);
            }
            match case {
                "save at the deadline" => clock.set(CLEANUP_DEADLINE),
                _ => reader_ends(&mailbox),
            }

            assert_eq!(
                driver.run_next(&mailbox).await,
                Err(TeardownRequired(TeardownCause::ProcessExit)),
                "{case}"
            );
            assert_eq!(driver.terminal_outcome(), harness_exited_outcome());
        }
    });
}

#[test]
fn a_cancel_for_another_session_run_or_turn_writes_nothing() {
    runtime().block_on(async {
        let (mut driver, _, _, _) = build_driver([], []);
        let mut foreign = cancel("one", "message-one");
        foreign.owner.session_id = SageAgentSessionId::parse("session-foreign").expect("foreign");
        let mut earlier_run = cancel("one", "message-one");
        earlier_run.owner.runtime_epoch = RuntimeEpoch::new(9).expect("epoch");
        for (intent, error) in [
            (foreign, DriverError::IdentityMismatch),
            (earlier_run, DriverError::IdentityMismatch),
            (
                cancel("foreign", "message-one"),
                DriverError::RejectedIntent,
            ),
        ] {
            assert_eq!(driver.dispatch_cancel(intent).await, Err(error));
        }
        assert_eq!(driver.transport.writes, 0);
    });
}

#[test]
fn one_live_adapter_and_tree_are_rebound_for_two_sequential_turns() {
    runtime().block_on(async {
        let end = |id| owned(vec![terminal(id, TurnState::Completed)]);
        let (mut driver, shared, _, _) = build_driver(
            [
                end(identity_one("terminal-one")),
                end(identity_one("old-late")),
                end(identity_two("terminal-two")),
            ],
            [],
        );
        let mailbox = mailbox(b"{}\n");
        driver.run_next(&mailbox).await.expect("turn one terminal");
        let Ok(completed) = driver.try_complete_turn(&mailbox) else {
            panic!("completion handback");
        };
        assert_eq!(completed.terminal_cursor().turn_id(), &turn("one"));
        assert_eq!(completed.terminal_cursor().state(), TurnState::Completed);
        let next = active_turn("two", "external-turn-two", "message-two");
        let Ok(mut driver) = completed.bind_turn(next) else {
            panic!("same adapter rebound");
        };

        assert_eq!(
            driver.dispatch_cancel(cancel("one", "message-one")).await,
            Err(DriverError::RejectedIntent)
        );
        assert_eq!(driver.transport.writes, 0);
        mailbox
            .try_push_chunk(b"{}\n{}\n".to_vec())
            .expect("late old plus exact new");
        driver.run_next(&mailbox).await.expect("turn two terminal");

        let state = shared.lock();
        assert_eq!(state.rebound_turns, [turn("two")]);
        let ended: Vec<_> = state
            .durable
            .iter()
            .flatten()
            .filter_map(|event| match event {
                DurableAdapterEvent::Turn { scope, .. } => Some(scope.turn_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(ended, [turn("one"), turn("two")]);
    });
}

struct ScriptStdout(VecDeque<&'static [u8]>);

impl BlockingStdout for ScriptStdout {
    fn read_chunk(&mut self, target: &mut [u8]) -> Result<usize, LaunchError> {
        let chunk = self.0.pop_front().unwrap_or_default();
        target[..chunk.len()].copy_from_slice(chunk);
        Ok(chunk.len())
    }
}

#[test]
fn sole_blocking_reader_preserves_raw_chunk_order_before_eof() {
    let mailbox = mailbox(b"");
    let chunks: [&[u8]; 2] = [b"fir", b"st\nsecond\n"];
    BlockingStdoutReader::new(ScriptStdout(chunks.into())).run(&mailbox);
    let clock = FakeClock::default();
    for expected in chunks {
        assert!(matches!(
            mailbox.wait_until(ReceiveMode::All, None, &clock),
            Ok(Some(ControlMessage::StdoutChunk(chunk))) if chunk == expected
        ));
    }
    assert!(matches!(
        mailbox.wait_until(ReceiveMode::All, None, &clock),
        Ok(Some(ControlMessage::ReaderTerminal(ReaderTerminal::Eof)))
    ));
}

fn text(external: &str) -> AdapterBatch {
    owned(vec![item(identity_one(external))])
}

fn owned(events: Vec<AdapterEvent>) -> AdapterBatch {
    AdapterBatch::new(events, Vec::new()).expect("batch")
}

fn item(id: AdapterIdentity) -> AdapterEvent {
    AdapterEvent::Item {
        id,
        lifecycle: ItemLifecycle::Streaming,
        tool_state: None,
        payload: NormalizedPayload::Text {
            text: SafeText::new("text", "bounded").expect("text"),
            phase: None,
        },
    }
}

fn terminal(id: AdapterIdentity, state: TurnState) -> AdapterEvent {
    AdapterEvent::Turn { id, state }
}

fn identity_one(external: &str) -> AdapterIdentity {
    identity(external, "external-turn-one", "message-one")
}

fn identity_two(external: &str) -> AdapterIdentity {
    identity(external, "external-turn-two", "message-two")
}

fn identity(external: &str, external_turn: &str, message: &str) -> AdapterIdentity {
    AdapterIdentity {
        binding_digest: [7; 32],
        runtime_epoch: RuntimeEpoch::new(7).expect("epoch"),
        session_id: session(),
        external_id: ExternalId::new("external", external).expect("external"),
        turn_id: Some(ExternalId::new("turn", external_turn).expect("turn")),
        turn_client_message_id: Some(RequiredText::new("message", message).expect("message")),
    }
}

fn owner() -> RuntimeOwner {
    RuntimeOwner {
        project_id: project(),
        chat_id: chat(),
        session_id: session(),
        runtime_epoch: RuntimeEpoch::new(7).expect("epoch"),
    }
}

fn session_intent() -> SessionPumpIntent {
    SessionPumpIntent {
        binding_digest: [7; 32],
        owner: owner(),
        external_session_id: ExternalId::new("session", "external-session").expect("session"),
    }
}

fn active_turn(id: &str, external: &str, message: &str) -> ActiveTurnIntent {
    ActiveTurnIntent {
        turn_id: turn(id),
        external_turn_id: Some(ExternalId::new("externalTurn", external).expect("external turn")),
        client_message_id: RequiredText::new("message", message).expect("message"),
    }
}

fn cancel(turn_id: &str, message: &str) -> CancelIntent {
    CancelIntent {
        owner: owner(),
        turn_id: turn(turn_id),
        client_message_id: RequiredText::new("message", message).expect("message"),
    }
}

fn project() -> SageProjectId {
    SageProjectId::parse("project-one").expect("project")
}

fn chat() -> SageChatId {
    SageChatId::parse("chat-one").expect("chat")
}

fn session() -> SageAgentSessionId {
    SageAgentSessionId::parse("session-one").expect("session")
}

fn turn(value: &str) -> SageTurnId {
    SageTurnId::parse(format!("turn-{value}")).expect("turn")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

#[test]
fn every_teardown_cause_maps_to_a_truthful_terminal_reason() {
    for (cause, reason) in [
        (TeardownCause::ReaderEof, TurnTerminalReason::HarnessExited),
        (TeardownCause::ReaderIo, TurnTerminalReason::HarnessExited),
        (
            TeardownCause::ProcessExit,
            TurnTerminalReason::HarnessExited,
        ),
        (
            TeardownCause::ProtocolFailure,
            TurnTerminalReason::ProtocolError,
        ),
        (TeardownCause::PumpFailure, TurnTerminalReason::Other),
        (
            TeardownCause::MandatoryDenyFailure,
            TurnTerminalReason::Other,
        ),
        (TeardownCause::DeliveryUnknown, TurnTerminalReason::Other),
        (
            TeardownCause::HostTermination,
            TurnTerminalReason::CancelledByUser,
        ),
    ] {
        assert_eq!(TurnTerminalReason::from(cause.clone()), reason, "{cause:?}");
    }
}

#[test]
fn malformed_and_oversized_frame_teardowns_surface_actionable_redacted_diagnostics() {
    runtime().block_on(async {
        let duplicate_key = r#"{"method":"item/completed","id":1,"id":2}"#.to_owned();
        let long_number = format!(
            r#"{{"method":"C:\\private\\alice\\sk-live-secret-99","n":{}}}"#,
            "9".repeat(70)
        );
        let oversized = format!(
            r#"{{"method":"huge/frame","blob":"{}"#,
            "a".repeat(LIMITS.wire.frame_bytes as usize)
        );
        for (frame, expected) in [
            (
                duplicate_key,
                ["duplicate JSON object key", "(method: item/completed)"],
            ),
            (long_number, ["numeric token", ""]),
            (
                oversized,
                ["exceeded maximum byte limit", "(method: huge/frame)"],
            ),
        ] {
            let (mut driver, _, _, _) = build_driver([], []);
            let mailbox = mailbox(b"");
            let mut ended = None;
            for chunk in format!("{frame}\n").as_bytes().chunks(8_000) {
                mailbox.try_push_chunk(chunk.to_vec()).expect("chunk");
                ended = driver.run_next(&mailbox).await.err();
                if ended.is_some() {
                    break;
                }
            }
            assert_eq!(
                ended,
                Some(TeardownRequired(TeardownCause::ProtocolFailure)),
                "{expected:?}"
            );
            let outcome = driver.terminal_outcome().expect("outcome");
            assert_eq!(outcome.reason, TurnTerminalReason::ProtocolError);
            let message = outcome.message.expect("message");
            assert!(
                expected.iter().all(|part| message.contains(part)),
                "{message}"
            );
            for secret in ["alice", "sk-live-secret-99"] {
                assert!(!message.contains(secret), "{message}");
            }
        }
    });
}

struct LoggedFields<'a>(&'a mut String);

impl tracing::field::Visit for LoggedFields<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push_str(&format!("{field}={value:?} "));
    }
}

struct LoggedWarnings(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for LoggedWarnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = String::new();
        event.record(&mut LoggedFields(&mut line));
        self.0.lock().expect("log").push(line);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn a_failed_save_is_logged_once_with_its_class_and_without_the_chat() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let [dispatch, _keeps_other_tests_from_turning_the_line_off] =
        [Arc::clone(&log), Arc::default()].map(|log| tracing::Dispatch::new(LoggedWarnings(log)));
    let _guard = tracing::dispatcher::set_default(&dispatch);

    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver([text("secret-prompt-body")], []);
        shared.lock().commit_error = Some(PumpJournalError::Rejected(
            crate::JournalRejectReason::Capacity,
        ));
        let mailbox = mailbox(b"{\"secret\":\"sk-live-secret-99\"}\n");
        driver.run_next(&mailbox).await.expect("deferred");
        reader_ends(&mailbox);
        let _ = driver.run_next(&mailbox).await;
    });

    let log = log.lock().expect("log").join("\n");
    let mut ended = log.lines().filter(|line| line.contains("latched teardown"));
    let line = ended.next().expect("the ended session is logged");
    assert!(ended.next().is_none(), "{log}");
    assert!(line.contains(r#"teardown_class="capacity""#), "{line}");
    assert!(line.contains(r#"teardown_resource="journal""#), "{line}");
    for secret in ["sk-live-secret-99", "secret-prompt-body"] {
        assert!(!log.contains(secret), "{log}");
    }
}
