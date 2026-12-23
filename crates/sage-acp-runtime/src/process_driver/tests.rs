use std::{
    collections::VecDeque,
    future::Future,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicI64, Ordering},
        mpsc,
    },
    thread,
};

use crate::{
    AdapterBatchJournal, AdapterPump, DurableAdapterEvent, JournalReceipt, NonfatalRefusal,
    ProjectionPublishError, ProjectionPublishStatus, ProjectionPublisher, PumpJournalError,
    SessionPumpIntent,
};
use sage_acp_core::{ActiveTurnIntent, EgressTransport, PumpIntent};
use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterIdentity,
    AdapterRuntimeError, EgressResolution, EgressToken, FrameWriteOutcome, OutboundFrame, TreeExit,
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
    lifecycle::{DeliveryState, ItemLifecycle, ServerRequestState, TurnState},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};
use sage_acp_store::SendObservation;
use sage_core::limits::LIMITS;
use sage_process::error::LaunchError;

use super::driver::DriverState;
use super::*;

#[derive(Default)]
struct SharedState {
    native_rpc_pending: bool,
    batches: VecDeque<AdapterBatch>,
    commands: Vec<&'static str>,
    resolutions: Vec<EgressResolution>,
    permission_states: Vec<ServerRequestState>,
    durable: Vec<Vec<DurableAdapterEvent>>,
    rebound_turns: Vec<SageTurnId>,
    ingest_error: Option<AdapterRuntimeError>,
    command_error: Option<AdapterRuntimeError>,
    turn_unnamed: bool,
    commit_error: Option<PumpJournalError>,
    rejected_ingests: usize,
    ingest_outcomes: VecDeque<Result<(), AdapterRuntimeError>>,
    delivered: Option<AdapterBatch>,
    capabilities: Option<CapabilitySnapshotV1>,
    worker_observation: Option<Arc<DriverMailbox>>,
    worker_response: Option<mpsc::Receiver<Result<WorkerReply, crate::HostError>>>,
}

#[derive(Clone)]
struct Shared(Arc<Mutex<SharedState>>);

type FakeAdapter = sage_acp_core::test_support::ScriptedAdapter;

fn fake_adapter(shared: Shared) -> FakeAdapter {
    let defer_shared = shared.clone();
    let native_rpc_shared = shared.clone();
    let cmd_shared = shared.clone();
    let cancel_perm_shared = shared.clone();
    let ingest_shared = shared.clone();
    let delivered_shared = shared.clone();
    let capabilities_shared = shared.clone();
    let resolve_shared = shared;
    FakeAdapter::new()
        .with_native_rpc_pending(move || {
            native_rpc_shared
                .0
                .lock()
                .expect("shared")
                .native_rpc_pending
        })
        .with_capabilities_fn(move || {
            capabilities_shared
                .0
                .lock()
                .expect("shared")
                .capabilities
                .clone()
        })
        .with_defer_cancel(move || defer_shared.0.lock().expect("shared").turn_unnamed)
        .on_command(move |next_request, command| {
            if let Some(error) = cmd_shared.0.lock().expect("shared").command_error.take() {
                return Err(error);
            }
            if let AdapterCommand::ResolvePermission {
                request_id,
                decision,
            } = command
            {
                cmd_shared
                    .0
                    .lock()
                    .expect("shared")
                    .commands
                    .push("permission");
                let external = ExternalId::new("permissionRequest", request_id.as_str())
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                let token = match decision {
                    PermissionDecision::Ask => EgressToken::protocol_notification(),
                    PermissionDecision::AllowOnce
                    | PermissionDecision::AllowAlways(_)
                    | PermissionDecision::Answer(_) => EgressToken::permission_allow(external),
                    PermissionDecision::Deny(_) => EgressToken::mandatory_deny(external, false),
                };
                return Ok(AdapterEgress::new(
                    OutboundFrame::new(br#"{"permission":true}"#.to_vec())
                        .map_err(|_| AdapterRuntimeError::Frame)?,
                    token,
                ));
            }
            let cancel = matches!(command, AdapterCommand::Cancel);
            let prompt = matches!(command, AdapterCommand::Prompt { .. });
            cmd_shared
                .0
                .lock()
                .expect("shared")
                .commands
                .push(if cancel {
                    "cancel"
                } else if prompt {
                    "prompt"
                } else {
                    "command"
                });
            *next_request += 1;
            let token = if cancel {
                EgressToken::cancel_request(*next_request)
            } else {
                EgressToken::request(*next_request)
            };
            Ok(AdapterEgress::new(
                OutboundFrame::new(format!(r#"{{"id":{next_request}}}"#).into_bytes())
                    .expect("frame"),
                token,
            ))
        })
        .on_cancel_permission(move |request_id| {
            cancel_perm_shared
                .0
                .lock()
                .expect("shared")
                .commands
                .push("cancelPermission");
            let external = ExternalId::new("permissionRequest", request_id.as_str())
                .map_err(|_| AdapterRuntimeError::PermissionIntent)?;
            Ok(AdapterEgress::new(
                OutboundFrame::new(
                    format!(
                        r#"{{"id":"{}","result":{{"outcome":{{"outcome":"cancelled"}}}}}}"#,
                        request_id.as_str()
                    )
                    .into_bytes(),
                )
                .map_err(|_| AdapterRuntimeError::Frame)?,
                EgressToken::permission_cancel(external),
            ))
        })
        .on_ingest(move |_, _| {
            let mut state = ingest_shared.0.lock().expect("shared");
            if let Some(outcome) = state.ingest_outcomes.pop_front() {
                outcome?;
            }
            if state.rejected_ingests > 0 {
                state.rejected_ingests -= 1;
                return Err(AdapterRuntimeError::ConfigMutationRejected);
            }
            if let Some(error) = state.ingest_error.take() {
                return Err(error);
            }
            let worker_observation = state.worker_observation.take();
            let batch = state
                .batches
                .pop_front()
                .ok_or(AdapterRuntimeError::Operation);
            drop(state);
            if let Some(mailbox) = worker_observation {
                let response = mailbox
                    .submit_worker(WorkerCommand::ObserveSend {
                        owner: owner(),
                        turn_id: turn("one"),
                        observation: SendObservation::CompleteBytes,
                    })
                    .ok();
                ingest_shared.0.lock().expect("shared").worker_response = response;
            }
            batch
        })
        .on_answers_delivered(move |_| {
            Ok(delivered_shared.0.lock().expect("shared").delivered.take())
        })
        .on_resolve_egress(move |_, resolution| {
            resolve_shared
                .0
                .lock()
                .expect("shared")
                .resolutions
                .push(resolution);
            Ok(())
        })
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
        let result = if let Some(error) = self.shared.0.lock().expect("shared").commit_error.take()
        {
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
            self.shared.0.lock().expect("shared").durable.push(events);
            let projection_revision =
                ProjectionRevision::new(self.next_revision).expect("revision");
            Ok(JournalReceipt::committed(projection_revision, turn_cursor))
        };
        std::future::ready(result)
    }

    fn try_rebind(mut self, intent: PumpIntent) -> Result<Self, (Self, PumpJournalError)> {
        self.shared
            .0
            .lock()
            .expect("shared")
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
        self.shared
            .0
            .lock()
            .expect("shared")
            .permission_states
            .push(state);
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
    waits: usize,
    observations: usize,
    wait_handle_checkpoints: Vec<&'static str>,
}

#[derive(Clone)]
struct FakeControl(Arc<Mutex<ControlState>>);

impl ProcessTreeControl for FakeControl {
    type ZeroProof = u64;

    fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        let mut state = self.0.lock().expect("control");
        state.requested.push(reason);
        if state.termination_error {
            return Err(LaunchError::Deadline);
        }
        Ok(())
    }

    fn wait_root_exit(&self) -> Result<TreeExit, LaunchError> {
        Err(LaunchError::Deadline)
    }

    fn log_wait_handle_observation(&self, checkpoint: &'static str) {
        self.0
            .lock()
            .expect("control")
            .wait_handle_checkpoints
            .push(checkpoint);
    }

    fn observe_root_exit(&self) -> Result<TreeExit, LaunchError> {
        self.0.lock().expect("control").observations += 1;
        Ok(TreeExit::Exited { code: Some(0) })
    }

    fn wait_zero(&self) -> Result<(TreeExit, Self::ZeroProof), LaunchError> {
        let mut state = self.0.lock().expect("control");
        state.waits += 1;
        if state.zero {
            Ok((TreeExit::ProtocolFailure, 7))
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

type TestDriver =
    ProcessAdapterDriver<FakeAdapter, FakeJournal, Mapper, FakeTransport, FakeControl, FakeLease>;

async fn drive_to_teardown(driver: &mut TestDriver, mailbox: &DriverMailbox) -> DriverError {
    for _ in 0..8 {
        if let Err(error) = driver.run_next(mailbox).await {
            return error;
        }
    }
    panic!("the driver never latched teardown");
}

fn build_driver(
    batches: Vec<AdapterBatch>,
    outcomes: VecDeque<FrameWriteOutcome>,
) -> (TestDriver, Shared, Arc<FakeClock>, Arc<Mutex<ControlState>>) {
    let shared = Shared(Arc::new(Mutex::new(SharedState {
        batches: batches.into(),
        ..SharedState::default()
    })));
    let pump = AdapterPump::new(
        fake_adapter(shared.clone()),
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
    let driver = ProcessAdapterDriver::new(
        pump,
        FakeTransport {
            outcomes,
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

#[test]
fn fragmented_multi_frame_chunks_coalesce_and_flush_on_the_single_deadline_wake() {
    runtime().block_on(async {
        let batches = vec![
            owned(vec![item(identity_one("item-one"))]),
            owned(vec![item(identity_one("item-two"))]),
        ];
        let (mut driver, shared, clock, _) = build_driver(batches, VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox.try_push_chunk(b"{".to_vec()).expect("fragment");
        mailbox
            .try_push_chunk(b"}\n{}\n".to_vec())
            .expect("multi frame");

        assert_eq!(
            driver
                .run_next(&mailbox)
                .await
                .expect("fragment")
                .accepted_frames,
            0
        );
        assert_eq!(
            driver
                .run_next(&mailbox)
                .await
                .expect("complete frames")
                .accepted_frames,
            2
        );
        assert!(shared.0.lock().expect("shared").durable.is_empty());
        clock.set(150);
        let progress = driver.run_next(&mailbox).await.expect("deadline flush");
        assert_eq!(progress.deferred_flushes, 1);
        assert_eq!(shared.0.lock().expect("shared").durable.len(), 1);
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
fn an_edit_that_failed_is_not_recorded_as_the_agents_write() {
    runtime().block_on(async {
        let batch = owned(vec![
            finished_edit("failed.rs", false),
            finished_edit("written.rs", true),
        ]);
        let (mut driver, shared, clock, _) = build_driver(vec![batch], VecDeque::new());
        let mut capabilities = sage_acp_core::test_support::default_capabilities();
        capabilities.rewind.effects.file_preview = true;
        shared.0.lock().expect("shared").capabilities = Some(capabilities);
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox.try_push_chunk(b"{}\n".to_vec()).expect("frame");
        driver.run_next(&mailbox).await.expect("edits");
        clock.set(150);
        driver.run_next(&mailbox).await.expect("deadline flush");

        let shared = shared.0.lock().expect("shared");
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
fn configuration_rejection_drains_following_frame_and_driver_remains_usable() {
    runtime().block_on(async {
        let (mut driver, shared, _, control) = build_driver(
            vec![
                owned(vec![item(identity_one("after-config-rejection"))]),
                owned(vec![item(identity_one("after-subsequent-chunk"))]),
            ],
            VecDeque::new(),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        shared.0.lock().expect("shared").ingest_error =
            Some(AdapterRuntimeError::ConfigMutationRejected);
        mailbox
            .try_push_chunk(b"{}\n{}\n".to_vec())
            .expect("correlated rejection followed by frame");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::Refused(NonfatalRefusal::ConfigMutation))
        );
        assert_eq!(driver.teardown_cause(), None);
        assert!(control.lock().expect("control").requested.is_empty());
        assert_eq!(driver.transport.closes, 0);
        assert_eq!(shared.0.lock().expect("shared").batches.len(), 1);

        mailbox
            .try_push_chunk(b"{}\n".to_vec())
            .expect("subsequent chunk after drained rejection");
        assert_eq!(
            driver
                .run_next(&mailbox)
                .await
                .expect("driver remains usable without input pending")
                .accepted_frames,
            1
        );
        assert_eq!(driver.teardown_cause(), None);
        assert!(control.lock().expect("control").requested.is_empty());
        assert_eq!(driver.transport.closes, 0);
        assert!(shared.0.lock().expect("shared").durable.is_empty());
    });
}

#[test]
fn sign_in_refusal_drains_following_frame_and_driver_remains_usable() {
    runtime().block_on(async {
        let (mut driver, shared, _, control) = build_driver(
            vec![
                owned(vec![item(identity_one("after-sign-in-refusal"))]),
                owned(vec![item(identity_one("after-subsequent-chunk"))]),
            ],
            VecDeque::new(),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        shared.0.lock().expect("shared").ingest_error = Some(AdapterRuntimeError::SignInRequired);
        mailbox
            .try_push_chunk(b"{}\n{}\n".to_vec())
            .expect("sign-in refusal followed by frame");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::Refused(NonfatalRefusal::SignIn))
        );
        assert_eq!(driver.teardown_cause(), None);
        assert!(control.lock().expect("control").requested.is_empty());
        assert_eq!(driver.transport.closes, 0);
        assert_eq!(shared.0.lock().expect("shared").batches.len(), 1);

        mailbox
            .try_push_chunk(b"{}\n".to_vec())
            .expect("subsequent chunk after drained sign-in refusal");
        assert_eq!(
            driver
                .run_next(&mailbox)
                .await
                .expect("driver remains usable after sign-in refusal")
                .accepted_frames,
            1
        );
        assert_eq!(driver.teardown_cause(), None);
        assert!(control.lock().expect("control").requested.is_empty());
        assert_eq!(driver.transport.closes, 0);
    });
}

#[test]
fn rejection_before_a_trailing_fatal_frame_flushes_prior_facts_then_latches() {
    runtime().block_on(async {
        let (mut driver, shared, _, control) = build_driver(
            vec![owned(vec![item(identity_one("before-fatal"))])],
            VecDeque::new(),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        shared.0.lock().expect("shared").ingest_error =
            Some(AdapterRuntimeError::ConfigMutationRejected);
        mailbox
            .try_push_chunk(b"{}\n{}\n{]\n".to_vec())
            .expect("rejection, accepted frame, and malformed frame");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(
                TeardownCause::ProtocolFailure
            ))
        );
        assert_eq!(
            driver.teardown_cause(),
            Some(TeardownCause::ProtocolFailure)
        );
        assert_eq!(driver.transport.closes, 1);
        assert_eq!(control.lock().expect("control").requested.len(), 1);
        assert!(matches!(
            shared.0.lock().expect("shared").durable.as_slice(),
            [batch] if matches!(batch.as_slice(), [DurableAdapterEvent::Item { .. }])
        ));
    });
}

#[test]
fn rejection_before_a_trailing_decoder_failure_flushes_prior_facts_then_latches() {
    runtime().block_on(async {
        let (mut driver, shared, _, control) = build_driver(
            vec![owned(vec![item(identity_one("before-decoder-failure"))])],
            VecDeque::new(),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        shared.0.lock().expect("shared").ingest_error =
            Some(AdapterRuntimeError::ConfigMutationRejected);
        mailbox
            .try_push_chunk(b"{}\n{}\n\0\n".to_vec())
            .expect("rejection, accepted frame, and nul decoder failure");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(
                TeardownCause::ProtocolFailure
            ))
        );
        assert_eq!(
            driver.teardown_cause(),
            Some(TeardownCause::ProtocolFailure)
        );
        assert_eq!(driver.transport.closes, 1);
        assert_eq!(control.lock().expect("control").requested.len(), 1);
        assert!(matches!(
            shared.0.lock().expect("shared").durable.as_slice(),
            [batch] if matches!(batch.as_slice(), [DurableAdapterEvent::Item { .. }])
        ));
    });
}

#[test]
fn multiple_rejections_in_one_chunk_are_non_latching_and_drain_to_alignment() {
    runtime().block_on(async {
        let (mut driver, shared, _, control) = build_driver(
            vec![owned(vec![item(identity_one("after-two-rejections"))])],
            VecDeque::new(),
        );
        shared.0.lock().expect("shared").rejected_ingests = 2;
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .try_push_chunk(b"{}\n{}\n{}\n".to_vec())
            .expect("two rejections followed by an accepted frame");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::Refused(NonfatalRefusal::ConfigMutation))
        );
        assert_eq!(driver.teardown_cause(), None);
        assert!(control.lock().expect("control").requested.is_empty());
        assert_eq!(driver.transport.closes, 0);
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
            vec![
                owned(vec![terminal(identity_one("end"), TurnState::Completed)]),
                owned(vec![AdapterEvent::TurnStarted { id: started }]),
            ],
            VecDeque::new(),
        );
        shared.0.lock().expect("shared").ingest_outcomes =
            VecDeque::from([Err(AdapterRuntimeError::ConfigMutationRejected)]);
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .try_push_chunk(b"{}\n{}\n{}\n{}\n".to_vec())
            .expect("rejection, turn end, harness run and its next frame");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::Refused(NonfatalRefusal::ConfigMutation))
        );
        assert_eq!(driver.teardown_cause(), None);
        assert!(control.lock().expect("control").requested.is_empty());
        let Ok(completed) = driver.try_complete_turn(&mailbox) else {
            panic!("the turn ended");
        };
        assert!(completed.turn_started());
        assert!(shared.0.lock().expect("shared").batches.is_empty());
    });
}

#[test]
fn accepted_frame_before_rejection_stays_ordered_and_nonfatal() {
    runtime().block_on(async {
        let (mut driver, shared, _, control) = build_driver(
            vec![owned(vec![item(identity_one("before-rejection"))])],
            VecDeque::new(),
        );
        shared.0.lock().expect("shared").ingest_outcomes =
            VecDeque::from([Ok(()), Err(AdapterRuntimeError::ConfigMutationRejected)]);
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .try_push_chunk(b"{}\n{}\n".to_vec())
            .expect("accepted frame before rejection");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::Refused(NonfatalRefusal::ConfigMutation))
        );
        assert_eq!(driver.teardown_cause(), None);
        assert!(control.lock().expect("control").requested.is_empty());
        assert_eq!(driver.transport.closes, 0);
        assert_eq!(shared.0.lock().expect("shared").batches.len(), 0);
        assert!(matches!(
            shared.0.lock().expect("shared").durable.as_slice(),
            [batch] if matches!(batch.as_slice(), [DurableAdapterEvent::Item { .. }])
        ));
    });
}

#[test]
fn eof_with_a_buffered_config_rejection_still_latches_reader_eof() {
    runtime().block_on(async {
        let (mut driver, shared, clock, control) = build_driver(
            vec![owned(vec![item(identity_one("before-buffered-rejection"))])],
            VecDeque::new(),
        );
        let mailbox = Arc::new(DriverMailbox::new().expect("mailbox"));
        shared.0.lock().expect("shared").worker_observation = Some(Arc::clone(&mailbox));
        shared.0.lock().expect("shared").ingest_outcomes =
            VecDeque::from([Ok(()), Err(AdapterRuntimeError::ConfigMutationRejected)]);
        mailbox
            .try_push_chunk(b"{}\n{}\n".to_vec())
            .expect("accepted frame followed by buffered rejection");

        let step = driver
            .run_next_step(mailbox.as_ref())
            .await
            .expect("worker yield");
        let DriverStep::YieldWorker { envelope, .. } = step else {
            panic!("accepted first frame must yield worker control before the rejection drains")
        };
        envelope.reject(crate::HostError::Closed);
        mailbox
            .signal_reader_terminal(ReaderTerminal::Eof)
            .expect("reader eof");

        driver
            .run_next(mailbox.as_ref())
            .await
            .expect("reader eof is pending");
        clock.set(100 + LIMITS.deadlines_ms.tree_termination as i64);
        assert_eq!(
            driver.run_next(mailbox.as_ref()).await,
            Err(DriverError::TeardownRequired(TeardownCause::ReaderEof))
        );
        assert_eq!(driver.teardown_cause(), Some(TeardownCause::ReaderEof));
        assert_eq!(driver.transport.closes, 1);
        assert_eq!(control.lock().expect("control").requested.len(), 1);
    });
}

#[test]
fn operation_deadline_wakes_driver_without_an_incoming_message() {
    runtime().block_on(async {
        let (mut driver, _, _, control) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        driver.clock = Arc::new(SystemDriverClock);
        let deadline = driver.clock.now_millis().saturating_add(20);

        let progress = driver
            .run_next_step_until(&mailbox, Some(deadline))
            .await
            .expect("deadline wake");
        assert!(matches!(
            progress,
            DriverStep::Progress(progress) if progress == DriverProgress::default()
        ));
        assert_eq!(driver.teardown_cause(), None);
        assert!(control.lock().expect("control").requested.is_empty());
        assert_eq!(driver.transport.closes, 0);
    });
}

#[test]
fn driver_data_message_limit_plus_one_preserves_the_additional_cancel_reserve() {
    let mailbox = DriverMailbox::new().expect("mailbox");
    let data_limit = LIMITS.queues.driver_data_messages;
    for _ in 0..data_limit {
        mailbox.try_push_chunk(vec![b'x']).expect("within bound");
    }
    assert_eq!(mailbox.try_push_chunk(vec![b'x']), Err(MailboxError::Full));
    mailbox
        .submit_cancel(cancel("one", "message-one"), 10)
        .expect("reserved cancel");
    let clock = FakeClock::default();
    assert!(matches!(
        mailbox.wait_next_until(None, &clock).expect("control pop"),
        Some(ControlMessage::Cancel(_))
    ));
}

#[test]
fn driver_data_byte_limit_accepts_exact_and_rejects_plus_one_without_mutation() {
    let exact = DriverMailbox::new().expect("mailbox");
    for _ in 0..LIMITS.queues.driver_data_messages {
        exact
            .try_push_chunk(vec![b'x'; 8 * 1024])
            .expect("exact data bytes");
    }
    assert_eq!(
        exact.retained_usage().0,
        (
            LIMITS.queues.driver_data_messages as usize,
            LIMITS.queues.driver_data_bytes as usize
        )
    );

    let plus_one = DriverMailbox::new().expect("mailbox");
    for _ in 0..LIMITS.queues.driver_data_messages - 1 {
        plus_one
            .try_push_chunk(vec![b'x'; 8 * 1024])
            .expect("within byte bound");
    }
    let before = plus_one.retained_usage();
    assert!(matches!(
        plus_one.submit_prompt(
            sage_acp_core::Prompt::new("prompt", "p".repeat(8_192)).unwrap(),
            RequiredText::new("message", "m").unwrap(),
        ),
        Err(MailboxError::Full)
    ));
    assert_eq!(plus_one.retained_usage(), before);
    plus_one
        .submit_cancel(cancel("one", "message-one"), 10)
        .expect("additional control reserve");
}

#[test]
fn zero_bytes_remains_retryable_but_first_delivery_unknown_latches_once() {
    runtime().block_on(async {
        let outcomes = VecDeque::from([
            FrameWriteOutcome::ZeroByteFailure,
            FrameWriteOutcome::DeliveryUnknown { bytes_written: 3 },
        ]);
        let (mut driver, _, _, control) = build_driver(Vec::new(), outcomes);
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .submit_cancel(cancel("one", "message-one"), 1)
            .expect("cancel");
        let first = driver.run_next(&mailbox).await.expect("known zero");
        assert_eq!(first.zero_byte_failures, 1);
        assert_eq!(driver.first_delivery_unknown(), None);

        mailbox
            .submit_cancel(cancel("one", "message-one"), 2)
            .expect("cancel");
        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(
                TeardownCause::DeliveryUnknown
            ))
        );
        assert_eq!(
            driver.first_delivery_unknown(),
            Some(FirstDeliveryUnknown {
                source: DispatchSource::Cancel
            })
        );
        assert_eq!(
            driver.transport.writes, 2,
            "driver never replays unknown bytes"
        );
        assert_eq!(control.lock().expect("control").requested.len(), 1);
        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(
                TeardownCause::DeliveryUnknown
            ))
        );
    });
}

#[test]
fn prompt_dispatch_validates_turn_intent_and_reports_exact_write_outcome() {
    let (mut complete, shared, _, _) =
        build_driver(Vec::new(), VecDeque::from([FrameWriteOutcome::Complete]));
    let progress = complete
        .dispatch_prompt(
            sage_acp_core::Prompt::new("prompt", "hello").expect("prompt"),
            RequiredText::new("message", "message-one").expect("message"),
        )
        .expect("written prompt");
    assert_eq!(progress.written_frames, 1);
    assert_eq!(shared.0.lock().expect("shared").commands, ["prompt"]);

    let (mut foreign, shared, _, _) = build_driver(Vec::new(), VecDeque::new());
    assert_eq!(
        foreign.dispatch_prompt(
            sage_acp_core::Prompt::new("prompt", "hello").expect("prompt"),
            RequiredText::new("message", "foreign-message").expect("message"),
        ),
        Err(DriverError::RejectedIntent)
    );
    assert!(shared.0.lock().expect("shared").commands.is_empty());

    let (mut unknown, _, _, control) = build_driver(
        Vec::new(),
        VecDeque::from([FrameWriteOutcome::DeliveryUnknown { bytes_written: 2 }]),
    );
    assert_eq!(
        unknown.dispatch_prompt(
            sage_acp_core::Prompt::new("prompt", "hello").expect("prompt"),
            RequiredText::new("message", "message-one").expect("message"),
        ),
        Err(DriverError::TeardownRequired(
            TeardownCause::DeliveryUnknown
        ))
    );
    assert_eq!(
        unknown.first_delivery_unknown(),
        Some(FirstDeliveryUnknown {
            source: DispatchSource::Prompt
        })
    );
    assert_eq!(control.lock().expect("control").requested.len(), 1);
}

#[test]
fn signed_out_prompt_refusal_does_not_teardown_the_driver() {
    let (mut driver, shared, _, control) = build_driver(Vec::new(), VecDeque::new());
    shared.0.lock().expect("shared").command_error = Some(AdapterRuntimeError::SignInRequired);

    assert_eq!(
        driver.dispatch_prompt(
            sage_acp_core::Prompt::new("prompt", "hello").expect("prompt"),
            RequiredText::new("message", "message-one").expect("message"),
        ),
        Err(DriverError::Refused(NonfatalRefusal::SignIn))
    );
    assert_eq!(driver.teardown_cause(), None);
    assert!(control.lock().expect("control").requested.is_empty());
    assert_eq!(driver.transport.closes, 0);
}

#[test]
fn prompt_crosses_the_bounded_driver_mailbox_and_returns_exact_write_evidence() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) =
            build_driver(Vec::new(), VecDeque::from([FrameWriteOutcome::Complete]));
        let mailbox = DriverMailbox::new().expect("mailbox");
        let response = mailbox
            .submit_prompt(
                sage_acp_core::Prompt::new("prompt", "hello").expect("prompt"),
                RequiredText::new("message", "message-one").expect("message"),
            )
            .expect("bounded prompt");

        driver.run_next(&mailbox).await.expect("mailbox dispatch");
        let progress = response.recv().expect("driver response").expect("write");

        assert_eq!(progress.written_frames, 1);
        assert_eq!(shared.0.lock().expect("shared").commands, ["prompt"]);
    });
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

fn first_permission_request_id(shared: &Shared) -> SageServerRequestId {
    shared
        .0
        .lock()
        .expect("shared")
        .durable
        .iter()
        .flatten()
        .find_map(|event| match event {
            DurableAdapterEvent::PermissionRequest { intent, .. } => {
                Some(intent.request_id.clone())
            }
            _ => None,
        })
        .expect("durable scoped permission request")
}

fn harness_exited_outcome(code: i32) -> Option<sage_acp_protocol::lifecycle::TurnTerminalOutcome> {
    Some(sage_acp_protocol::lifecycle::TurnTerminalOutcome {
        reason: sage_acp_protocol::lifecycle::TurnTerminalReason::HarnessExited,
        message: Some(format!("harness process exited with code {code}")),
        remediation: None,
        resets_at_ms: None,
    })
}

fn delivery_unknown(bytes_written: usize) -> VecDeque<FrameWriteOutcome> {
    VecDeque::from([FrameWriteOutcome::DeliveryUnknown { bytes_written }])
}

#[test]
fn permission_write_settles_the_durable_decision() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver(
            vec![owned(vec![permission_request_event()])],
            VecDeque::from([FrameWriteOutcome::Complete]),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .try_push_chunk(b"{}\n".to_vec())
            .expect("permission ingress");
        driver
            .run_next(&mailbox)
            .await
            .expect("permission journaled");

        let request_id = first_permission_request_id(&shared);

        driver
            .resolve_permission(&request_id, PermissionDecision::AllowOnce)
            .await
            .expect("allow written");

        let state = shared.0.lock().expect("shared");
        assert_eq!(
            state.permission_states,
            [
                ServerRequestState::AllowCommitted,
                ServerRequestState::ResponseQueued,
                ServerRequestState::ResolvedAllowed,
            ]
        );
        assert!(state.commands.contains(&"permission"));
    });
}

#[test]
fn a_turn_that_only_waited_on_an_approval_ends_once_its_answer_is_written() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver(
            vec![owned(vec![permission_request_event()])],
            VecDeque::from([FrameWriteOutcome::Complete]),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .try_push_chunk(b"{}\n".to_vec())
            .expect("permission ingress");
        driver
            .run_next(&mailbox)
            .await
            .expect("permission journaled");
        let request_id = first_permission_request_id(&shared);
        shared.0.lock().expect("shared").delivered = Some(owned(vec![terminal(
            identity_one("end"),
            TurnState::Completed,
        )]));

        driver
            .resolve_permission(&request_id, PermissionDecision::AllowOnce)
            .await
            .expect("allow written");

        let state = shared.0.lock().expect("shared");
        assert!(state.delivered.is_none(), "the written answer was reported");
        assert!(state.durable.iter().flatten().any(|event| matches!(
            event,
            DurableAdapterEvent::Turn { state, .. } if state.is_terminal()
        )));
    });
}

#[test]
fn an_answer_to_a_request_the_agent_already_closed_is_reported_as_not_sent() {
    runtime().block_on(async {
        let closed = AdapterEvent::PermissionResolved {
            turn_id: identity_one("turn-envelope"),
            external_request_id: ExternalId::new("permissionRequest", "request-allow")
                .expect("request"),
            state: ServerRequestState::Cancelled,
        };
        let (mut driver, shared, _, _) = build_driver(
            vec![owned(vec![permission_request_event()]), owned(vec![closed])],
            VecDeque::new(),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .try_push_chunk(b"{}\n{}\n".to_vec())
            .expect("permission ingress");
        driver.run_next(&mailbox).await.expect("ingress journaled");

        let request_id = first_permission_request_id(&shared);
        assert_eq!(
            driver
                .resolve_permission(&request_id, PermissionDecision::AllowOnce)
                .await,
            Err(DriverError::PermissionWithdrawn)
        );
        assert_eq!(driver.teardown_cause(), None, "the session goes on");
        assert!(
            !shared
                .0
                .lock()
                .expect("shared")
                .commands
                .contains(&"permission")
        );
    });
}

#[test]
fn raw_external_permission_id_tears_down_without_writing_a_decision() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver(
            vec![owned(vec![permission_request_event()])],
            VecDeque::from([FrameWriteOutcome::Complete]),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .try_push_chunk(b"{}\n".to_vec())
            .expect("permission ingress");
        driver
            .run_next(&mailbox)
            .await
            .expect("permission journaled");

        let raw = SageServerRequestId::parse("request-allow").expect("raw external ID");
        assert_eq!(
            driver
                .resolve_permission(&raw, PermissionDecision::AllowOnce)
                .await,
            Err(DriverError::TeardownRequired(TeardownCause::PumpFailure))
        );
        assert_eq!(driver.teardown_cause(), Some(TeardownCause::PumpFailure));
        let state = shared.0.lock().expect("shared");
        assert!(state.permission_states.is_empty());
        assert!(!state.commands.contains(&"permission"));
    });
}

#[test]
fn worker_control_yields_between_two_decoded_frames_before_the_second_frame() {
    runtime().block_on(async {
        let batches = vec![
            owned(vec![item(identity_one("item-one"))]),
            owned(vec![item(identity_one("item-two"))]),
        ];
        let (mut driver, shared, _, _) = build_driver(batches, VecDeque::new());
        let mailbox = Arc::new(DriverMailbox::new().expect("mailbox"));
        shared.0.lock().unwrap().worker_observation = Some(Arc::clone(&mailbox));
        mailbox
            .try_push_chunk(b"{}\n{}\n".to_vec())
            .expect("two frames");

        let yielded = driver.run_next_step(&mailbox).await.unwrap();
        let DriverStep::YieldWorker { progress, envelope } = yielded else {
            panic!("worker control must yield the live driver");
        };
        assert_eq!(progress.accepted_frames, 1);
        assert_eq!(
            shared.0.lock().unwrap().batches.len(),
            1,
            "the second decoded frame stays buffered"
        );
        envelope.respond(Ok(WorkerReply::Unit));
        shared
            .0
            .lock()
            .unwrap()
            .worker_response
            .take()
            .unwrap()
            .recv()
            .unwrap()
            .unwrap();

        let resumed = driver.resume_after_worker_control(&mailbox).await.unwrap();
        let DriverStep::Progress(progress) = resumed else {
            panic!("the same driver resumes its retained decoder");
        };
        assert_eq!(progress.accepted_frames, 1);
        assert!(shared.0.lock().unwrap().batches.is_empty());
    });
}

#[test]
fn malformed_pump_input_process_exit_and_mandatory_failure_all_request_teardown() {
    runtime().block_on(async {
        let (mut malformed, _, _, _) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox.try_push_chunk(b"{]\n".to_vec()).expect("chunk");
        assert_eq!(
            malformed.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(
                TeardownCause::ProtocolFailure
            ))
        );
        assert_eq!(
            malformed.terminal_outcome(),
            Some(sage_acp_protocol::lifecycle::TurnTerminalOutcome {
                reason: sage_acp_protocol::lifecycle::TurnTerminalReason::ProtocolError,
                message: Some(
                    "harness sent a malformed protocol frame: invalid JSON syntax".to_owned()
                ),
                remediation: Some(
                    "Retry the turn; if it repeats, check the harness version.".to_owned(),
                ),
                resets_at_ms: None,
            })
        );

        let (mut exited, _shared, _, _) = build_driver(
            vec![owned(vec![item(identity_one("must-not-run"))])],
            VecDeque::new(),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        mailbox
            .signal_reader_terminal(ReaderTerminal::Eof)
            .expect("eof");
        assert_eq!(
            drive_to_teardown(&mut exited, &mailbox).await,
            DriverError::TeardownRequired(TeardownCause::ProcessExit)
        );
        assert_eq!(
            exited.terminal_outcome(),
            Some(sage_acp_protocol::lifecycle::TurnTerminalOutcome {
                reason: sage_acp_protocol::lifecycle::TurnTerminalReason::HarnessExited,
                message: Some("harness process exited with code 17".to_owned()),
                remediation: None,
                resets_at_ms: None,
            })
        );

        let (mut mandatory, shared, _, control) = build_driver(Vec::new(), VecDeque::new());
        shared.0.lock().expect("shared").ingest_error =
            Some(AdapterRuntimeError::MandatoryDenyTeardown);
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox.try_push_chunk(b"{}\n".to_vec()).expect("data");
        assert_eq!(
            mandatory.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(
                TeardownCause::MandatoryDenyFailure
            ))
        );
        assert_eq!(
            control.lock().expect("control").requested,
            [TreeExit::ProtocolFailure]
        );

        let (mut joined, shared, _, _) = build_driver(Vec::new(), VecDeque::new());
        shared.0.lock().expect("shared").ingest_error =
            Some(AdapterRuntimeError::HarnessTurnRefused);
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox.try_push_chunk(b"{}\n".to_vec()).expect("data");
        let _ = joined.run_next(&mailbox).await;
        assert_eq!(
            joined
                .terminal_outcome()
                .and_then(|outcome| outcome.message),
            Some(crate::adapter_pump::JOINED_TURN_REFUSED.to_owned()),
            "a prompt the harness took into its own Turn is to be sent again"
        );
    });
}

#[test]
fn refused_protocol_version_reports_the_exact_observed_value() {
    let (mut driver, _, _, _) = build_driver(Vec::new(), VecDeque::new());
    driver.state = DriverState::TeardownRequired(TeardownCause::RefusedVersion {
        observed: RequiredText::new("protocolVersion", "acp-9").expect("version"),
    });

    assert_eq!(
        driver.terminal_outcome(),
        Some(sage_acp_protocol::lifecycle::TurnTerminalOutcome {
            reason: sage_acp_protocol::lifecycle::TurnTerminalReason::RefusedVersion,
            message: Some(
                "harness reported protocol version acp-9, which Sage has not characterised"
                    .to_owned(),
            ),
            remediation: None,
            resets_at_ms: None,
        })
    );
}

#[test]
fn process_exit_does_not_outrank_queued_stdout() {
    let mailbox = DriverMailbox::new().expect("mailbox");
    mailbox
        .try_push_chunk(b"{\"result\":\"interrupted\"}\n".to_vec())
        .expect("chunk");
    mailbox
        .signal_process_exit(TreeExit::Exited { code: Some(17) })
        .expect("exit");
    let message = mailbox
        .wait_next_until(None, &SystemDriverClock)
        .expect("pop")
        .expect("stdout first");
    assert!(
        matches!(message, ControlMessage::StdoutChunk(_)),
        "queued stdout must commit before ProcessExit"
    );
}

#[test]
fn process_exit_admits_stdout_the_reader_has_not_delivered_yet() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver(
            vec![owned(vec![item(identity_one("late-observation"))])],
            VecDeque::new(),
        );
        let mailbox = Arc::new(DriverMailbox::new().expect("mailbox"));
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        let reader = Arc::clone(&mailbox);
        let delivered = thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(100));
            reader
                .push_chunk_blocking(b"{}\n".to_vec())
                .expect("late chunk");
            reader
                .signal_reader_terminal(ReaderTerminal::Eof)
                .expect("eof");
        });

        let observed = drive_to_teardown(&mut driver, mailbox.as_ref()).await;
        delivered.join().expect("reader thread");

        assert_eq!(
            observed,
            DriverError::TeardownRequired(TeardownCause::ProcessExit)
        );
        assert!(
            shared.0.lock().expect("shared").batches.is_empty(),
            "late reader stdout must be ingested before the ProcessExit latch"
        );
        assert!(
            !shared.0.lock().expect("shared").durable.is_empty(),
            "the late observation must be durable before teardown"
        );
        assert_eq!(driver.terminal_outcome(), harness_exited_outcome(17));
    });
}

#[test]
fn reader_eof_processed_before_watcher_exit_preserves_the_observed_exit_code() {
    runtime().block_on(async {
        let (mut driver, _, _, _) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_reader_terminal(ReaderTerminal::Eof)
            .expect("eof");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Ok(DriverProgress::default())
        );
        assert!(driver.teardown_cause().is_none());
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit))
        );
        assert_eq!(driver.terminal_outcome(), harness_exited_outcome(17));
    });
}

#[test]
fn reader_eof_without_watcher_exit_latches_at_the_cleanup_deadline() {
    runtime().block_on(async {
        let (mut driver, _, clock, control) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_reader_terminal(ReaderTerminal::Eof)
            .expect("eof");

        driver.run_next(&mailbox).await.expect("eof is pending");
        clock.set(100 + LIMITS.deadlines_ms.tree_termination as i64);

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(TeardownCause::ReaderEof))
        );
        assert_eq!(
            control.lock().expect("control").requested,
            [TreeExit::Exited { code: None }]
        );
    });
}

#[test]
fn pending_process_exit_latches_on_the_absolute_cleanup_deadline_without_eof() {
    runtime().block_on(async {
        let (mut driver, _, clock, control) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");

        driver.run_next(&mailbox).await.expect("exit is pending");
        clock.set(100 + LIMITS.deadlines_ms.tree_termination as i64);
        mailbox
            .submit_cancel(
                cancel("one", "message-one"),
                LIMITS.deadlines_ms.cancel_dispatch,
            )
            .expect("cancel");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit))
        );
        assert_eq!(
            control.lock().expect("control").requested,
            [TreeExit::Exited { code: Some(17) }]
        );
    });
}

#[test]
fn cancel_after_process_exit_never_writes_to_dead_stdin() {
    runtime().block_on(async {
        let (mut driver, _, _, _) = build_driver(Vec::new(), delivery_unknown(2));
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        driver.run_next(&mailbox).await.expect("exit is pending");
        mailbox
            .submit_cancel(
                cancel("one", "message-one"),
                LIMITS.deadlines_ms.cancel_dispatch,
            )
            .expect("cancel");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit))
        );
        assert_eq!(driver.first_delivery_unknown(), None);
        assert_eq!(driver.terminal_outcome(), harness_exited_outcome(17));
    });
}

#[test]
fn urgent_cancel_after_process_exit_never_writes_to_dead_stdin() {
    runtime().block_on(async {
        let (mut driver, _, _, _) = build_driver(Vec::new(), delivery_unknown(2));
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        mailbox
            .submit_cancel(
                cancel("one", "message-one"),
                LIMITS.deadlines_ms.cancel_dispatch,
            )
            .expect("cancel");

        let Err(observed) = driver.resume_after_worker_control(&mailbox).await else {
            panic!("urgent cancel after exit must not proceed");
        };
        assert_eq!(
            observed,
            DriverError::TeardownRequired(TeardownCause::ProcessExit)
        );
        assert_eq!(driver.first_delivery_unknown(), None);
    });
}

#[test]
fn reader_terminal_is_never_delivered_on_the_urgent_control_lane() {
    let mailbox = DriverMailbox::new().expect("mailbox");
    mailbox
        .signal_process_exit(TreeExit::Exited { code: Some(17) })
        .expect("exit");
    mailbox
        .signal_reader_terminal(ReaderTerminal::Eof)
        .expect("eof");

    let mut urgent = Vec::new();
    while let Some(control) = mailbox.try_pop_control() {
        urgent.push(control);
    }
    assert!(
        urgent
            .iter()
            .all(|control| matches!(control, ControlMessage::ProcessExit(_))),
        "reader terminals stay ordered behind stdout and never preempt as urgent control"
    );
    assert!(matches!(
        mailbox
            .wait_next_until(None, &SystemDriverClock)
            .expect("pop")
            .expect("terminal"),
        ControlMessage::ReaderTerminal(ReaderTerminal::Eof)
    ));
}

#[test]
fn prepared_write_prompt_is_refused_after_process_exit() {
    runtime().block_on(async {
        let (mut driver, _, _, _) = build_driver(Vec::new(), delivery_unknown(2));
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        driver.run_next(&mailbox).await.expect("exit is pending");

        assert_eq!(
            driver.dispatch_prompt(
                sage_acp_core::Prompt::new("prompt", "hello").expect("prompt"),
                RequiredText::new("message", "message-one").expect("message"),
            ),
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit))
        );
        assert_eq!(driver.first_delivery_unknown(), None);
    });
}

#[test]
fn recorded_process_exit_requests_tree_termination_with_the_observed_code() {
    runtime().block_on(async {
        let (mut driver, _, clock, control) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");

        driver.run_next(&mailbox).await.expect("exit is pending");
        assert_eq!(
            control.lock().expect("control").requested,
            [TreeExit::Exited { code: Some(17) }]
        );

        clock.set(100 + LIMITS.deadlines_ms.tree_termination as i64);
        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit))
        );
        assert_eq!(
            control.lock().expect("control").requested,
            [TreeExit::Exited { code: Some(17) }]
        );
    });
}

#[test]
fn due_process_exit_settles_before_a_failing_deferred_flush() {
    runtime().block_on(async {
        let (mut driver, shared, clock, _) = build_driver(
            vec![owned(vec![item(identity_one("deferred-observation"))])],
            VecDeque::new(),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox.try_push_chunk(b"{}\n".to_vec()).expect("chunk");
        driver.run_next(&mailbox).await.expect("deferred frame");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        driver.run_next(&mailbox).await.expect("exit is pending");

        shared.0.lock().expect("shared").commit_error = Some(PumpJournalError::CommitUnknown);
        clock.set(100 + LIMITS.deadlines_ms.tree_termination as i64);

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit))
        );
    });
}

#[test]
fn final_drain_failure_cannot_replace_the_known_process_exit() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver(
            vec![owned(vec![item(identity_one("last-observation"))])],
            VecDeque::new(),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        driver.run_next(&mailbox).await.expect("exit is pending");
        mailbox.try_push_chunk(b"{}\n".to_vec()).expect("chunk");
        driver.run_next(&mailbox).await.expect("late chunk");
        shared.0.lock().expect("shared").commit_error = Some(PumpJournalError::CommitUnknown);
        mailbox
            .signal_reader_terminal(ReaderTerminal::Eof)
            .expect("eof");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit))
        );
        assert_eq!(driver.terminal_outcome(), harness_exited_outcome(17));
    });
}

#[test]
fn delivery_unknown_after_process_exit_keeps_the_durable_harness_exited_reason() {
    runtime().block_on(async {
        let batch = AdapterBatch::new(
            vec![item(identity_one("last-observation"))],
            vec![AdapterEgress::new(
                OutboundFrame::new(br#"{"ack":true}"#.to_vec()).expect("frame"),
                EgressToken::protocol_notification(),
            )],
        )
        .expect("batch");
        let (mut driver, _, _, _) = build_driver(
            vec![batch],
            VecDeque::from([FrameWriteOutcome::DeliveryUnknown { bytes_written: 1 }]),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        driver.run_next(&mailbox).await.expect("exit is pending");
        mailbox.try_push_chunk(b"{}\n".to_vec()).expect("chunk");

        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit))
        );
        assert_eq!(driver.terminal_outcome(), harness_exited_outcome(17));
    });
}

#[test]
fn failed_immediate_termination_retries_and_reports_the_failure_with_the_exit_detail() {
    runtime().block_on(async {
        let (mut driver, _, clock, control) = build_driver(Vec::new(), VecDeque::new());
        control.lock().expect("control").termination_error = true;
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        driver.run_next(&mailbox).await.expect("exit is pending");
        clock.set(100 + LIMITS.deadlines_ms.tree_termination as i64);

        assert_eq!(driver.run_next(&mailbox).await, Err(DriverError::Tree));
        assert_eq!(
            control.lock().expect("control").requested,
            [
                TreeExit::Exited { code: Some(17) },
                TreeExit::Exited { code: Some(17) }
            ]
        );
        assert_eq!(driver.terminal_outcome(), harness_exited_outcome(17));
    });
}

#[test]
fn close_session_after_process_exit_never_writes_to_dead_stdin() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver(Vec::new(), delivery_unknown(2));
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        driver.run_next(&mailbox).await.expect("exit is pending");

        assert_eq!(
            driver.dispatch_close_session(),
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit))
        );
        assert_eq!(driver.first_delivery_unknown(), None);
        assert!(shared.0.lock().expect("shared").commands.is_empty());
        assert_eq!(driver.terminal_outcome(), harness_exited_outcome(17));
    });
}

#[test]
fn permission_resolution_after_process_exit_never_writes_to_dead_stdin() {
    runtime().block_on(async {
        let (mut driver, _, _, _) = build_driver(
            vec![owned(vec![permission_request_event()])],
            delivery_unknown(2),
        );
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .try_push_chunk(b"{}\n".to_vec())
            .expect("permission ingress");
        driver
            .run_next(&mailbox)
            .await
            .expect("permission journaled");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        driver.run_next(&mailbox).await.expect("exit is pending");

        assert_eq!(
            driver
                .resolve_permission(
                    &SageServerRequestId::parse("request-allow").expect("request"),
                    PermissionDecision::AllowOnce,
                )
                .await,
            Err(DriverError::TeardownRequired(TeardownCause::ProcessExit))
        );
        assert_eq!(driver.first_delivery_unknown(), None);
        assert_eq!(driver.terminal_outcome(), harness_exited_outcome(17));
    });
}

#[test]
fn process_exit_does_not_starve_later_worker_control() {
    let mailbox = DriverMailbox::new().expect("mailbox");
    mailbox
        .signal_process_exit(TreeExit::Exited { code: Some(17) })
        .expect("exit");
    let _shutdown = mailbox
        .submit_worker(WorkerCommand::Shutdown)
        .expect("shutdown");
    let message = mailbox
        .wait_control_until(None, &SystemDriverClock)
        .expect("pop")
        .expect("worker first");
    assert!(
        matches!(message, ControlMessage::Worker(_)),
        "ProcessExit must not hide Shutdown on the control lane"
    );
}

#[test]
fn exact_owner_epoch_and_old_turn_cancel_are_rejected_without_touching_new_turn() {
    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        let mut foreign = cancel("one", "message-one");
        foreign.session_id = SageAgentSessionId::parse("session-foreign").expect("foreign");
        mailbox.submit_cancel(foreign, 1).expect("foreign");
        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::IdentityMismatch)
        );
        mailbox
            .submit_cancel(cancel("foreign", "message-one"), 2)
            .expect("old turn");
        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::RejectedIntent)
        );
        assert!(shared.0.lock().expect("shared").commands.is_empty());
    });
}

#[test]
fn one_live_adapter_and_tree_are_rebound_for_two_sequential_turns() {
    runtime().block_on(async {
        let batches = vec![
            owned(vec![terminal(
                identity_one("terminal-one"),
                TurnState::Completed,
            )]),
            owned(vec![terminal(
                identity_one("old-late"),
                TurnState::Completed,
            )]),
            owned(vec![terminal(
                identity_two("terminal-two"),
                TurnState::Completed,
            )]),
        ];
        let (mut driver, shared, _, _) = build_driver(batches, VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox.try_push_chunk(b"{}\n".to_vec()).expect("turn one");
        driver.run_next(&mailbox).await.expect("turn one terminal");
        let completed = match driver.try_complete_turn(&mailbox) {
            Ok(completed) => completed,
            Err(_) => panic!("completion handback"),
        };
        assert_eq!(completed.terminal_cursor().turn_id(), &turn("one"));
        assert_eq!(completed.terminal_cursor().state(), TurnState::Completed);
        let mut driver =
            match completed.bind_turn(active_turn("two", "external-turn-two", "message-two")) {
                Ok(driver) => driver,
                Err(_) => panic!("same adapter rebound"),
            };

        mailbox
            .submit_cancel(cancel("one", "message-one"), 1)
            .expect("old cancel");
        assert_eq!(
            driver.run_next(&mailbox).await,
            Err(DriverError::RejectedIntent)
        );
        mailbox
            .try_push_chunk(b"{}\n{}\n".to_vec())
            .expect("late old plus exact new");
        driver.run_next(&mailbox).await.expect("turn two terminal");

        let state = shared.0.lock().expect("shared");
        assert_eq!(state.rebound_turns, [turn("two")]);
        assert_eq!(state.commands.len(), 0, "old cancel never reached adapter");
        assert_eq!(state.durable.len(), 2);
        let scopes = state
            .durable
            .iter()
            .flat_map(|batch| batch.iter())
            .filter_map(|event| match event {
                DurableAdapterEvent::Turn { scope, .. } => Some(scope.turn_id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(scopes, [turn("one"), turn("two")]);
    });
}

#[test]
fn the_next_turn_binds_while_a_background_read_is_half_answered() {
    runtime().block_on(async {
        let batches = vec![
            owned(vec![terminal(
                identity_one("terminal-one"),
                TurnState::Completed,
            )]),
            owned(vec![AdapterEvent::IgnoredLate]),
            owned(vec![terminal(
                identity_two("terminal-two"),
                TurnState::Completed,
            )]),
        ];
        let (mut driver, shared, _, _) = build_driver(batches, VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox.try_push_chunk(b"{}\n".to_vec()).expect("turn one");
        driver.run_next(&mailbox).await.expect("turn one terminal");
        let Ok(mut completed) = driver.try_complete_turn(&mailbox) else {
            panic!("completion handback");
        };
        shared.0.lock().expect("shared").native_rpc_pending = true;
        completed
            .completed
            .accept_idle_stdout_chunk(b"{", 1, &mut completed.transport)
            .await
            .expect("half a reply");

        let Ok(mut driver) =
            completed.bind_turn(active_turn("two", "external-turn-two", "message-two"))
        else {
            panic!("the next turn was refused");
        };
        mailbox
            .try_push_chunk(b"}\n{}\n".to_vec())
            .expect("the other half and turn two");
        driver.run_next(&mailbox).await.expect("turn two terminal");
        assert_eq!(shared.0.lock().expect("shared").durable.len(), 2);
    });
}

#[test]
fn zero_process_handoff_never_releases_without_convergence_proof() {
    runtime().block_on(async {
        let (mut driver, _, _, control) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .signal_process_exit(TreeExit::Exited { code: Some(17) })
            .expect("exit");
        mailbox
            .signal_reader_terminal(ReaderTerminal::Eof)
            .expect("eof");
        drive_to_teardown(&mut driver, &mailbox).await;
        assert!(matches!(
            driver.take_zero_process_handoff(),
            Err(DriverError::Tree)
        ));
        assert_eq!(control.lock().expect("control").waits, 1);
        control.lock().expect("control").zero = true;
        let handoff = driver
            .take_zero_process_handoff()
            .expect("exact zero proof");
        assert_eq!(handoff.proof, 7);
        assert_eq!(handoff.lease.runtime_owner(), &owner());
        assert!(matches!(
            driver.take_zero_process_handoff(),
            Err(DriverError::Tree)
        ));
    });
}

struct ScriptStdout {
    chunks: VecDeque<Result<Vec<u8>, LaunchError>>,
}

impl BlockingStdout for ScriptStdout {
    fn read_chunk(&mut self, target: &mut [u8]) -> Result<usize, LaunchError> {
        match self.chunks.pop_front() {
            Some(Ok(chunk)) => {
                target[..chunk.len()].copy_from_slice(&chunk);
                Ok(chunk.len())
            }
            Some(Err(error)) => Err(error),
            None => Ok(0),
        }
    }
}

#[test]
fn sole_blocking_reader_preserves_raw_chunk_order_before_eof() {
    let mailbox = DriverMailbox::new().expect("mailbox");
    BlockingStdoutReader::new(ScriptStdout {
        chunks: VecDeque::from([Ok(b"fir".to_vec()), Ok(b"st\nsecond\n".to_vec())]),
    })
    .run(&mailbox);
    let clock = FakeClock::default();
    for expected in [b"fir".as_slice(), b"st\nsecond\n".as_slice()] {
        match mailbox
            .wait_next_until(None, &clock)
            .expect("reader message")
        {
            Some(ControlMessage::StdoutChunk(chunk)) => assert_eq!(chunk, expected),
            _ => panic!("expected ordered raw chunk"),
        }
    }
    assert!(matches!(
        mailbox
            .wait_next_until(None, &clock)
            .expect("reader terminal"),
        Some(ControlMessage::ReaderTerminal(ReaderTerminal::Eof))
    ));
}

#[test]
fn passive_root_exit_watcher_signals_without_consuming_zero_proof() {
    let mailbox = DriverMailbox::new().expect("mailbox");
    let control = Arc::new(Mutex::new(ControlState {
        zero: true,
        ..ControlState::default()
    }));
    ProcessExitWatcher::new(FakeControl(Arc::clone(&control))).run(&mailbox);
    assert!(matches!(
        mailbox
            .wait_next_until(None, &FakeClock::default())
            .expect("process exit"),
        Some(ControlMessage::ProcessExit(TreeExit::Exited {
            code: Some(0)
        }))
    ));
    assert_eq!(
        control.lock().expect("control").waits,
        0,
        "root observation must not consume zero-process convergence"
    );
    assert_eq!(control.lock().expect("control").observations, 1);
    assert_eq!(
        control.lock().expect("control").wait_handle_checkpoints,
        ["acp.process_exit_watcher.attached"],
        "the watcher must not re-query a handle after root exit"
    );
}

struct BlockingInput {
    released: Arc<(Mutex<bool>, Condvar)>,
}

impl BlockingStdout for BlockingInput {
    fn read_chunk(&mut self, _: &mut [u8]) -> Result<usize, LaunchError> {
        let (lock, ready) = &*self.released;
        let mut released = lock.lock().expect("release");
        while !*released {
            released = ready.wait(released).expect("wait");
        }
        Ok(0)
    }
}

#[test]
fn blocked_native_read_does_not_block_cancel_control_submission() {
    let mailbox = Arc::new(DriverMailbox::new().expect("mailbox"));
    let released = Arc::new((Mutex::new(false), Condvar::new()));
    let reader_mailbox = Arc::clone(&mailbox);
    let reader_released = Arc::clone(&released);
    let reader = thread::spawn(move || {
        BlockingStdoutReader::new(BlockingInput {
            released: reader_released,
        })
        .run(&reader_mailbox);
    });
    mailbox
        .submit_cancel(cancel("one", "message-one"), 1)
        .expect("cancel does not wait for read");
    assert!(matches!(
        mailbox
            .wait_next_until(None, &FakeClock::default())
            .expect("cancel"),
        Some(ControlMessage::Cancel(_))
    ));
    let (lock, ready) = &*released;
    *lock.lock().expect("release") = true;
    ready.notify_one();
    reader.join().expect("reader join");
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
        project_id: project(),
        chat_id: chat(),
        session_id: session(),
        external_session_id: ExternalId::new("session", "external-session").expect("session"),
        runtime_epoch: RuntimeEpoch::new(7).expect("epoch"),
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
        project_id: project(),
        chat_id: chat(),
        session_id: session(),
        runtime_epoch: RuntimeEpoch::new(7).expect("epoch"),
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
    use sage_acp_protocol::lifecycle::TurnTerminalReason;

    let mapped = [
        TeardownCause::ReaderEof,
        TeardownCause::ReaderIo,
        TeardownCause::ProcessExit,
        TeardownCause::ProtocolFailure,
        TeardownCause::PumpFailure,
        TeardownCause::MandatoryDenyFailure,
        TeardownCause::DeliveryUnknown,
        TeardownCause::HostTermination,
    ]
    .map(TurnTerminalReason::from);
    assert_eq!(
        mapped,
        [
            TurnTerminalReason::HarnessExited,
            TurnTerminalReason::HarnessExited,
            TurnTerminalReason::HarnessExited,
            TurnTerminalReason::ProtocolError,
            TurnTerminalReason::Other,
            TurnTerminalReason::Other,
            TurnTerminalReason::Other,
            TurnTerminalReason::CancelledByUser,
        ]
    );
}

#[test]
fn malformed_and_oversized_frame_teardowns_surface_actionable_redacted_diagnostics() {
    use sage_acp_protocol::lifecycle::{TurnTerminalOutcome, TurnTerminalReason};

    runtime().block_on(async {
        let (mut dup_driver, _, _, _) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .try_push_chunk(b"{\"method\":\"item/completed\",\"id\":1,\"id\":2}\n".to_vec())
            .expect("chunk");
        assert_eq!(
            dup_driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(
                TeardownCause::ProtocolFailure
            ))
        );
        let outcome: TurnTerminalOutcome = dup_driver.terminal_outcome().expect("outcome");
        assert_eq!(outcome.reason, TurnTerminalReason::ProtocolError);
        let msg = outcome.message.expect("message");
        assert!(msg.contains("duplicate JSON object key"), "{msg}");
        assert!(msg.contains("(method: item/completed)"), "{msg}");

        let (mut array_driver, _, _, _) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        let unsafe_line = format!(
            "{{\"method\":\"C:\\\\private\\\\alice\\\\sk-live-secret-99\",\"n\":{}}}\n",
            "9".repeat(70)
        );
        for chunk in unsafe_line.as_bytes().chunks(4096) {
            mailbox.try_push_chunk(chunk.to_vec()).expect("chunk");
        }
        assert_eq!(
            array_driver.run_next(&mailbox).await,
            Err(DriverError::TeardownRequired(
                TeardownCause::ProtocolFailure
            ))
        );
        let msg = array_driver
            .terminal_outcome()
            .and_then(|o| o.message)
            .expect("message");
        assert!(msg.contains("numeric token"), "{msg}");
        assert!(!msg.contains("alice"), "{msg}");
        assert!(!msg.contains("sk-live-secret-99"), "{msg}");

        let (mut oversize_driver, _, _, _) = build_driver(Vec::new(), VecDeque::new());
        let mailbox = DriverMailbox::new().expect("mailbox");
        let prefix = br#"{"method":"huge/frame","blob":""#;
        mailbox.try_push_chunk(prefix.to_vec()).expect("prefix");
        let chunk = vec![b'a'; 8_000];
        let mut pushed = prefix.len();
        let mut hit_teardown = None;
        while pushed <= LIMITS.wire.frame_bytes as usize + 8_192 {
            mailbox.try_push_chunk(chunk.clone()).expect("body chunk");
            pushed += chunk.len();
            if let Err(err) = oversize_driver.run_next(&mailbox).await {
                hit_teardown = Some(err);
                break;
            }
        }
        if hit_teardown.is_none() {
            mailbox
                .try_push_chunk(b"\n".to_vec())
                .expect("truncated newline");
            for _ in 0..2 {
                if let Err(err) = oversize_driver.run_next(&mailbox).await {
                    hit_teardown = Some(err);
                    break;
                }
            }
        }
        assert_eq!(
            hit_teardown,
            Some(DriverError::TeardownRequired(
                TeardownCause::ProtocolFailure
            ))
        );
        let msg = oversize_driver
            .terminal_outcome()
            .and_then(|o| o.message)
            .expect("oversize message");
        assert!(msg.contains("exceeded maximum byte limit"), "{msg}");
        assert!(msg.contains("(method: huge/frame)"), "{msg}");
    });
}

#[test]
fn latch_detailed_emits_one_structured_redacted_tracing_warning() {
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct CaptureVisitor(BTreeMap<String, String>);

    impl tracing::field::Visit for CaptureVisitor {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.0.insert(field.name().to_owned(), format!("{value:?}"));
        }

        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            self.0.insert(field.name().to_owned(), value.to_owned());
        }
    }

    struct CaptureSubscriber(Arc<Mutex<Vec<BTreeMap<String, String>>>>);

    impl tracing::Subscriber for CaptureSubscriber {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            *metadata.level() <= tracing::Level::WARN
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let mut visitor = CaptureVisitor::default();
            event.record(&mut visitor);
            self.0.lock().expect("capture lock").push(visitor.0);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    let events = Arc::new(Mutex::new(Vec::new()));
    let subscriber = CaptureSubscriber(Arc::clone(&events));
    let dispatch = tracing::Dispatch::new(subscriber);
    let _guard = tracing::dispatcher::set_default(&dispatch);

    runtime().block_on(async {
        let (mut driver, shared, _, _) = build_driver(
            vec![owned(vec![item(identity_one("secret-prompt-body"))])],
            VecDeque::new(),
        );
        shared.0.lock().expect("shared").commit_error = Some(PumpJournalError::Rejected(
            crate::JournalRejectReason::Capacity,
        ));
        let mailbox = DriverMailbox::new().expect("mailbox");
        mailbox
            .try_push_chunk(b"{\"secret\":\"sk-live-secret-99\"}\n".to_vec())
            .expect("chunk");
        // Trigger immediate commit rejection on a second frame or explicit flush.
        driver.run_next(&mailbox).await.expect("deferred");
        mailbox
            .signal_reader_terminal(ReaderTerminal::Eof)
            .expect("eof");
        let _ = driver.run_next(&mailbox).await;
    });

    let recorded = events.lock().expect("capture lock");
    let latch_events: Vec<_> = recorded
        .iter()
        .filter(|fields| {
            fields
                .get("message")
                .is_some_and(|m| m.contains("ACP process driver latched teardown"))
        })
        .collect();
    assert_eq!(
        latch_events.len(),
        1,
        "expected exactly one latch event: {recorded:?}"
    );
    let fields = latch_events[0];
    assert_eq!(
        fields.get("teardown_class").map(String::as_str),
        Some("capacity")
    );
    assert_eq!(
        fields.get("teardown_resource").map(String::as_str),
        Some("journal")
    );
    let serialized = format!("{fields:?}");
    assert!(!serialized.contains("sk-live-secret-99"), "{serialized}");
    assert!(!serialized.contains("secret-prompt-body"), "{serialized}");
}
