use std::{
    collections::VecDeque,
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use super::test_support::cancel_dispatch_observation::support::{
    CancelTransport, JournalCleanup as JournalThreadCleanup, mailbox_deadline,
    seed_activated_session,
};
use crate::{
    ActivatedSession, ActivationReceipt, CoordinatorActivationJournal, HostCancelIntent, HostError,
    HostPromptIntent, IdleActivationParts, JournalHandle, LiveRuntimePort, LiveWrite,
    ProjectIntentAuthority, ProjectionMailbox, SendCoordinator, SessionCoordinator,
};
use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterIdentity,
    AdapterRuntimeError, EgressResolution, EgressToken, Frame, FrameWriteOutcome, HarnessAdapter,
    IntentSnapshot, OutboundFrame, Prompt, TreeExit,
    test_support::{
        UnsupportedResources as Mapper, default_capabilities as capabilities, idle_intent_snapshot,
    },
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{
        ClientIntentId, ProjectGeneration, ProjectionRevision, RequiredText, RuntimeEpoch,
        SageAgentSessionId, SageChatId, SageProjectId,
    },
    intent::{CapabilitySnapshotV1, ExternalId},
    lifecycle::{DeliveryState, TurnState, TurnTerminalReason},
    scheduler::{RuntimeOwner, Scheduler},
    session_config::{ConfigId, ConfigIntent, ConfigMutation, ConfigRevision},
};
use sage_acp_store::{
    AcpStore, CloseSessionCommand, DatabaseAcpStore, PrepareTurnCommand, SendObservation,
    SessionMutation, StoreCommit, StoreError, StoreMutation, TurnTerminalReasonProjection,
    load_chat_page,
};
use sage_binding_codex::{CodexRuntime, Platform};
use sage_db::database::Database;
use sage_process::error::LaunchError;

use super::*;

#[path = "first_turn_tests/steer_cancel_tests.rs"]
mod steer_cancel_tests;

#[path = "first_turn_tests/model_catalog_tests.rs"]
mod model_catalog_tests;

#[path = "first_turn_tests/shutdown_stdin_tests.rs"]
mod shutdown_stdin_tests;

#[path = "first_turn_tests/cancel_shutdown_tests.rs"]
mod cancel_shutdown_tests;

#[path = "first_turn_tests/cancel_handoff_tests.rs"]
mod cancel_handoff_tests;

#[path = "first_turn_tests/sign_in_refusal_tests.rs"]
mod sign_in_refusal_tests;

mod close_before_write_tests;
mod multi_turn_lifecycle_tests;
mod pi_question_tests;
mod recovery_lifecycle_tests;
mod write_observation_tests;

use close_before_write_tests::{CloseBeforeWriteCase, close_before_first_write};

struct Authority(IntentSnapshot);

struct MutableAuthority(Arc<Mutex<IntentSnapshot>>);

type Adapter = sage_acp_core::test_support::ScriptedAdapter;
type SequencedAdapter = sage_acp_core::test_support::ScriptedAdapter;
type TestWorkerState = FirstTurnWorkerState<Adapter, Mapper, Transport, NoChildProcessControl>;

fn empty_egress(token: EgressToken) -> AdapterEgress {
    AdapterEgress::new(OutboundFrame::new(b"{}".to_vec()).unwrap(), token)
}

fn first_turn_adapter(
    cancel_count: Arc<AtomicUsize>,
    final_stdout: Option<AdapterIdentity>,
    harness_session: Option<AdapterIdentity>,
) -> Adapter {
    let final_stdout = Arc::new(Mutex::new(final_stdout));
    let config_pending = Arc::new(AtomicBool::new(false));
    let usage_read_pending = Arc::new(AtomicBool::new(false));
    let (cmd_final, ingest_final) = (Arc::clone(&final_stdout), Arc::clone(&final_stdout));
    let (cmd_cancel, decline_cancel) = (Arc::clone(&cancel_count), Arc::clone(&cancel_count));
    let (cfg_read, cfg_write) = (Arc::clone(&config_pending), Arc::clone(&config_pending));
    let (usage_read, usage_write, usage_abandon) = (
        Arc::clone(&usage_read_pending),
        Arc::clone(&usage_read_pending),
        Arc::clone(&usage_read_pending),
    );
    Adapter::new()
        .on_command(move |_, command| {
            let token = match command {
                AdapterCommand::Prompt {
                    client_message_id, ..
                } => {
                    if let Some(identity) = cmd_final.lock().unwrap().as_mut() {
                        identity.turn_client_message_id = Some(client_message_id);
                    }
                    EgressToken::request(1)
                }
                AdapterCommand::Cancel => {
                    cmd_cancel.fetch_add(1, Ordering::SeqCst);
                    EgressToken::cancel_request(1)
                }
                _ => EgressToken::request(1),
            };
            Ok(empty_egress(token))
        })
        .on_ingest(move |frame, _| {
            let method = serde_json::from_slice::<serde_json::Value>(frame.as_bytes())
                .ok()
                .and_then(|v| v.get("method").and_then(|m| m.as_str()).map(str::to_owned));
            match method.as_deref() {
                Some("mcpServer/startupStatus/updated") => {
                    return AdapterBatch::new(vec![AdapterEvent::IgnoredLate], vec![]);
                }
                Some("harness/started") => {
                    let id = harness_session
                        .clone()
                        .ok_or(AdapterRuntimeError::Operation)?;
                    return AdapterBatch::new(vec![AdapterEvent::TurnStarted { id }], vec![]);
                }
                Some("turn/started") => {
                    return AdapterBatch::new(
                        vec![AdapterEvent::Error(
                            sage_acp_protocol::intent::NormalizedPayload::Error {
                                kind: None,
                                code: sage_acp_protocol::contract::SafeText::new(
                                    "code",
                                    "unexpected",
                                )
                                .unwrap(),
                                message: sage_acp_protocol::contract::SafeText::new(
                                    "message",
                                    "unexpected before dispatch",
                                )
                                .unwrap(),
                                retryable: false,
                            },
                        )],
                        vec![],
                    );
                }
                _ => {}
            }
            match ingest_final.lock().unwrap().take() {
                Some(id) => AdapterBatch::new(
                    vec![
                        AdapterEvent::Turn {
                            id: id.clone(),
                            state: TurnState::Running,
                        },
                        AdapterEvent::Turn {
                            id,
                            state: TurnState::Completed,
                        },
                    ],
                    vec![],
                ),
                None => Err(AdapterRuntimeError::Operation),
            }
        })
        .on_decline_turn(move || {
            decline_cancel.fetch_add(1, Ordering::SeqCst);
            Ok(vec![empty_egress(EgressToken::settling())])
        })
        .with_config_pending(move || cfg_read.load(Ordering::SeqCst))
        .with_native_rpc_pending(move || usage_read.load(Ordering::SeqCst))
        .on_read_usage(move || {
            usage_write.store(true, Ordering::SeqCst);
            Ok(empty_egress(EgressToken::request(2)))
        })
        .on_abandon_passive_read(move || usage_abandon.store(false, Ordering::SeqCst))
        .on_configure(move |_| {
            cfg_write.store(true, Ordering::SeqCst);
            Ok(Some(empty_egress(EgressToken::request(1))))
        })
}

fn config_then_late_adapter(mut reject_next: bool) -> Adapter {
    Adapter::new()
        .on_command(|_, _| Err(AdapterRuntimeError::Operation))
        .on_ingest(move |_, _| {
            if std::mem::take(&mut reject_next) {
                return Err(AdapterRuntimeError::ConfigMutationRejected);
            }
            AdapterBatch::new(vec![AdapterEvent::IgnoredLate], vec![])
        })
}

fn sequenced_adapter(
    binding_digest: [u8; 32],
    runtime_epoch: RuntimeEpoch,
    session_id: SageAgentSessionId,
    external_session_id: ExternalId,
    prompt_ids: Arc<Mutex<Vec<String>>>,
    cancel_count: Arc<AtomicUsize>,
    terminal_states: Arc<Mutex<VecDeque<TurnState>>>,
) -> SequencedAdapter {
    let pending_message = Arc::new(Mutex::new(None::<RequiredText<512>>));
    let cmd_pending = Arc::clone(&pending_message);
    let mut next_external_turn = 0u64;
    SequencedAdapter::new()
        .on_command(move |next_request, command| {
            match command {
                AdapterCommand::Prompt {
                    client_message_id, ..
                } => {
                    prompt_ids
                        .lock()
                        .unwrap()
                        .push(client_message_id.as_str().to_owned());
                    *cmd_pending.lock().unwrap() = Some(client_message_id);
                }
                AdapterCommand::Cancel => {
                    cancel_count.fetch_add(1, Ordering::SeqCst);
                }
                _ => {}
            }
            *next_request += 1;
            Ok(empty_egress(EgressToken::request(*next_request)))
        })
        .on_ingest(move |_, _| {
            let message = pending_message
                .lock()
                .unwrap()
                .take()
                .ok_or(AdapterRuntimeError::Operation)?;
            next_external_turn += 1;
            let id = AdapterIdentity {
                binding_digest,
                runtime_epoch,
                session_id: session_id.clone(),
                external_id: external_session_id.clone(),
                turn_id: Some(
                    ExternalId::new(
                        "externalTurn",
                        format!("external-turn-{next_external_turn}"),
                    )
                    .unwrap(),
                ),
                turn_client_message_id: Some(message),
            };
            let terminal = terminal_states
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(TurnState::Completed);
            let mut events = Vec::with_capacity(2);
            if terminal != TurnState::Cancelled {
                events.push(AdapterEvent::Turn {
                    id: id.clone(),
                    state: TurnState::Running,
                });
            }
            events.push(AdapterEvent::Turn {
                id,
                state: terminal,
            });
            AdapterBatch::new(events, Vec::new())
        })
}

struct Transport(Mutex<VecDeque<FrameWriteOutcome>>);

impl sage_acp_core::EgressTransport for Transport {
    fn write(&mut self, _: &OutboundFrame) -> FrameWriteOutcome {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(FrameWriteOutcome::Complete)
    }
}

impl StdinTransport for Transport {
    fn close(&mut self) {}
}

struct NoChildProcessControl {
    zero_checks: Arc<AtomicUsize>,
    harness_error: Option<&'static str>,
}

struct CommitUnknownOnceStore {
    inner: DatabaseAcpStore,
    begin_send: Arc<Mutex<Option<bool>>>,
    adapter_inbound_batch: Arc<Mutex<Option<bool>>>,
    active_turn_lookups: Arc<AtomicUsize>,
}

impl AcpStore for CommitUnknownOnceStore {
    fn commit(&mut self, batch: &[StoreMutation]) -> Result<StoreCommit, StoreError> {
        if matches!(batch, [StoreMutation::LookupActiveTurn(_)]) {
            self.active_turn_lookups.fetch_add(1, Ordering::SeqCst);
        }
        let injection = match batch {
            [StoreMutation::BeginSend(_)] => self.begin_send.lock().unwrap().take(),
            [StoreMutation::AdapterInboundBatch(_)] => {
                self.adapter_inbound_batch.lock().unwrap().take()
            }
            _ => None,
        };
        match injection {
            Some(true) => {
                self.inner.commit(batch)?;
                Err(StoreError::CommitUnknown)
            }
            Some(false) => Err(StoreError::CommitUnknown),
            None => self.inner.commit(batch),
        }
    }
}

#[derive(Default)]
struct DeadlineClock {
    now: AtomicI64,
    advance_after_next_read: Mutex<Option<(Option<Arc<DriverMailbox>>, i64)>>,
    advance_after_read: Mutex<Option<(usize, i64)>>,
    reader_eof_after_read: Mutex<Option<(usize, Arc<DriverMailbox>)>>,
    read_count: AtomicUsize,
    hook_read: AtomicUsize,
    max_reads: AtomicUsize,
}

impl DeadlineClock {
    fn set(&self, value: i64) {
        self.now.store(value, Ordering::SeqCst);
    }

    fn advance_after_next_read_with_process_exit(&self, mailbox: Arc<DriverMailbox>, value: i64) {
        *self.advance_after_next_read.lock().unwrap() = Some((Some(mailbox), value));
    }

    fn advance_after_next_read(&self, value: i64) {
        *self.advance_after_next_read.lock().unwrap() = Some((None, value));
    }

    fn advance_after_read(&self, read: usize, value: i64) {
        *self.advance_after_read.lock().unwrap() = Some((read, value));
    }

    fn reader_eof_after_read(&self, read: usize, mailbox: Arc<DriverMailbox>) {
        *self.reader_eof_after_read.lock().unwrap() = Some((read, mailbox));
    }

    fn fail_after_reads(&self, value: usize) {
        self.max_reads.store(value, Ordering::SeqCst);
    }

    fn hook_read(&self) -> usize {
        self.hook_read.load(Ordering::SeqCst)
    }

    fn read_count(&self) -> usize {
        self.read_count.load(Ordering::SeqCst)
    }
}

impl DriverClock for DeadlineClock {
    fn now_millis(&self) -> i64 {
        let read = self.read_count.fetch_add(1, Ordering::SeqCst) + 1;
        let max_reads = self.max_reads.load(Ordering::SeqCst);
        assert!(
            max_reads == 0 || read <= max_reads,
            "clock read limit exceeded"
        );
        let now = self.now.load(Ordering::SeqCst);
        let reader_eof = self
            .reader_eof_after_read
            .lock()
            .unwrap()
            .take_if(|(target, _)| *target == read)
            .map(|(_, mailbox)| mailbox);
        if let Some(mailbox) = reader_eof {
            mailbox.signal_reader_terminal(ReaderTerminal::Eof).unwrap();
        }
        if let Some((mailbox, next)) = self.advance_after_next_read.lock().unwrap().take() {
            if let Some(mailbox) = mailbox {
                mailbox
                    .signal_process_exit(TreeExit::Exited { code: Some(17) })
                    .unwrap();
            }
            self.set(next);
            self.hook_read.store(read, Ordering::SeqCst);
        }
        let next = self
            .advance_after_read
            .lock()
            .unwrap()
            .take_if(|(target, _)| *target == read)
            .map(|(_, next)| next);
        if let Some(next) = next {
            self.set(next);
            self.hook_read.store(read, Ordering::SeqCst);
        }
        now
    }
}

fn config_mode_intent(owner: RuntimeOwner) -> ConfigIntent {
    ConfigIntent {
        owner,
        expected_config_revision: ConfigRevision::first(),
        mutation: ConfigMutation::Mode(ConfigId::new("mode", "code").unwrap()),
    }
}

fn configured_runner_reaches_reader_eof_deadline(
    state: TestWorkerState,
    context: FirstTurnWorkerContext<Authority>,
    mailbox: Arc<DriverMailbox>,
    owner: RuntimeOwner,
    clock: Arc<DeadlineClock>,
    eof_deadline: i64,
) -> TreeExit {
    let completion_observation = Arc::new(Mutex::new(None));
    let observed = Arc::clone(&completion_observation);
    let response = mailbox
        .submit_worker(WorkerCommand::ConfigureSession {
            intent: config_mode_intent(owner),
            completion: crate::ConfigCompletionSink::new(move |result| {
                *observed.lock().unwrap() = Some(result);
            }),
        })
        .unwrap();
    let reads_before = clock.read_count();
    clock.reader_eof_after_read(reads_before + 1, Arc::clone(&mailbox));
    clock.advance_after_read(reads_before + 2, eof_deadline);
    clock.fail_after_reads(reads_before + 4);
    let runner = std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move { super::live_runner::drive_for_test(state, &context).await })
    });
    assert!(matches!(
        response.recv_timeout(tree_termination_deadline()),
        Ok(Ok(WorkerReply::Unit))
    ));
    let (_, reason) = runner.join().unwrap();
    assert_eq!(
        completion_observation.lock().unwrap().take(),
        Some(Err(HostError::RecoveryRequired))
    );
    assert_eq!(clock.hook_read(), reads_before + 2);
    assert!(clock.read_count() <= reads_before + 4);
    reason
}

impl ProcessTreeControl for NoChildProcessControl {
    type ZeroProof = ();

    fn request_termination(&self, _: TreeExit) -> Result<(), LaunchError> {
        Ok(())
    }

    fn wait_root_exit(&self) -> Result<TreeExit, LaunchError> {
        Err(LaunchError::PlatformUnavailable)
    }

    fn wait_zero(&self) -> Result<(TreeExit, Self::ZeroProof), LaunchError> {
        self.zero_checks.fetch_add(1, Ordering::SeqCst);
        Ok((TreeExit::Cancelled, ()))
    }

    fn stderr_watermark(&self) -> Option<u64> {
        Some(0)
    }

    fn harness_error(&self, _: Instant, _: u64) -> Option<String> {
        self.harness_error.map(str::to_owned)
    }
}

impl ProjectIntentAuthority for Authority {
    fn current_snapshot(&self, _: &PrepareTurnCommand) -> Option<IntentSnapshot> {
        Some(self.0.clone())
    }
}

impl ProjectIntentAuthority for MutableAuthority {
    fn current_snapshot(&self, _: &PrepareTurnCommand) -> Option<IntentSnapshot> {
        Some(self.0.lock().unwrap().clone())
    }
}

struct FirstTurnFixture {
    database: Database,
    project_id: SageProjectId,
    chat_id: SageChatId,
    now_millis: i64,
    publisher: Arc<ProjectionMailbox>,
    journal: JournalHandle,
    journal_task: JournalThreadCleanup,
    scheduler: Scheduler,
    sessions: SessionCoordinator,
    started: SessionMutation,
    epoch: RuntimeEpoch,
    activation_journal: CoordinatorActivationJournal,
    capabilities: CapabilitySnapshotV1,
    external_session: ExternalId,
    owner: RuntimeOwner,
    ready_projection_revision: ProjectionRevision,
    root: TempRoot,
}

struct LiveFirstTurnFixture {
    database: Database,
    project_id: SageProjectId,
    chat_id: SageChatId,
    now_millis: i64,
    publisher: Arc<ProjectionMailbox>,
    journal: JournalHandle,
    journal_task: JournalThreadCleanup,
    scheduler: Scheduler,
    sessions: SessionCoordinator,
    started: SessionMutation,
    epoch: RuntimeEpoch,
    external_session: ExternalId,
    owner: RuntimeOwner,
    ready_projection_revision: ProjectionRevision,
    root: TempRoot,
}

impl FirstTurnFixture {
    fn into_completed<A, T, C>(
        self,
        adapter: A,
        transport: T,
        control: C,
    ) -> (
        LiveFirstTurnFixture,
        CompletedActivationDriverParts<A, CoordinatorActivationJournal, Mapper, T, C>,
    )
    where
        A: HarnessAdapter,
        T: StdinTransport,
        C: ProcessTreeControl + Send + Sync,
    {
        let completed = CompletedActivationDriverParts {
            parts: IdleActivationParts::new(
                adapter,
                self.activation_journal,
                Mapper,
                ActivatedSession::for_test(
                    self.owner.clone(),
                    [0x11; 32],
                    self.external_session.clone(),
                    self.capabilities,
                ),
            ),
            idle_decoder: sage_acp_core::IncrementalFrameDecoder::new(),
            transport,
            control,
            owner: self.owner.clone(),
            clock: Arc::new(SystemDriverClock),
        };
        let live = LiveFirstTurnFixture {
            database: self.database,
            project_id: self.project_id,
            chat_id: self.chat_id,
            now_millis: self.now_millis,
            publisher: self.publisher,
            journal: self.journal,
            journal_task: self.journal_task,
            scheduler: self.scheduler,
            sessions: self.sessions,
            started: self.started,
            epoch: self.epoch,
            external_session: self.external_session,
            owner: self.owner,
            ready_projection_revision: self.ready_projection_revision,
            root: self.root,
        };
        (live, completed)
    }
}

impl LiveFirstTurnFixture {
    fn idle_worker_context(&self) -> (Arc<DriverMailbox>, FirstTurnWorkerContext<Authority>) {
        let mailbox = Arc::new(DriverMailbox::new().unwrap());
        let concrete: Arc<ProjectionMailbox> = Arc::clone(&self.publisher);
        let publisher: Arc<dyn crate::ProjectionPublisher> = concrete;
        let authority = Arc::new(Authority(idle_intent_snapshot(
            &self.owner,
            self.ready_projection_revision,
        )));
        let context = FirstTurnWorkerContext {
            owner: self.owner.clone(),
            coordinator: SendCoordinator::new(
                authority,
                self.journal.clone(),
                Arc::clone(&publisher),
            ),
            journal: self.journal.clone(),
            publisher,
            clock: Arc::new(SystemDriverClock),
            mailbox: Arc::clone(&mailbox),
            session_recovery: None,
            zero_sequence: std::sync::atomic::AtomicU64::new(0),
        };
        (mailbox, context)
    }

    fn prepare_prompt_cmd(
        &self,
        client_intent_id: ClientIntentId,
        prompt: &str,
        offset_ms: i64,
    ) -> WorkerCommand {
        build_prepare_prompt_cmd(
            &self.owner,
            self.ready_projection_revision,
            client_intent_id,
            prompt,
            self.now_millis + offset_ms,
        )
    }

    fn finish(self) {
        drop(self.sessions);
        drop(self.scheduler);
        drop(self.journal);
        self.journal_task.finish();
        drop(self.database);
        drop(self.root);
    }
}

fn build_prepare_prompt_cmd(
    owner: &RuntimeOwner,
    expected_projection_revision: ProjectionRevision,
    client_intent_id: ClientIntentId,
    prompt: &str,
    now_millis: i64,
) -> WorkerCommand {
    WorkerCommand::PreparePrompt(HostPromptIntent {
        command: PrepareTurnCommand {
            project_id: owner.project_id.clone(),
            project_generation: ProjectGeneration::ZERO,
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            expected_projection_revision,
            client_intent_id,
            prompt: Prompt::new("prompt", prompt).unwrap(),
            now_millis,
        },
        access_mode: SessionAccessMode::ReadOnly,
    })
}

fn build_close_cmd(
    owner: &RuntimeOwner,
    expected_projection_revision: ProjectionRevision,
    intent: &str,
    now_millis: i64,
) -> CloseSessionCommand {
    CloseSessionCommand {
        project_id: owner.project_id.clone(),
        chat_id: owner.chat_id.clone(),
        expected_projection_revision,
        client_intent_id: ClientIntentId::parse(intent).unwrap(),
        session_id: owner.session_id.clone(),
        runtime_epoch: owner.runtime_epoch,
        now_millis,
    }
}

fn signal_eof_and_expect(mailbox: &DriverMailbox, clock: &dyn DriverClock) {
    mailbox.signal_reader_terminal(ReaderTerminal::Eof).unwrap();
    assert!(matches!(
        mailbox.wait_next_until(None, clock).unwrap(),
        Some(ControlMessage::ReaderTerminal(ReaderTerminal::Eof))
    ));
}

fn default_no_control() -> NoChildProcessControl {
    NoChildProcessControl {
        zero_checks: Arc::new(AtomicUsize::new(0)),
        harness_error: None,
    }
}

async fn submit_worker_step_with<A, T, C, P>(
    mailbox: &DriverMailbox,
    context: &FirstTurnWorkerContext<P>,
    state: FirstTurnWorkerState<A, Mapper, T, C>,
    command: WorkerCommand,
    label: &str,
) -> (
    FirstTurnWorkerState<A, Mapper, T, C>,
    Result<WorkerReply, HostError>,
)
where
    A: HarnessAdapter,
    T: StdinTransport,
    C: ProcessTreeControl + Send + Sync,
    C::ZeroProof: super::types::CoordinatorZeroToken,
    P: ProjectIntentAuthority,
{
    let response = mailbox.submit_worker(command).unwrap();
    let Some(ControlMessage::Worker(envelope)) = mailbox
        .wait_next_until(None, context.clock.as_ref())
        .unwrap()
    else {
        panic!("{label}: queued worker command")
    };
    let next = state.handle(context, envelope).await;
    let reply = response
        .recv_timeout(tree_termination_deadline())
        .expect(label);
    (next, reply)
}

async fn submit_worker_step<A, T, C>(
    mailbox: &DriverMailbox,
    context: &FirstTurnWorkerContext<Authority>,
    state: FirstTurnWorkerState<A, Mapper, T, C>,
    command: WorkerCommand,
) -> (
    FirstTurnWorkerState<A, Mapper, T, C>,
    Result<WorkerReply, HostError>,
)
where
    A: HarnessAdapter,
    T: StdinTransport,
    C: ProcessTreeControl + Send + Sync,
    C::ZeroProof: super::types::CoordinatorZeroToken,
{
    submit_worker_step_with(mailbox, context, state, command, "worker step").await
}

async fn close_sequence<A, T, C, P>(
    mailbox: &DriverMailbox,
    context: &FirstTurnWorkerContext<P>,
    state: FirstTurnWorkerState<A, Mapper, T, C>,
    close: CloseSessionCommand,
    owner: &RuntimeOwner,
) -> FirstTurnWorkerState<A, Mapper, T, C>
where
    A: HarnessAdapter,
    T: StdinTransport,
    C: ProcessTreeControl + Send + Sync,
    C::ZeroProof: super::types::CoordinatorZeroToken,
    P: ProjectIntentAuthority,
{
    let (state, reply) = submit_worker_step_with(
        mailbox,
        context,
        state,
        WorkerCommand::BeginClose(close.clone()),
        "begin close",
    )
    .await;
    assert!(matches!(reply, Ok(WorkerReply::Unit)), "begin close failed");
    let (state, reply) = submit_worker_step_with(
        mailbox,
        context,
        state,
        WorkerCommand::WaitZero {
            owner: owner.clone(),
        },
        "wait zero",
    )
    .await;
    let Ok(WorkerReply::Zero(proof)) = reply else {
        panic!("zero proof");
    };
    let (state, reply) = submit_worker_step_with(
        mailbox,
        context,
        state,
        WorkerCommand::FinalizeClose {
            command: close,
            proof,
        },
        "finalize close",
    )
    .await;
    assert!(
        matches!(reply, Ok(WorkerReply::Unit)),
        "finalize close failed"
    );
    assert!(matches!(state, FirstTurnWorkerState::Closed));
    state
}

async fn drive_active_to_terminal<A, T, C>(
    mailbox: &Arc<DriverMailbox>,
    state: FirstTurnWorkerState<A, Mapper, T, C>,
) -> (
    FirstTurnWorkerState<A, Mapper, T, C>,
    sage_acp_store::AdapterTurnCursor,
)
where
    A: HarnessAdapter,
    T: StdinTransport,
    C: ProcessTreeControl + Send + Sync,
    C::ZeroProof: super::types::CoordinatorZeroToken,
{
    mailbox.try_push_chunk(b"{}\n".to_vec()).unwrap();
    let FirstTurnWorkerState::Active(mut active) = state else {
        panic!("expected active state");
    };
    active.turn.driver.run_next(mailbox.as_ref()).await.unwrap();
    let cursor = active
        .turn
        .driver
        .latest_durable_turn_cursor()
        .cloned()
        .expect("durable terminal cursor");
    (FirstTurnWorkerState::Active(active), cursor)
}

fn query_turn_state(database: &Database, session_id: &str) -> (String, String) {
    database
        .connection()
        .query_row(
            "SELECT state,delivery_state FROM turns WHERE session_id=?1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

fn query_terminal_reason(database: &Database, session_id: &str) -> (String, Option<String>) {
    database
        .connection()
        .query_row(
            "SELECT kind,message FROM acp_turn_terminal_reasons WHERE session_id=?1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

fn count_facts(database: &Database, session_id: &str, kind: &str) -> i64 {
    database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM session_facts WHERE session_id=?1 AND kind=?2",
            rusqlite::params![session_id, kind],
            |row| row.get(0),
        )
        .unwrap()
}

struct TempRoot(sage_test_support::temp_dir::TestTempDir);

impl TempRoot {
    fn new(prefix: &str) -> Self {
        Self(sage_test_support::temp_dir::TestTempDir::unique(prefix))
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

fn tree_termination_deadline() -> Duration {
    Duration::from_millis(sage_core::limits::LIMITS.deadlines_ms.tree_termination)
}

fn tree_termination_millis() -> i64 {
    i64::try_from(sage_core::limits::LIMITS.deadlines_ms.tree_termination).unwrap()
}

fn remaining_before(deadline: Instant) -> Duration {
    deadline
        .checked_duration_since(Instant::now())
        .expect("recovery test exceeded its whole-test deadline")
}

fn mailbox_deadline_before(clock: &dyn DriverClock, deadline: Instant) -> i64 {
    let timeout_millis = u64::try_from(remaining_before(deadline).as_millis()).unwrap_or(u64::MAX);
    mailbox_deadline(clock, timeout_millis)
}

async fn prepare_first_turn_fixture() -> FirstTurnFixture {
    let root = TempRoot::new("sage-first-turn");
    fs::create_dir_all(root.path()).unwrap();
    let seeded = seed_activated_session(
        root.path(),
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
    FirstTurnFixture {
        database: seeded.database,
        project_id: seeded.project_id,
        chat_id: seeded.chat_id,
        now_millis: seeded.now_millis,
        publisher: seeded.publisher,
        journal: seeded.journal,
        journal_task: seeded.journal_task,
        scheduler: seeded.scheduler,
        sessions: seeded.sessions,
        started: seeded.started,
        epoch: seeded.epoch,
        activation_journal: seeded.activation_journal,
        capabilities: seeded.capabilities,
        external_session: seeded.external_session,
        owner: seeded.owner,
        ready_projection_revision: seeded.ready_projection_revision,
        root,
    }
}

fn with_idle_parts<A: HarnessAdapter>(
    adapter: A,
    run: impl FnOnce(
        &mut CompletedActivationDriverParts<
            A,
            CoordinatorActivationJournal,
            Mapper,
            Transport,
            NoChildProcessControl,
        >,
        &ExternalId,
    ),
) {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = prepare_first_turn_fixture().await;
        let external_session = fixture.external_session.clone();
        let (live, mut completed) = fixture.into_completed(
            adapter,
            Transport(Mutex::new(VecDeque::new())),
            default_no_control(),
        );
        run(&mut completed, &external_session);
        drop(completed);
        live.finish();
    });
}

#[test]
fn activation_idle_config_rejection_drains_following_frame_and_stays_promptable() {
    with_idle_parts(config_then_late_adapter(true), |completed, _| {
        assert!(matches!(
            completed.accept_idle_stdout_chunk(b"{}\n{}\n"),
            Err(crate::AdapterPumpError::Refused(
                crate::NonfatalRefusal::ConfigMutation
            ))
        ));
        assert!(completed.idle_decoder.is_frame_aligned());
        assert!(completed.accept_idle_stdout_chunk(b"{}\n").is_ok());
        assert!(completed.idle_decoder.is_frame_aligned());
    });
}

#[test]
fn activation_idle_available_commands_update_does_not_reject_the_session() {
    with_idle_parts(
        first_turn_adapter(Arc::new(AtomicUsize::new(0)), None, None),
        |completed, external_session| {
            let frame = format!(
                concat!(
                    r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{}","update":{{"sessionUpdate":"available_commands_update","availableCommands":[{{"name":"deep-research","description":"Deep research harness","input":null}}]}}}}}}"#,
                    "\n"
                ),
                external_session.as_str()
            );
            assert!(completed.accept_idle_stdout_chunk(frame.as_bytes()).is_ok());
            assert!(completed.idle_decoder.is_frame_aligned());
        },
    );
}

#[test]
fn idle_handoff_consumes_validated_late_stdout_before_the_first_turn() {
    with_idle_parts(
        CodexRuntime::fixture(Platform::WindowsX86_64),
        |completed, _| {
            assert!(
                completed
                    .accept_idle_stdout_chunk(
                        br#"{"emittedAtMs":1787930996883,"method":"mcpServer/startupStatus/updated","params":{"error":null,"failureReason":null,"name":"developer","status":"ready","threadId":"f12d7062-15e0-4d7b-94a2-8a52382a4611"}}"#,
                    )
                    .is_ok()
            );
            assert!(completed.accept_idle_stdout_chunk(b"\n").is_ok());
            assert!(
                completed
                    .accept_idle_stdout_chunk(
                        b"{\"emittedAtMs\":1787930996883,\"method\":\"mcpServer/startupStatus/updated\",\"params\":{\"error\":null,\"failureReason\":null,\"name\":\"developer\",\"status\":\"unknown\",\"threadId\":\"f12d7062-15e0-4d7b-94a2-8a52382a4611\"}}\n",
                    )
                    .is_err()
            );
            assert!(completed.accept_idle_stdout_chunk(b"[]\n").is_err());
        },
    );
}
