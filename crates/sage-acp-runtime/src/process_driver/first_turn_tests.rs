use std::{
    collections::VecDeque,
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use super::test_support::cancel_dispatch_observation::support::{
    CancelTransport, JournalCleanup as JournalThreadCleanup, SeededActivatedSession,
    mailbox_deadline, seed_activated_session,
};
use crate::{
    ActivatedSession, ActivationReceipt, CoordinatorActivationJournal, HostCancelIntent, HostError,
    HostPromptIntent, IdleActivationParts, JournalHandle, LiveRuntimePort, LiveWrite,
    ProjectIntentAuthority, ProjectionMailbox, SendCoordinator, SessionCoordinator,
};
use sage_acp_core::{
    adapter::{
        AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterIdentity,
        AdapterRuntimeError, EgressResolution, EgressToken, HarnessAdapter,
    },
    process::TreeExit,
    test_support::{default_capabilities as capabilities, idle_intent_snapshot},
    transport::{Frame, FrameWriteOutcome, OutboundFrame},
};
use sage_acp_core::{intent_validation::IntentSnapshot, prompt::Prompt};
use sage_acp_protocol::{
    contract::{
        ClientIntentId, ProjectGeneration, ProjectionRevision, RequiredText, RuntimeEpoch,
        SageChatId, SageProjectId,
    },
    intent::{CapabilitySnapshotV1, ExternalId},
    lifecycle::{DeliveryState, TurnState},
    scheduler::{RuntimeOwner, Scheduler},
};
use sage_acp_store::store::{
    AcpStore, DatabaseAcpStore, PrepareTurnCommand, SessionMutation, StoreCommit, StoreError,
    StoreMutation,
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

mod pi_question_tests;
mod recovery_lifecycle_tests;
mod write_observation_tests;

struct Authority(IntentSnapshot);

struct MutableAuthority(Arc<Mutex<IntentSnapshot>>);

type Adapter = sage_acp_core::test_support::ScriptedAdapter;
type SequencedAdapter = sage_acp_core::test_support::ScriptedAdapter;

fn first_turn_adapter(
    cancel_count: Arc<AtomicUsize>,
    final_stdout: Option<AdapterIdentity>,
    harness_session: Option<AdapterIdentity>,
) -> sage_acp_core::test_support::ScriptedAdapter {
    let final_stdout = Arc::new(Mutex::new(final_stdout));
    let config_pending = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let usage_read_pending = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cmd_final = Arc::clone(&final_stdout);
    let cmd_cancel = Arc::clone(&cancel_count);
    let ingest_final = Arc::clone(&final_stdout);
    let decline_cancel = Arc::clone(&cancel_count);
    let cfg_pending_read = Arc::clone(&config_pending);
    let cfg_pending_write = Arc::clone(&config_pending);
    let usage_pending_read = Arc::clone(&usage_read_pending);
    let usage_pending_write = Arc::clone(&usage_read_pending);
    let usage_pending_abandon = Arc::clone(&usage_read_pending);
    sage_acp_core::test_support::ScriptedAdapter::new()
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
            Ok(AdapterEgress::new(
                OutboundFrame::new(b"{}".to_vec()).unwrap(),
                token,
            ))
        })
        .on_ingest(move |frame, _| {
            let method = serde_json::from_slice::<serde_json::Value>(frame.as_bytes())
                .ok()
                .and_then(|value| {
                    value
                        .get("method")
                        .and_then(|method| method.as_str())
                        .map(str::to_owned)
                });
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
            Ok(vec![AdapterEgress::new(
                OutboundFrame::new(b"{}".to_vec()).unwrap(),
                EgressToken::settling(),
            )])
        })
        .with_config_pending(move || cfg_pending_read.load(Ordering::SeqCst))
        .with_native_rpc_pending(move || usage_pending_read.load(Ordering::SeqCst))
        .on_read_usage(move || {
            usage_pending_write.store(true, Ordering::SeqCst);
            Ok(AdapterEgress::new(
                OutboundFrame::new(b"{}".to_vec()).unwrap(),
                EgressToken::request(2),
            ))
        })
        .on_abandon_passive_read(move || {
            usage_pending_abandon.store(false, Ordering::SeqCst);
        })
        .on_configure(move |_| {
            cfg_pending_write.store(true, Ordering::SeqCst);
            Ok(Some(AdapterEgress::new(
                OutboundFrame::new(b"{}".to_vec()).unwrap(),
                EgressToken::request(1),
            )))
        })
}

fn config_then_late_adapter(mut reject_next: bool) -> sage_acp_core::test_support::ScriptedAdapter {
    sage_acp_core::test_support::ScriptedAdapter::new()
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
    session_id: sage_acp_protocol::contract::SageAgentSessionId,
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
            Ok(AdapterEgress::new(
                OutboundFrame::new(b"{}".to_vec()).unwrap(),
                EgressToken::request(*next_request),
            ))
        })
        .on_ingest(move |_, _| {
            let message = pending_message
                .lock()
                .unwrap()
                .take()
                .ok_or(AdapterRuntimeError::Operation)?;
            next_external_turn += 1;
            let identity = AdapterIdentity {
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
                    id: identity.clone(),
                    state: TurnState::Running,
                });
            }
            events.push(AdapterEvent::Turn {
                id: identity,
                state: terminal,
            });
            AdapterBatch::new(events, Vec::new())
        })
}

use sage_acp_core::test_support::UnsupportedResources as Mapper;

struct Transport(Mutex<VecDeque<FrameWriteOutcome>>);

impl crate::EgressTransport for Transport {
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
        let injection = if matches!(batch, [StoreMutation::BeginSend(_)]) {
            self.begin_send.lock().unwrap().take()
        } else if matches!(batch, [StoreMutation::AdapterInboundBatch(_)]) {
            self.adapter_inbound_batch.lock().unwrap().take()
        } else {
            None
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloseBeforeWriteCase {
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
            Self::EarlyStdoutBeforeObservation
            | Self::Idle
            | Self::IdleReaderEofPrompt
            | Self::IdleReaderEofClose
            | Self::IdleReaderEofConfigure
            | Self::IdleReaderEofThenProcessExitDeadline
            | Self::IdleReaderEofDeadline
            | Self::IdlePendingConfigReaderEofDeadline
            | Self::IdleExpiredUsageRead
            | Self::PreparedReaderEofDispatch
            | Self::PreparedEarlyStdout
            | Self::PreparedEarlyFailedStdout
            | Self::PreparedUnexpectedStdout
            | Self::ActiveProcessExitDeadline
            | Self::ActiveReadyForWriteProcessExitDeadline
            | Self::ActiveReaderEofThenProcessExitDeadline
            | Self::ReusableReaderEofThenProcessExitDeadline
            | Self::ReusableReaderEofDeadline
            | Self::ReusablePendingConfigReaderEofDeadline
            | Self::ReusableDeclinedHarnessStarts
            | Self::Prepared
            | Self::FinalStdoutAppliedUnknown
            | Self::FinalStdoutNotAppliedUnknown => None,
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
        self == Self::EarlyStdoutBeforeObservation
            || self == Self::ActiveProcessExitDeadline
            || self == Self::ActiveReadyForWriteProcessExitDeadline
            || self == Self::ActiveReaderEofThenProcessExitDeadline
            || self == Self::ReusableReaderEofThenProcessExitDeadline
            || self == Self::ReusableReaderEofDeadline
            || self == Self::ReusablePendingConfigReaderEofDeadline
            || self == Self::ReusableDeclinedHarnessStarts
            || self == Self::PreparedReaderEofDispatch
            || self.begin_send_injection().is_some()
            || self.final_stdout_injection().is_some()
    }

    fn harness_error(self) -> Option<&'static str> {
        (self == Self::ActiveReaderEofThenProcessExitDeadline).then_some("usage limit reached")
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

fn configured_runner_reaches_reader_eof_deadline(
    state: FirstTurnWorkerState<Adapter, Mapper, Transport, NoChildProcessControl>,
    context: FirstTurnWorkerContext<Authority>,
    mailbox: Arc<DriverMailbox>,
    owner: RuntimeOwner,
    clock: Arc<DeadlineClock>,
    eof_deadline: i64,
) -> TreeExit {
    let completion_observation = Arc::new(Mutex::new(None));
    let observed_completion = Arc::clone(&completion_observation);
    let response = mailbox
        .submit_worker(WorkerCommand::ConfigureSession {
            intent: sage_acp_protocol::session_config::ConfigIntent {
                owner,
                expected_config_revision: sage_acp_protocol::session_config::ConfigRevision::first(
                ),
                mutation: sage_acp_protocol::session_config::ConfigMutation::Mode(
                    sage_acp_protocol::session_config::ConfigId::new("mode", "code").unwrap(),
                ),
            },
            completion: crate::ConfigCompletionSink::new(move |result| {
                *observed_completion.lock().unwrap() = Some(result);
            }),
        })
        .unwrap();
    let reads_before_runner = clock.read_count();
    clock.reader_eof_after_read(reads_before_runner + 1, Arc::clone(&mailbox));
    clock.advance_after_read(reads_before_runner + 2, eof_deadline);
    clock.fail_after_reads(reads_before_runner + 4);
    let runner = std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move { super::live_runner::drive_for_test(state, &context).await })
    });
    match response.recv_timeout(tree_termination_deadline()) {
        Ok(Ok(WorkerReply::Unit)) => {}
        Ok(Err(error)) => panic!("configuration reply: {error:?}"),
        Ok(Ok(_)) => panic!("unexpected configuration reply"),
        Err(error) => panic!("configuration response: {error:?}"),
    }
    let (_, reason) = runner.join().unwrap();
    assert_eq!(
        completion_observation.lock().unwrap().take(),
        Some(Err(HostError::RecoveryRequired))
    );
    assert_eq!(clock.hook_read(), reads_before_runner + 2);
    assert!(clock.read_count() <= reads_before_runner + 4);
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

    fn harness_error(&self, _: std::time::Instant, _: u64) -> Option<String> {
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
                ActivatedSession {
                    binding_digest: [0x11; 32],
                    project_id: self.project_id.clone(),
                    chat_id: self.chat_id.clone(),
                    session_id: self.started.session_id.clone(),
                    external_session_id: self.external_session.clone(),
                    runtime_epoch: self.epoch,
                    capabilities: self.capabilities,
                    models: Vec::new(),
                    next_model_cursor: None,
                },
            ),
            idle_decoder: sage_acp_core::transport::IncrementalFrameDecoder::new(),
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
        WorkerCommand::PreparePrompt(HostPromptIntent {
            command: PrepareTurnCommand {
                project_id: self.project_id.clone(),
                project_generation: ProjectGeneration::ZERO,
                chat_id: self.chat_id.clone(),
                session_id: self.started.session_id.clone(),
                runtime_epoch: self.epoch,
                expected_projection_revision: self.ready_projection_revision,
                client_intent_id,
                prompt: Prompt::new("prompt", prompt).unwrap(),
                now_millis: self.now_millis + offset_ms,
            },
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
        })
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
    let response = mailbox.submit_worker(command).unwrap();
    let Some(ControlMessage::Worker(envelope)) = mailbox
        .wait_next_until(None, context.clock.as_ref())
        .unwrap()
    else {
        panic!("queued worker command")
    };
    let next = state.handle(context, envelope).await;
    (next, response.recv().unwrap())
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
    let SeededActivatedSession {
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
    } = seed_activated_session(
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
    }
}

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
    let FirstTurnFixture {
        database,
        project_id,
        chat_id,
        now_millis: now,
        publisher,
        journal,
        journal_task,
        scheduler,
        sessions: _sessions,
        started,
        epoch,
        activation_journal,
        capabilities,
        external_session,
        owner,
        ready_projection_revision,
        root,
    } = prepare_first_turn_fixture().await;
    let database_ownership = database.connection_ownership_probe();
    let clock: Arc<dyn DriverClock> = Arc::new(SystemDriverClock);
    let zero_checks = Arc::new(AtomicUsize::new(0));
    let cancel_count = Arc::new(AtomicUsize::new(0));
    let completed = CompletedActivationDriverParts {
        parts: IdleActivationParts::new(
            first_turn_adapter(Arc::clone(&cancel_count), None, None),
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
        transport: Transport(Mutex::new(VecDeque::from([
            FrameWriteOutcome::ZeroByteFailure,
            FrameWriteOutcome::Complete,
            FrameWriteOutcome::DeliveryUnknown { bytes_written: 1 },
        ]))),
        control: NoChildProcessControl {
            zero_checks: Arc::clone(&zero_checks),
            harness_error: None,
        },
        owner: owner.clone(),
        clock: Arc::clone(&clock),
    };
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
    let sends = SendCoordinator::new(authority, journal.clone(), publisher.clone());
    let mailbox = Arc::new(DriverMailbox::new().unwrap());
    let context = FirstTurnWorkerContext {
        owner: owner.clone(),
        coordinator: sends,
        journal: journal.clone(),
        publisher: publisher.clone(),
        clock,
        mailbox: Arc::clone(&mailbox),
        session_recovery: None,
        zero_sequence: std::sync::atomic::AtomicU64::new(0),
    };
    let caller_mailbox = Arc::clone(&mailbox);
    let caller_owner = owner.clone();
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
                        expected_projection_revision: ready_projection_revision,
                        client_intent_id: ClientIntentId::parse("intent-turn").unwrap(),
                        prompt: Prompt::new("prompt", "hello").unwrap(),
                        now_millis: now + 3,
                    },
                    access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
                })
                .unwrap();
            assert_eq!(
                port.dispatch_prompt(&caller_owner, &turn_id),
                Err(HostError::RecoveryRequired)
            );
            let first = port.dispatch_prompt(&caller_owner, &turn_id).unwrap();
            port.observe_send(
                &caller_owner,
                &turn_id,
                sage_acp_store::store::SendObservation::ZeroBytes,
            )
            .unwrap();
            let retry = port.dispatch_prompt(&caller_owner, &turn_id).unwrap();
            assert_eq!(
                port.observe_send(
                    &caller_owner,
                    &turn_id,
                    sage_acp_store::store::SendObservation::CompleteBytes,
                ),
                Err(HostError::RecoveryRequired)
            );
            port.observe_send(
                &caller_owner,
                &turn_id,
                sage_acp_store::store::SendObservation::CompleteBytes,
            )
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
            let close = sage_acp_store::store::CloseSessionCommand {
                project_id: caller_owner.project_id.clone(),
                chat_id: caller_owner.chat_id.clone(),
                expected_projection_revision: ProjectionRevision::new(9).unwrap(),
                client_intent_id: ClientIntentId::parse("intent-close-turn").unwrap(),
                session_id: caller_owner.session_id.clone(),
                runtime_epoch: caller_owner.runtime_epoch,
                now_millis: now + 5,
            };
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
            let result = (turn_id, first, retry);
            drop(port);
            drop(caller_owner);
            caller_finished
                .send(())
                .expect("recovery caller completion receiver retained");
            result
        })
        .expect("spawn recovery caller");

    let first = mailbox
        .wait_next_until(
            Some(mailbox_deadline_before(
                context.clock.as_ref(),
                whole_test_deadline,
            )),
            context.clock.as_ref(),
        )
        .unwrap()
        .expect("prepare command");
    let ControlMessage::Worker(first) = first else {
        panic!("worker command")
    };
    let mut state = FirstTurnWorkerState::Idle(Box::new(completed))
        .handle(&context, first)
        .await;
    let FirstTurnWorkerState::Prepared { turn, .. } = &state else {
        panic!("prepared worker state")
    };
    assert_eq!(turn.active_turn.external_turn_id, None);
    assert_eq!(
        turn.active_turn.client_message_id.as_str(),
        turn.dispatch.turn_id().as_str()
    );
    assert_eq!(turn.parts.owner, owner);

    for command_index in 0..15 {
        let command = mailbox
            .wait_next_until(
                Some(mailbox_deadline_before(
                    context.clock.as_ref(),
                    whole_test_deadline,
                )),
                context.clock.as_ref(),
            )
            .unwrap()
            .expect("worker command before recovery-test deadline");
        let ControlMessage::Worker(command) = command else {
            panic!("worker command")
        };
        if matches!(command_index, 0 | 4 | 6 | 9 | 11 | 13) {
            while publisher.take().is_some() {}
            publisher
                .publish_committed(sage_acp_core::projection_events::ProjectionChangedV1 {
                    project_id: project_id.clone(),
                    chat_id: SageChatId::parse("chat-foreign").unwrap(),
                    session_id: started.session_id.clone(),
                    projection_revision: ProjectionRevision::new(1).unwrap(),
                    child_projection_epoch: 0,
                })
                .unwrap();
        }
        state = state.handle(&context, command).await;
        if matches!(command_index, 0 | 4 | 6 | 9 | 11 | 13) {
            assert!(matches!(state, FirstTurnWorkerState::Recovery(_)));
            assert!(publisher.take().is_some());
        }
    }
    caller_completion
        .recv_timeout(remaining_before(whole_test_deadline))
        .expect("recovery caller exceeded the whole-test deadline");
    let (turn_id, first, retry) = caller.join().expect("recovery caller thread joined");
    assert!(matches!(state, FirstTurnWorkerState::Closed));
    assert_eq!(first, LiveWrite::ZeroBytes);
    assert_eq!(retry, LiveWrite::Complete);
    assert_eq!(cancel_count.load(Ordering::SeqCst), 1);
    assert_eq!(zero_checks.load(Ordering::SeqCst), 1);
    assert!(scheduler.active().is_none());
    let durable_state: (String, String, Option<i64>) = database
        .connection()
        .query_row(
            "SELECT state,delivery_state,terminal_at FROM turns WHERE id=?1",
            rusqlite::params![turn_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (durable_state.0.as_str(), durable_state.1.as_str()),
        ("deliveryUnknown", "completeBytes")
    );
    assert!(durable_state.2.is_some());
    let session_state: String = database
        .connection()
        .query_row(
            "SELECT state FROM agent_sessions WHERE id=?1",
            [started.session_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(session_state, "closed");
    let cancel_facts: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM session_facts WHERE turn_id=?1 AND kind='turnCancelIntent'",
            [turn_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cancel_facts, 1);
    let send_facts: (i64, i64) = database
            .connection()
            .query_row(
                "SELECT
                   (SELECT COUNT(*) FROM session_facts WHERE turn_id=?1 AND kind='sendStarted'),
                   (SELECT COUNT(*) FROM session_facts WHERE turn_id=?1 AND kind='sendCompleteBytes')",
                [turn_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
    assert_eq!(send_facts, (2, 1));
    let close_facts: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM session_facts WHERE session_id=?1 AND kind='sessionCloseIntent'",
            [started.session_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(close_facts, 1);

    drop(state);
    drop(context);
    drop(_sessions);
    drop(scheduler);
    drop(journal);
    journal_task.finish_before(whole_test_deadline);
    assert_eq!(database_ownership.strong_count(), 1);
    drop(database);
    assert_eq!(database_ownership.strong_count(), 0);
    assert!(database_ownership.upgrade().is_none());
    drop(root);
}

#[test]
fn live_worker_refuses_repository_busy_then_reuses_the_same_session_and_closes() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = TempRoot::new("sage-two-turns");
        fs::create_dir_all(root.path()).unwrap();
        let SeededActivatedSession {
            database,
            project_id,
            chat_id,
            now_millis: now,
            publisher,
            journal,
            journal_task,
            scheduler,
            sessions: _,
            started,
            epoch,
            activation_journal,
            capabilities: _,
            external_session,
            owner,
            ready_projection_revision,
        } = seed_activated_session(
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
        let ready = ActivationReceipt {
            projection_revision: ready_projection_revision,
        };
        let prompt_ids = Arc::new(Mutex::new(Vec::new()));
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let zero_checks = Arc::new(AtomicUsize::new(0));
        let completed = CompletedActivationDriverParts {
            parts: IdleActivationParts::new(
                sequenced_adapter(
                    [0x55; 32],
                    epoch,
                    started.session_id.clone(),
                    external_session.clone(),
                    Arc::clone(&prompt_ids),
                    Arc::clone(&cancel_count),
                    Arc::new(Mutex::new(VecDeque::from([
                        TurnState::Completed,
                        TurnState::Cancelled,
                    ]))),
                ),
                activation_journal,
                Mapper,
                ActivatedSession {
                    binding_digest: [0x55; 32],
                    project_id: project_id.clone(),
                    chat_id: chat_id.clone(),
                    session_id: started.session_id.clone(),
                    external_session_id: external_session,
                    runtime_epoch: epoch,
                    capabilities: capabilities(),
                    models: Vec::new(),
                    next_model_cursor: None,
                },
            ),
            idle_decoder: sage_acp_core::transport::IncrementalFrameDecoder::new(),
            transport: Transport(Mutex::new(VecDeque::from([
                FrameWriteOutcome::Complete,
                FrameWriteOutcome::Complete,
            ]))),
            control: NoChildProcessControl {
                zero_checks: Arc::clone(&zero_checks),
                harness_error: None,
            },
            owner: owner.clone(),
            clock: Arc::new(SystemDriverClock),
        };
        let authority_state = Arc::new(Mutex::new(IntentSnapshot {
            project_id: project_id.clone(),
            project_generation: ProjectGeneration::ZERO,
            chat_id: chat_id.clone(),
            projection_revision: ready.projection_revision,
            intent_revision: ready.projection_revision,
            session_id: Some(started.session_id.clone()),
            runtime_epoch: Some(epoch),
            turn_id: None,
            turn_state: None,
            turn_revision: None,
        }));
        let authority = Arc::new(MutableAuthority(Arc::clone(&authority_state)));
        let mailbox = Arc::new(DriverMailbox::new().unwrap());
        let context = FirstTurnWorkerContext {
            owner: owner.clone(),
            coordinator: SendCoordinator::new(authority, journal.clone(), publisher.clone()),
            journal: journal.clone(),
            publisher,
            clock: Arc::new(SystemDriverClock),
            mailbox: Arc::clone(&mailbox),
            session_recovery: None,
            zero_sequence: std::sync::atomic::AtomicU64::new(0),
        };
        let mut state = FirstTurnWorkerState::Idle(Box::new(completed));

        macro_rules! step {
            ($command:expr) => {{
                let response = mailbox.submit_worker($command).unwrap();
                let message = mailbox
                    .wait_next_until(None, context.clock.as_ref())
                    .unwrap()
                    .expect("worker command");
                let ControlMessage::Worker(envelope) = message else {
                    panic!("worker envelope")
                };
                state = state.handle(&context, envelope).await;
                response.recv().unwrap()
            }};
        }

        let prepare = |intent: &'static str, expected: ProjectionRevision, at: i64| {
            WorkerCommand::PreparePrompt(HostPromptIntent {
                command: PrepareTurnCommand {
                    project_id: project_id.clone(),
                    project_generation: ProjectGeneration::ZERO,
                    chat_id: chat_id.clone(),
                    session_id: started.session_id.clone(),
                    runtime_epoch: epoch,
                    expected_projection_revision: expected,
                    client_intent_id: ClientIntentId::parse(intent).unwrap(),
                    prompt: Prompt::new("prompt", format!("prompt-{intent}")).unwrap(),
                    now_millis: at,
                },
                access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
            })
        };

        let WorkerReply::Prepared(turn_one) = step!(prepare(
            "intent-turn-one",
            ready.projection_revision,
            now + 3
        ))
        .unwrap()
        else {
            panic!("first prepared reply")
        };
        assert!(matches!(state, FirstTurnWorkerState::Prepared { .. }));
        let WorkerReply::Write(LiveWrite::Complete) = step!(WorkerCommand::DispatchPrompt {
            owner: owner.clone(),
            turn_id: turn_one.clone(),
        })
        .unwrap()
        else {
            panic!("first write")
        };
        step!(WorkerCommand::ObserveSend {
            owner: owner.clone(),
            turn_id: turn_one.clone(),
            observation: sage_acp_store::store::SendObservation::CompleteBytes,
        })
        .unwrap();
        mailbox.try_push_chunk(b"{}\n".to_vec()).unwrap();
        let cursor_one = match state {
            FirstTurnWorkerState::Active(mut active) => {
                active.turn.driver.run_next(mailbox.as_ref()).await.unwrap();
                let cursor = active
                    .turn
                    .driver
                    .latest_durable_turn_cursor()
                    .cloned()
                    .expect("first durable terminal");
                state = FirstTurnWorkerState::Active(active);
                cursor
            }
            _ => panic!("first active state"),
        };
        assert_eq!(cursor_one.turn_id(), &turn_one);
        assert_eq!(cursor_one.state(), TurnState::Completed);
        assert_eq!(cursor_one.delivery_state(), DeliveryState::Correlated);
        authority_state.lock().unwrap().projection_revision = cursor_one.projection_revision();
        let terminal_first_cancel = HostCancelIntent {
            owner: owner.clone(),
            turn_id: turn_one.clone(),
            client_intent_id: ClientIntentId::parse("intent-terminal-first-cancel").unwrap(),
            now_millis: now + 4,
        };
        step!(WorkerCommand::BeginCancel(terminal_first_cancel.clone())).unwrap();
        step!(WorkerCommand::DispatchCancel(terminal_first_cancel)).unwrap();
        assert_eq!(cancel_count.load(Ordering::SeqCst), 0);
        let terminal_response = mailbox
            .submit_worker(WorkerCommand::AcceptTerminal {
                owner: owner.clone(),
                cursor: cursor_one.clone(),
            })
            .unwrap();
        let queued_response = mailbox.submit_worker(WorkerCommand::Shutdown).unwrap();
        for expected in [&terminal_response, &queued_response] {
            let message = mailbox
                .wait_next_until(None, context.clock.as_ref())
                .unwrap()
                .expect("queued terminal recovery command");
            let ControlMessage::Worker(envelope) = message else {
                panic!("worker envelope")
            };
            state = state.handle(&context, envelope).await;
            assert!(matches!(
                expected.recv().unwrap(),
                Err(HostError::RecoveryRequired)
            ));
            assert!(matches!(state, FirstTurnWorkerState::Recovery(_)));
        }
        step!(WorkerCommand::AcceptTerminal {
            owner: owner.clone(),
            cursor: cursor_one.clone(),
        })
        .unwrap();
        assert!(matches!(state, FirstTurnWorkerState::Reusable(_)));

        let workspace = sage_workspace::Workspace::open(project_id.as_str(), "root", root.path()).unwrap();
        state = crate::repository_mutation_guard::with_idle_repository(
            &database,
            &workspace,
            crate::repository_mutation_guard::RepositoryOperation::SWITCH_BRANCHES,
            || async {
                assert!(matches!(
                    step!(prepare("intent-busy", cursor_one.projection_revision(), now + 4)),
                    Err(HostError::RepositoryBusy(sage_acp_store::store::repository_pause::RepositoryPause::ChangingFiles))
                ));
                assert!(matches!(state, FirstTurnWorkerState::Reusable(_)));
                let turns: i64 = database.connection().query_row(
                    "SELECT count(*) FROM turns", [], |row| row.get(0)
                ).unwrap();
                assert_eq!(turns, 1, "the refused prompt never opens a turn");
                Ok(state)
            },
        ).await.unwrap();

        let WorkerReply::Prepared(turn_two) = step!(prepare(
            "intent-turn-two",
            cursor_one.projection_revision(),
            now + 4
        ))
        .unwrap()
        else {
            panic!("second prepared reply")
        };
        assert_ne!(turn_one, turn_two);
        let WorkerReply::Write(LiveWrite::Complete) = step!(WorkerCommand::DispatchPrompt {
            owner: owner.clone(),
            turn_id: turn_two.clone(),
        })
        .unwrap()
        else {
            panic!("second write")
        };
        step!(WorkerCommand::ObserveSend {
            owner: owner.clone(),
            turn_id: turn_two.clone(),
            observation: sage_acp_store::store::SendObservation::CompleteBytes,
        })
        .unwrap();
        let terminal_between_cancel = HostCancelIntent {
            owner: owner.clone(),
            turn_id: turn_two.clone(),
            client_intent_id: ClientIntentId::parse("intent-terminal-between-cancel").unwrap(),
            now_millis: now + 5,
        };
        step!(WorkerCommand::BeginCancel(terminal_between_cancel.clone())).unwrap();
        mailbox.try_push_chunk(b"{}\n".to_vec()).unwrap();
        let cursor_two = match state {
            FirstTurnWorkerState::Active(mut active) => {
                active.turn.driver.run_next(mailbox.as_ref()).await.unwrap();
                let cursor = active
                    .turn
                    .driver
                    .latest_durable_turn_cursor()
                    .cloned()
                    .expect("second durable terminal");
                state = FirstTurnWorkerState::Active(active);
                cursor
            }
            _ => panic!("second active state"),
        };
        assert_eq!(cursor_two.turn_id(), &turn_two);
        assert_eq!(cursor_two.state(), TurnState::Cancelled);
        authority_state.lock().unwrap().projection_revision = cursor_two.projection_revision();
        step!(WorkerCommand::DispatchCancel(terminal_between_cancel)).unwrap();
        assert_eq!(cancel_count.load(Ordering::SeqCst), 0);
        step!(WorkerCommand::AcceptTerminal {
            owner: owner.clone(),
            cursor: cursor_two.clone(),
        })
        .unwrap();
        assert!(matches!(state, FirstTurnWorkerState::Reusable(_)));

        let close = sage_acp_store::store::CloseSessionCommand {
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            expected_projection_revision: cursor_two.projection_revision(),
            client_intent_id: ClientIntentId::parse("intent-two-close").unwrap(),
            session_id: started.session_id.clone(),
            runtime_epoch: epoch,
            now_millis: now + 6,
        };
        step!(WorkerCommand::BeginClose(close.clone())).unwrap();
        let WorkerReply::Zero(proof) = step!(WorkerCommand::WaitZero {
            owner: owner.clone(),
        })
        .unwrap()
        else {
            panic!("zero proof")
        };
        step!(WorkerCommand::FinalizeClose {
            command: close,
            proof,
        })
        .unwrap();
        assert!(matches!(state, FirstTurnWorkerState::Closed));

        assert_eq!(
            *prompt_ids.lock().unwrap(),
            [turn_one.as_str().to_owned(), turn_two.as_str().to_owned()]
        );
        assert_eq!(zero_checks.load(Ordering::SeqCst), 1);
        assert!(scheduler.active().is_none());
        {
            let connection = database.connection();
            let mut statement = connection
                .prepare(
                    "SELECT id,state,delivery_state,terminal_at FROM turns
                     WHERE session_id=?1 ORDER BY ordinal LIMIT 3",
                )
                .unwrap();
            let rows = statement
                .query_map([started.session_id.as_str()], |row| {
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
            for (index, row) in rows.into_iter().enumerate() {
                assert_eq!(row.1, if index == 0 { "completed" } else { "cancelled" });
                assert_eq!(
                    row.2,
                    if index == 0 {
                        "correlated"
                    } else {
                        "completeBytes"
                    }
                );
                assert!(row.3.is_some());
            }
            let facts: (i64, i64) = connection
                .query_row(
                    "SELECT
                       (SELECT COUNT(*) FROM session_facts WHERE session_id=?1 AND kind='sessionCloseIntent'),
                       (SELECT COUNT(*) FROM session_facts WHERE session_id=?1 AND kind='turnCancelIntent')",
                    [started.session_id.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(facts, (1, 1));
        }

        drop(scheduler);
        drop(journal);
        drop(database);
        journal_task.finish();
        drop(root);
    });
}

#[test]
fn activated_idle_session_closes_without_fabricating_a_turn() {
    close_before_first_write(CloseBeforeWriteCase::Idle);
}

#[test]
fn idle_reader_eof_blocks_a_queued_prompt_without_fabricating_a_turn() {
    close_before_first_write(CloseBeforeWriteCase::IdleReaderEofPrompt);
}

#[test]
fn idle_reader_eof_allows_a_queued_close_to_complete() {
    close_before_first_write(CloseBeforeWriteCase::IdleReaderEofClose);
}

#[test]
fn idle_reader_eof_blocks_configuration_before_it_writes() {
    close_before_first_write(CloseBeforeWriteCase::IdleReaderEofConfigure);
}

#[test]
fn idle_reader_eof_preserves_a_queued_process_exit_at_its_deadline() {
    close_before_first_write(CloseBeforeWriteCase::IdleReaderEofThenProcessExitDeadline);
}

#[test]
fn idle_reader_eof_deadline_exits_without_spinning() {
    close_before_first_write(CloseBeforeWriteCase::IdleReaderEofDeadline);
}

#[test]
fn idle_pending_config_reader_eof_fails_at_its_deadline() {
    close_before_first_write(CloseBeforeWriteCase::IdlePendingConfigReaderEofDeadline);
}

#[test]
fn an_expired_usage_read_is_abandoned_and_admits_the_next_read() {
    close_before_first_write(CloseBeforeWriteCase::IdleExpiredUsageRead);
}

#[test]
fn prepared_reader_eof_blocks_a_queued_prompt_dispatch_without_writing() {
    close_before_first_write(CloseBeforeWriteCase::PreparedReaderEofDispatch);
}

#[test]
fn active_non_stdout_process_exit_resolves_at_its_deadline() {
    close_before_first_write(CloseBeforeWriteCase::ActiveProcessExitDeadline);
}

#[test]
fn active_ready_for_write_process_exit_resolves_at_its_deadline() {
    close_before_first_write(CloseBeforeWriteCase::ActiveReadyForWriteProcessExitDeadline);
}

#[test]
fn active_reader_eof_preserves_a_queued_process_exit_at_its_deadline() {
    close_before_first_write(CloseBeforeWriteCase::ActiveReaderEofThenProcessExitDeadline);
}

#[test]
fn reusable_reader_eof_preserves_a_queued_process_exit_at_its_deadline() {
    close_before_first_write(CloseBeforeWriteCase::ReusableReaderEofThenProcessExitDeadline);
}

#[test]
fn reusable_reader_eof_deadline_exits_without_spinning() {
    close_before_first_write(CloseBeforeWriteCase::ReusableReaderEofDeadline);
}

#[test]
fn reusable_pending_config_reader_eof_fails_at_its_deadline() {
    close_before_first_write(CloseBeforeWriteCase::ReusablePendingConfigReaderEofDeadline);
}

#[test]
fn harness_starts_buffered_in_one_chunk_are_all_declined_before_the_runner_waits() {
    close_before_first_write(CloseBeforeWriteCase::ReusableDeclinedHarnessStarts);
}

#[test]
fn prepared_turn_closes_as_cancelled_without_writing_prompt_or_cancel() {
    close_before_first_write(CloseBeforeWriteCase::Prepared);
}

#[test]
fn prepared_runner_accepts_early_mcp_status_before_dispatch() {
    close_before_first_write(CloseBeforeWriteCase::PreparedEarlyStdout);
}

#[test]
fn prepared_runner_buffers_early_browser_failure_before_dispatch() {
    close_before_first_write(CloseBeforeWriteCase::PreparedEarlyFailedStdout);
}

#[test]
fn prepared_runner_rejects_unrelated_non_ignorable_stdout() {
    close_before_first_write(CloseBeforeWriteCase::PreparedUnexpectedStdout);
}

#[test]
fn applied_begin_send_commit_unknown_reconciles_without_prompt_replay() {
    close_before_first_write(CloseBeforeWriteCase::BeginSendAppliedUnknown);
}

#[test]
fn absent_begin_send_commit_unknown_reconciles_without_prompt_replay() {
    close_before_first_write(CloseBeforeWriteCase::BeginSendNotAppliedUnknown);
}

#[test]
fn final_stdout_commit_unknown_after_process_exit_reconciles_before_terminalizing() {
    close_before_first_write(CloseBeforeWriteCase::FinalStdoutAppliedUnknown);
}

#[test]
fn absent_final_stdout_commit_unknown_after_process_exit_reconciles_before_terminalizing() {
    close_before_first_write(CloseBeforeWriteCase::FinalStdoutNotAppliedUnknown);
}

fn close_before_first_write(case: CloseBeforeWriteCase) {
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || close_before_first_write_on_stack(case))
        .unwrap()
        .join()
        .unwrap();
}

fn close_before_first_write_on_stack(case: CloseBeforeWriteCase) {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = TempRoot::new("sage-idle-close");
        fs::create_dir_all(root.path()).unwrap();
        let begin_send_injection = Arc::new(Mutex::new(None));
        let adapter_inbound_batch_injection = Arc::new(Mutex::new(None));
        let active_turn_lookups = Arc::new(AtomicUsize::new(0));
        let begin_send_for_store = Arc::clone(&begin_send_injection);
        let inbound_for_store = Arc::clone(&adapter_inbound_batch_injection);
        let lookups_for_store = Arc::clone(&active_turn_lookups);
        let SeededActivatedSession {
            database,
            project_id,
            chat_id,
            now_millis: now,
            publisher,
            journal,
            journal_task,
            scheduler,
            sessions,
            started,
            epoch,
            activation_journal,
            capabilities: _,
            external_session,
            owner,
            ready_projection_revision,
        } = seed_activated_session(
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
                begin_send: begin_send_for_store,
                adapter_inbound_batch: inbound_for_store,
                active_turn_lookups: lookups_for_store,
            },
        )
        .await;
        let ready = ActivationReceipt {
            projection_revision: ready_projection_revision,
        };
        let zero_checks = Arc::new(AtomicUsize::new(0));
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let deadline_clock = Arc::new(DeadlineClock::default());
        deadline_clock.set(now);
        let clock: Arc<dyn DriverClock> = if matches!(
            case,
            CloseBeforeWriteCase::ActiveProcessExitDeadline
                | CloseBeforeWriteCase::ActiveReadyForWriteProcessExitDeadline
                | CloseBeforeWriteCase::ActiveReaderEofThenProcessExitDeadline
                | CloseBeforeWriteCase::IdleReaderEofThenProcessExitDeadline
                | CloseBeforeWriteCase::IdleReaderEofDeadline
                | CloseBeforeWriteCase::IdlePendingConfigReaderEofDeadline
                | CloseBeforeWriteCase::ReusableReaderEofThenProcessExitDeadline
                | CloseBeforeWriteCase::ReusableReaderEofDeadline
                | CloseBeforeWriteCase::ReusablePendingConfigReaderEofDeadline
        ) {
            Arc::clone(&deadline_clock) as Arc<dyn DriverClock>
        } else {
            Arc::new(SystemDriverClock)
        };
        let completed = CompletedActivationDriverParts {
            parts: IdleActivationParts::new(
                first_turn_adapter(
                    Arc::clone(&cancel_count),
                    (case.final_stdout_injection().is_some()
                        || matches!(
                            case,
                            CloseBeforeWriteCase::ReusableReaderEofThenProcessExitDeadline
                                | CloseBeforeWriteCase::EarlyStdoutBeforeObservation
                                | CloseBeforeWriteCase::ReusableReaderEofDeadline
                                | CloseBeforeWriteCase::ReusablePendingConfigReaderEofDeadline
                                | CloseBeforeWriteCase::ReusableDeclinedHarnessStarts
                        ))
                    .then(|| AdapterIdentity {
                        binding_digest: [0x33; 32],
                        runtime_epoch: epoch,
                        session_id: started.session_id.clone(),
                        external_id: external_session.clone(),
                        turn_id: Some(ExternalId::new("externalTurn", "final-stdout").unwrap()),
                        turn_client_message_id: None,
                    }),
                    (case == CloseBeforeWriteCase::ReusableDeclinedHarnessStarts).then(|| {
                        AdapterIdentity {
                            binding_digest: [0x33; 32],
                            runtime_epoch: epoch,
                            session_id: started.session_id.clone(),
                            external_id: external_session.clone(),
                            turn_id: None,
                            turn_client_message_id: None,
                        }
                    }),
                ),
                activation_journal,
                Mapper,
                ActivatedSession {
                    binding_digest: if case == CloseBeforeWriteCase::Prepared {
                        [0; 32]
                    } else {
                        [0x33; 32]
                    },
                    project_id: project_id.clone(),
                    chat_id: chat_id.clone(),
                    session_id: started.session_id.clone(),
                    external_session_id: external_session,
                    runtime_epoch: epoch,
                    capabilities: capabilities(),
                    models: Vec::new(),
                    next_model_cursor: None,
                },
            ),
            idle_decoder: sage_acp_core::transport::IncrementalFrameDecoder::new(),
            transport: Transport(Mutex::new(VecDeque::new())),
            control: NoChildProcessControl {
                zero_checks: Arc::clone(&zero_checks),
                harness_error: case.harness_error(),
            },
            owner: owner.clone(),
            clock: Arc::clone(&clock),
        };
        let authority = Arc::new(Authority(idle_intent_snapshot(
            &owner,
            ready.projection_revision,
        )));
        let mailbox = Arc::new(DriverMailbox::new().unwrap());
        let context = FirstTurnWorkerContext {
            owner: owner.clone(),
            coordinator: SendCoordinator::new(authority, journal.clone(), publisher.clone()),
            journal: journal.clone(),
            publisher,
            clock,
            mailbox: Arc::clone(&mailbox),
            session_recovery: None,
            zero_sequence: std::sync::atomic::AtomicU64::new(0),
        };
        async fn submit_and_handle(
            mailbox: &DriverMailbox,
            context: &FirstTurnWorkerContext<Authority>,
            state: FirstTurnWorkerState<Adapter, Mapper, Transport, NoChildProcessControl>,
            command: WorkerCommand,
            label: &str,
        ) -> (
            FirstTurnWorkerState<Adapter, Mapper, Transport, NoChildProcessControl>,
            Result<WorkerReply, HostError>,
        ) {
            let response = mailbox.submit_worker(command).unwrap();
            let envelope = mailbox
                .wait_next_until(None, context.clock.as_ref())
                .unwrap()
                .expect(label);
            let ControlMessage::Worker(envelope) = envelope else {
                panic!("worker command")
            };
            let next = state.handle(context, envelope).await;
            let reply = response
                .recv_timeout(tree_termination_deadline())
                .expect(label);
            (next, reply)
        }

        fn prepare_prompt_cmd(
            owner: &RuntimeOwner,
            expected_projection_revision: ProjectionRevision,
            intent_id: &str,
            prompt_text: &str,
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
                    client_intent_id: ClientIntentId::parse(intent_id).unwrap(),
                    prompt: Prompt::new("prompt", prompt_text).unwrap(),
                    now_millis,
                },
                access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
            })
        }

        async fn drive_eof_deadline(
            state: FirstTurnWorkerState<Adapter, Mapper, Transport, NoChildProcessControl>,
            context: &FirstTurnWorkerContext<Authority>,
            mailbox: &Arc<DriverMailbox>,
            deadline_clock: &DeadlineClock,
            now: i64,
            with_process_exit: bool,
            label: &str,
        ) -> FirstTurnWorkerState<Adapter, Mapper, Transport, NoChildProcessControl> {
            let deadline = now
                + i64::try_from(sage_core::limits::LIMITS.deadlines_ms.tree_termination).unwrap();
            mailbox
                .signal_reader_terminal(ReaderTerminal::Eof)
                .unwrap();
            let reads_before_hook = deadline_clock.read_count();
            if with_process_exit {
                deadline_clock
                    .advance_after_next_read_with_process_exit(Arc::clone(mailbox), deadline);
            } else {
                deadline_clock.advance_after_next_read(deadline);
            }
            let (next, reason) = tokio::time::timeout(
                Duration::from_millis(50),
                super::live_runner::drive_for_test(state, context),
            )
            .await
            .expect(label);
            assert_eq!(deadline_clock.hook_read(), reads_before_hook + 1);
            assert_eq!(
                reason,
                if with_process_exit {
                    TreeExit::Exited { code: Some(17) }
                } else {
                    TreeExit::Exited { code: None }
                }
            );
            next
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

        let mut state = FirstTurnWorkerState::Idle(Box::new(completed));
        let mut context = Some(context);
        let run_case = async {
            if case == CloseBeforeWriteCase::IdlePendingConfigReaderEofDeadline {
                let deadline = now
                    + i64::try_from(sage_core::limits::LIMITS.deadlines_ms.tree_termination)
                        .unwrap();
                let reason = configured_runner_reaches_reader_eof_deadline(
                    state,
                    context.take().unwrap(),
                    Arc::clone(&mailbox),
                    owner.clone(),
                    Arc::clone(&deadline_clock),
                    deadline,
                );
                assert_eq!(reason, TreeExit::Exited { code: None });
                return;
            }
            if matches!(
                case,
                CloseBeforeWriteCase::IdleReaderEofThenProcessExitDeadline
                    | CloseBeforeWriteCase::IdleReaderEofDeadline
            ) {
                drive_eof_deadline(
                    state,
                    context.as_ref().unwrap(),
                    &mailbox,
                    &deadline_clock,
                    now,
                    case == CloseBeforeWriteCase::IdleReaderEofThenProcessExitDeadline,
                    "idle runner reaches the reader EOF deadline",
                )
                .await;
                return;
            }
            if case == CloseBeforeWriteCase::IdleReaderEofPrompt {
                let ctx = context.as_ref().unwrap();
                let response = mailbox
                    .submit_worker(prepare_prompt_cmd(
                        &owner,
                        ready.projection_revision,
                        "intent-eof-prompt",
                        "must-not-write-after-eof",
                        now + 3,
                    ))
                    .unwrap();
                let ControlMessage::Worker(command) = mailbox
                    .wait_next_until(None, ctx.clock.as_ref())
                    .unwrap()
                    .expect("queued prompt")
                else {
                    panic!("worker command")
                };
                signal_eof_and_expect(&mailbox, ctx.clock.as_ref());
                state = state.handle(ctx, command).await;
                assert!(matches!(
                    response.recv_timeout(tree_termination_deadline()),
                    Ok(Err(HostError::RecoveryRequired))
                ));
                assert!(matches!(state, FirstTurnWorkerState::Idle(_)));
                let turns: i64 = database
                    .connection()
                    .query_row(
                        "SELECT COUNT(*) FROM turns WHERE session_id=?1",
                        [started.session_id.as_str()],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(turns, 0);
                return;
            }
            if case == CloseBeforeWriteCase::IdleReaderEofClose {
                let ctx = context.as_ref().unwrap();
                let close = sage_acp_store::store::CloseSessionCommand {
                    project_id: project_id.clone(),
                    chat_id: chat_id.clone(),
                    expected_projection_revision: ready.projection_revision,
                    client_intent_id: ClientIntentId::parse("intent-eof-close").unwrap(),
                    session_id: started.session_id.clone(),
                    runtime_epoch: epoch,
                    now_millis: now + 3,
                };
                signal_eof_and_expect(&mailbox, ctx.clock.as_ref());
                let (next, reply) = submit_and_handle(
                    &mailbox,
                    ctx,
                    state,
                    WorkerCommand::BeginClose(close.clone()),
                    "queued begin close",
                )
                .await;
                state = next;
                assert!(matches!(reply, Ok(WorkerReply::Unit)));
                let (next, reply) = submit_and_handle(
                    &mailbox,
                    ctx,
                    state,
                    WorkerCommand::WaitZero {
                        owner: owner.clone(),
                    },
                    "queued wait zero",
                )
                .await;
                state = next;
                let Ok(WorkerReply::Zero(proof)) = reply else {
                    panic!("wait zero reply")
                };
                let (next, reply) = submit_and_handle(
                    &mailbox,
                    ctx,
                    state,
                    WorkerCommand::FinalizeClose {
                        command: close,
                        proof,
                    },
                    "queued finalize close",
                )
                .await;
                state = next;
                assert!(matches!(reply, Ok(WorkerReply::Unit)));
                assert!(matches!(state, FirstTurnWorkerState::Closed));
                return;
            }
            if case == CloseBeforeWriteCase::IdleExpiredUsageRead {
                let host = std::thread::spawn({
                    let mailbox = Arc::clone(&mailbox);
                    let owner = owner.clone();
                    move || {
                        let read = |deadline: Duration| {
                            let (sender, completion) = mpsc::sync_channel(1);
                            let response = mailbox
                                .submit_worker_until(
                                    WorkerCommand::NativeRpc {
                                        intent: sage_acp_core::goal::NativeRpcIntent {
                                            owner: owner.clone(),
                                            request:
                                                sage_acp_core::goal::NativeRpcRequest::UsageRead,
                                        },
                                        completion: crate::NativeRpcCompletionSink::new(
                                            move |result| drop(sender.send(result)),
                                        ),
                                    },
                                    Instant::now() + deadline,
                                )
                                .unwrap();
                            (response, completion)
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
                let (_, reason) = tokio::time::timeout(
                    tree_termination_deadline(),
                    super::live_runner::drive_for_test(state, context.as_ref().unwrap()),
                )
                .await
                .expect("idle runner settles the expired read before shutdown");
                assert!(matches!(host.join().unwrap(), Ok(Ok(WorkerReply::Unit))));
                assert_eq!(reason, TreeExit::ParentShutdown);
                return;
            }
            if case == CloseBeforeWriteCase::IdleReaderEofConfigure {
                let ctx = context.as_ref().unwrap();
                let completion_observation = Arc::new(Mutex::new(None));
                let observed_completion = Arc::clone(&completion_observation);
                let response = mailbox
                    .submit_worker(WorkerCommand::ConfigureSession {
                        intent: sage_acp_protocol::session_config::ConfigIntent {
                            owner: owner.clone(),
                            expected_config_revision:
                                sage_acp_protocol::session_config::ConfigRevision::first(),
                            mutation: sage_acp_protocol::session_config::ConfigMutation::Mode(
                                sage_acp_protocol::session_config::ConfigId::new("mode", "code")
                                    .unwrap(),
                            ),
                        },
                        completion: crate::ConfigCompletionSink::new(move |result| {
                            *observed_completion.lock().unwrap() = Some(result);
                        }),
                    })
                    .unwrap();
                let ControlMessage::Worker(command) = mailbox
                    .wait_next_until(None, ctx.clock.as_ref())
                    .unwrap()
                    .expect("queued configuration")
                else {
                    panic!("worker command")
                };
                signal_eof_and_expect(&mailbox, ctx.clock.as_ref());
                let (command, responder) = command.into_parts();
                let WorkerCommand::ConfigureSession { intent, completion } = command else {
                    panic!("configuration command")
                };
                let result = state.begin_configure(
                    ctx,
                    &intent,
                    Instant::now() + tree_termination_deadline(),
                );
                responder.respond(result.clone().map(|()| WorkerReply::Unit));
                completion.complete(result);
                assert!(matches!(
                    response.recv_timeout(tree_termination_deadline()),
                    Ok(Err(HostError::RecoveryRequired))
                ));
                assert_eq!(
                    completion_observation.lock().unwrap().take(),
                    Some(Err(HostError::RecoveryRequired))
                );
                assert!(!state.config_pending());
                return;
            }
            let expected_projection_revision = if case.prepares_turn() {
                let (next, reply) = submit_and_handle(
                    &mailbox,
                    context.as_ref().unwrap(),
                    state,
                    prepare_prompt_cmd(
                        &owner,
                        ready.projection_revision,
                        "intent-prepared-close-turn",
                        "must-not-write",
                        now + 3,
                    ),
                    "prepared close command",
                )
                .await;
                state = next;
                assert!(matches!(reply, Ok(WorkerReply::Prepared(_))));
                assert!(matches!(state, FirstTurnWorkerState::Prepared { .. }));
                sage_acp_store::store::load_chat_page(
                    &database.connection(),
                    project_id.clone(),
                    chat_id.clone(),
                    None,
                )
                .unwrap()
                .projection_revision
            } else {
                ready.projection_revision
            };
            if matches!(
                case,
                CloseBeforeWriteCase::PreparedEarlyStdout
                    | CloseBeforeWriteCase::PreparedEarlyFailedStdout
                    | CloseBeforeWriteCase::PreparedUnexpectedStdout
            ) {
                let frame: &[u8] = match case {
                    CloseBeforeWriteCase::PreparedEarlyStdout => br#"{"method":"mcpServer/startupStatus/updated","params":{"name":"sage-browser","threadId":"external-idle","status":"starting","error":null,"failureReason":null}}"#,
                    CloseBeforeWriteCase::PreparedEarlyFailedStdout => br#"{"method":"mcpServer/startupStatus/updated","params":{"name":"sage-browser","threadId":"external-idle","status":"failed","error":"browser helper unavailable","failureReason":null}}"#,
                    CloseBeforeWriteCase::PreparedUnexpectedStdout => br#"{"method":"turn/started","params":{"threadId":"external-idle","turn":{"id":"unexpected","status":"inProgress"}}}"#,
                    _ => unreachable!(),
                };
                let mut chunk = frame.to_vec();
                chunk.push(b'\n');
                mailbox.try_push_chunk(chunk).unwrap();
                let shutdown = if case == CloseBeforeWriteCase::PreparedUnexpectedStdout {
                    None
                } else {
                    let shutdown_mailbox = Arc::clone(&mailbox);
                    let dispatch_owner = owner.clone();
                    let turn_id = match &state {
                        FirstTurnWorkerState::Prepared { turn, .. } => {
                            turn.dispatch.turn_id().clone()
                        }
                        _ => panic!("prepared state"),
                    };
                    Some(std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(10));
                        let dispatch = shutdown_mailbox
                            .submit_worker(WorkerCommand::DispatchPrompt {
                                owner: dispatch_owner,
                                turn_id,
                            })
                            .unwrap();
                        assert!(matches!(
                            dispatch.recv_timeout(tree_termination_deadline()),
                            Ok(Ok(WorkerReply::Write(LiveWrite::Complete)))
                        ));
                        shutdown_mailbox
                            .submit_worker(WorkerCommand::Shutdown)
                            .unwrap()
                    }))
                };
                let (next, reason) = tokio::time::timeout(
                    Duration::from_millis(200),
                    super::live_runner::drive_for_test(state, context.as_ref().unwrap()),
                )
                .await
                .expect("prepared runner handles early status before shutdown");
                if let Some(shutdown) = shutdown {
                    drop(shutdown.join().unwrap());
                    assert_eq!(reason, TreeExit::ParentShutdown);
                    assert!(matches!(next, FirstTurnWorkerState::Active(_)));
                } else {
                    assert_eq!(reason, TreeExit::ProtocolFailure);
                    assert!(matches!(next, FirstTurnWorkerState::Prepared { .. }));
                }
                return;
            }
            if case == CloseBeforeWriteCase::PreparedReaderEofDispatch {
                let ctx = context.as_ref().unwrap();
                let turn_id = match &state {
                    FirstTurnWorkerState::Prepared { turn, .. } => turn.dispatch.turn_id().clone(),
                    _ => panic!("prepared state"),
                };
                let response = mailbox
                    .submit_worker(WorkerCommand::DispatchPrompt {
                        owner: owner.clone(),
                        turn_id,
                    })
                    .unwrap();
                let ControlMessage::Worker(command) = mailbox
                    .wait_next_until(None, ctx.clock.as_ref())
                    .unwrap()
                    .expect("queued prompt dispatch")
                else {
                    panic!("worker command")
                };
                signal_eof_and_expect(&mailbox, ctx.clock.as_ref());
                state = state.handle(ctx, command).await;
                assert!(matches!(
                    response.recv_timeout(tree_termination_deadline()),
                    Ok(Err(HostError::RecoveryRequired))
                ));
                assert!(matches!(state, FirstTurnWorkerState::Prepared { .. }));
                assert_eq!(
                    query_turn_state(&database, started.session_id.as_str()),
                    ("queued".to_owned(), "notWritten".to_owned())
                );
                return;
            }
            if case.dispatches_prompt() {
                if let Some(applied) = case.begin_send_injection() {
                    *begin_send_injection.lock().unwrap() = Some(applied);
                }
                let turn_id = match &state {
                    FirstTurnWorkerState::Prepared { turn, .. } => turn.dispatch.turn_id().clone(),
                    _ => panic!("prepared state"),
                };
                let (next, reply) = submit_and_handle(
                    &mailbox,
                    context.as_ref().unwrap(),
                    state,
                    WorkerCommand::DispatchPrompt {
                        owner: owner.clone(),
                        turn_id,
                    },
                    "commit-unknown dispatch command",
                )
                .await;
                state = next;
                if case.begin_send_injection().is_some() {
                    assert!(matches!(reply, Err(HostError::RecoveryRequired)));
                    assert!(matches!(
                        &state,
                        FirstTurnWorkerState::Active(active) if active.durable_mutation_unknown()
                    ));
                } else {
                    assert!(matches!(reply, Ok(WorkerReply::Write(_))));
                    assert!(matches!(&state, FirstTurnWorkerState::Active(_)));
                }
            }
            if case == CloseBeforeWriteCase::EarlyStdoutBeforeObservation {
                write_observation_tests::early_stdout_before_observation(
                    state,
                    context.as_mut().unwrap(),
                    &database,
                )
                .await;
                return;
            }
            if case == CloseBeforeWriteCase::ActiveReadyForWriteProcessExitDeadline {
                let turn_id = match &state {
                    FirstTurnWorkerState::Active(active) => active.turn.dispatch.turn_id().clone(),
                    _ => panic!("active state"),
                };
                let (next, reply) = submit_and_handle(
                    &mailbox,
                    context.as_ref().unwrap(),
                    state,
                    WorkerCommand::ObserveSend {
                        owner: owner.clone(),
                        turn_id,
                        observation: sage_acp_store::store::SendObservation::ZeroBytes,
                    },
                    "zero-byte observation command",
                )
                .await;
                state = next;
                assert!(matches!(reply, Ok(WorkerReply::Unit)));
                assert!(matches!(
                    &state,
                    FirstTurnWorkerState::Active(active)
                        if active.ready_for_write() && !active.stdout_allowed()
                ));
            }
            if case == CloseBeforeWriteCase::ActiveProcessExitDeadline {
                assert!(matches!(
                    &state,
                    FirstTurnWorkerState::Active(active)
                        if !active.ready_for_write() && !active.stdout_allowed()
                ));
            }
            if matches!(
                case,
                CloseBeforeWriteCase::ReusableReaderEofThenProcessExitDeadline
                    | CloseBeforeWriteCase::ReusableReaderEofDeadline
                    | CloseBeforeWriteCase::ReusablePendingConfigReaderEofDeadline
                    | CloseBeforeWriteCase::ReusableDeclinedHarnessStarts
            ) {
                let turn_id = match &state {
                    FirstTurnWorkerState::Active(active) => active.turn.dispatch.turn_id().clone(),
                    _ => panic!("active state"),
                };
                let (next, reply) = submit_and_handle(
                    &mailbox,
                    context.as_ref().unwrap(),
                    state,
                    WorkerCommand::ObserveSend {
                        owner: owner.clone(),
                        turn_id,
                        observation: sage_acp_store::store::SendObservation::CompleteBytes,
                    },
                    "complete-byte observation command",
                )
                .await;
                state = next;
                assert!(matches!(reply, Ok(WorkerReply::Unit)));
                mailbox.try_push_chunk(b"{}\n".to_vec()).unwrap();
                let cursor = match state {
                    FirstTurnWorkerState::Active(mut active) => {
                        active.turn.driver.run_next(mailbox.as_ref()).await.unwrap();
                        let cursor = active
                            .turn
                            .driver
                            .latest_durable_turn_cursor()
                            .cloned()
                            .expect("durable terminal cursor");
                        state = FirstTurnWorkerState::Active(active);
                        cursor
                    }
                    _ => panic!("active state"),
                };
                let (next, reply) = submit_and_handle(
                    &mailbox,
                    context.as_ref().unwrap(),
                    state,
                    WorkerCommand::AcceptTerminal {
                        owner: owner.clone(),
                        cursor,
                    },
                    "accept terminal command",
                )
                .await;
                state = next;
                assert!(matches!(reply, Ok(WorkerReply::Unit)));
                assert!(matches!(state, FirstTurnWorkerState::Reusable(_)));
                if case == CloseBeforeWriteCase::ReusableDeclinedHarnessStarts {
                    let declined_before = cancel_count.load(Ordering::SeqCst);
                    mailbox
                        .try_push_chunk(
                            b"{\"method\":\"harness/started\"}\n{\"method\":\"harness/started\"}\n"
                                .to_vec(),
                        )
                        .unwrap();
                    let shutdown = std::thread::spawn({
                        let mailbox = Arc::clone(&mailbox);
                        let cancel_count = Arc::clone(&cancel_count);
                        move || {
                            let deadline = Instant::now() + tree_termination_deadline();
                            while cancel_count.load(Ordering::SeqCst) < declined_before + 2
                                && Instant::now() < deadline
                            {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            mailbox.submit_worker(WorkerCommand::Shutdown).unwrap()
                        }
                    });
                    let (state, reason) = tokio::time::timeout(
                        tree_termination_deadline() * 2,
                        super::live_runner::drive_for_test(state, context.as_ref().unwrap()),
                    )
                    .await
                    .expect("the runner shuts down once asked");
                    drop(shutdown.join().unwrap());
                    assert_eq!(
                        cancel_count.load(Ordering::SeqCst),
                        declined_before + 2,
                        "both buffered starts are declined without further input"
                    );
                    assert_eq!(reason, TreeExit::Cancelled);
                    assert!(matches!(state, FirstTurnWorkerState::Reusable(_)));
                    return;
                }
                if case == CloseBeforeWriteCase::ReusablePendingConfigReaderEofDeadline {
                    let deadline = now
                        + i64::try_from(sage_core::limits::LIMITS.deadlines_ms.tree_termination)
                            .unwrap();
                    let reason = configured_runner_reaches_reader_eof_deadline(
                        state,
                        context.take().unwrap(),
                        Arc::clone(&mailbox),
                        owner.clone(),
                        Arc::clone(&deadline_clock),
                        deadline,
                    );
                    assert_eq!(reason, TreeExit::Exited { code: None });
                    return;
                }
                let next = drive_eof_deadline(
                    state,
                    context.as_ref().unwrap(),
                    &mailbox,
                    &deadline_clock,
                    now,
                    case == CloseBeforeWriteCase::ReusableReaderEofThenProcessExitDeadline,
                    "reusable runner reaches the reader EOF deadline",
                )
                .await;
                assert!(matches!(next, FirstTurnWorkerState::Reusable(_)));
                return;
            }
            if case == CloseBeforeWriteCase::ActiveReaderEofThenProcessExitDeadline {
                assert!(matches!(
                    &state,
                    FirstTurnWorkerState::Active(active)
                        if !active.ready_for_write() && !active.stdout_allowed()
                ));
                let next = drive_eof_deadline(
                    state,
                    context.as_ref().unwrap(),
                    &mailbox,
                    &deadline_clock,
                    now,
                    true,
                    "runner exits after the queued process exit is reconciled",
                )
                .await;
                let FirstTurnWorkerState::Active(active) = next else {
                    panic!("active state")
                };
                assert_eq!(
                    active.turn.driver.terminal_outcome().unwrap().reason,
                    sage_acp_protocol::lifecycle::TurnTerminalReason::HarnessExited
                );
                assert_eq!(
                    query_terminal_reason(&database, started.session_id.as_str()),
                    (
                        "harnessExited".to_owned(),
                        Some("harness process exited with code 17: usage limit reached".to_owned()),
                    )
                );
                return;
            }
            if matches!(
                case,
                CloseBeforeWriteCase::ActiveProcessExitDeadline
                    | CloseBeforeWriteCase::ActiveReadyForWriteProcessExitDeadline
            ) {
                mailbox
                    .signal_process_exit(TreeExit::Exited { code: Some(17) })
                    .unwrap();
                let FirstTurnWorkerState::Active(active) = &mut state else {
                    panic!("active state")
                };
                active.turn.driver.run_next(mailbox.as_ref()).await.unwrap();
                let deadline = active
                    .turn
                    .driver
                    .pending_exit_deadline_millis()
                    .expect("pending exit deadline");
                deadline_clock.set(deadline);
                let (_, reason) = tokio::time::timeout(
                    Duration::from_millis(50),
                    super::live_runner::drive_for_test(state, context.as_ref().unwrap()),
                )
                .await
                .expect("runner exits at the process-exit deadline");
                assert_eq!(reason, TreeExit::Exited { code: Some(17) });
                return;
            }
            if let Some(applied) = case.final_stdout_injection() {
                let turn_id = match &state {
                    FirstTurnWorkerState::Active(active) => active.turn.dispatch.turn_id().clone(),
                    _ => panic!("active state"),
                };
                let (next, reply) = submit_and_handle(
                    &mailbox,
                    context.as_ref().unwrap(),
                    state,
                    WorkerCommand::ObserveSend {
                        owner: owner.clone(),
                        turn_id,
                        observation: sage_acp_store::store::SendObservation::CompleteBytes,
                    },
                    "observe send command",
                )
                .await;
                state = next;
                assert!(matches!(reply, Ok(WorkerReply::Unit)));
                assert!(matches!(
                    &state,
                    FirstTurnWorkerState::Active(active) if active.stdout_allowed()
                ));
                *adapter_inbound_batch_injection.lock().unwrap() = Some(applied);
                mailbox
                    .signal_process_exit(TreeExit::Exited { code: Some(17) })
                    .unwrap();
                let FirstTurnWorkerState::Active(active) = &mut state else {
                    panic!("active state")
                };
                active.turn.driver.run_next(mailbox.as_ref()).await.unwrap();
                assert!(active.turn.driver.teardown_cause().is_none());
                mailbox.try_push_chunk(b"{}\n".to_vec()).unwrap();
                let (state, reason) =
                    super::live_runner::drive_for_test(state, context.as_ref().unwrap()).await;
                assert_eq!(reason, TreeExit::Exited { code: Some(17) });
                assert!(adapter_inbound_batch_injection.lock().unwrap().is_none());
                let FirstTurnWorkerState::Active(active) = state else {
                    panic!("active state")
                };
                assert_eq!(
                    active.turn.driver.terminal_outcome().unwrap().reason,
                    sage_acp_protocol::lifecycle::TurnTerminalReason::HarnessExited
                );
                assert!(!active.durable_mutation_unknown());
                assert_eq!(active_turn_lookups.load(Ordering::SeqCst), 1);
                let expected = if applied {
                    ("completed".to_owned(), "correlated".to_owned())
                } else {
                    ("deliveryUnknown".to_owned(), "completeBytes".to_owned())
                };
                assert_eq!(
                    query_turn_state(&database, started.session_id.as_str()),
                    expected
                );
                if !applied {
                    assert_eq!(
                        query_terminal_reason(&database, started.session_id.as_str()),
                        (
                            "harnessExited".to_owned(),
                            Some("harness process exited with code 17".to_owned()),
                        )
                    );
                    let page = sage_acp_store::store::load_chat_page(
                        &database.connection(),
                        project_id.clone(),
                        chat_id.clone(),
                        None,
                    )
                    .unwrap();
                    assert_eq!(
                        page.turns.as_slice()[0].terminal_reason,
                        Some(sage_acp_store::projection::TurnTerminalReasonProjection {
                            kind: sage_acp_protocol::lifecycle::TurnTerminalReason::HarnessExited,
                            message: Some("harness process exited with code 17".to_owned()),
                            remediation: None,
                            resets_at_ms: None,
                        })
                    );
                }
                assert_eq!(cancel_count.load(Ordering::SeqCst), 0);
                return;
            }
            let close = sage_acp_store::store::CloseSessionCommand {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                expected_projection_revision,
                client_intent_id: ClientIntentId::parse("intent-idle-close").unwrap(),
                session_id: started.session_id.clone(),
                runtime_epoch: epoch,
                now_millis: now + 4,
            };
            let ctx = context.as_ref().unwrap();
            if case == CloseBeforeWriteCase::Prepared {
                let mut foreign = close.clone();
                foreign.runtime_epoch = RuntimeEpoch::new(2).unwrap();
                let (next, reply) = submit_and_handle(
                    &mailbox,
                    ctx,
                    state,
                    WorkerCommand::BeginClose(foreign),
                    "foreign prepared close command",
                )
                .await;
                state = next;
                assert!(matches!(reply, Err(HostError::Intent)));
                assert!(matches!(state, FirstTurnWorkerState::Prepared { .. }));
            }
            let (next, reply) = submit_and_handle(
                &mailbox,
                ctx,
                state,
                WorkerCommand::BeginClose(close.clone()),
                "begin close command",
            )
            .await;
            state = next;
            match reply {
                Ok(WorkerReply::Unit) => {}
                Err(error) => match &state {
                    FirstTurnWorkerState::Recovery(recovery) => match recovery.as_ref() {
                        FirstTurnWorkerRecovery::BeginClose(failure) => {
                            panic!("begin close failed: {error:?}: {:?}", failure.error)
                        }
                        _ => panic!("begin close failed in another recovery: {error:?}"),
                    },
                    _ => panic!("begin close failed without recovery: {error:?}"),
                },
                _ => panic!("begin close reply"),
            }
            let (next, reply) = submit_and_handle(
                &mailbox,
                ctx,
                state,
                WorkerCommand::WaitZero {
                    owner: owner.clone(),
                },
                "wait zero command",
            )
            .await;
            state = next;
            let Ok(WorkerReply::Zero(proof)) = reply else {
                panic!("zero proof")
            };
            let (next, reply) = submit_and_handle(
                &mailbox,
                ctx,
                state,
                WorkerCommand::FinalizeClose {
                    command: close.clone(),
                    proof,
                },
                "finalize close command",
            )
            .await;
            state = next;
            match reply {
                Ok(WorkerReply::Unit) => {}
                Err(error) => match &state {
                    FirstTurnWorkerState::Recovery(recovery) => match recovery.as_ref() {
                        FirstTurnWorkerRecovery::Finalize(failure) => {
                            panic!("finalize close failed: {error:?}: {:?}", failure.error)
                        }
                        _ => panic!("finalize close failed in another recovery: {error:?}"),
                    },
                    _ => panic!("finalize close failed without recovery: {error:?}"),
                },
                _ => panic!("finalize close reply"),
            }
            assert!(matches!(state, FirstTurnWorkerState::Closed));
            assert_eq!(zero_checks.load(Ordering::SeqCst), 1);
            assert_eq!(cancel_count.load(Ordering::SeqCst), 0);
            assert!(scheduler.active().is_none());
            let session: (String, String) = database
                .connection()
                .query_row(
                    "SELECT state,residency FROM agent_sessions WHERE id=?1",
                    [started.session_id.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(session, ("closed".to_owned(), "cold".to_owned()));
            let epoch_state: (String, Option<String>) = database
                .connection()
                .query_row(
                    "SELECT state,exit_kind FROM session_runtime_epochs WHERE session_id=?1 AND runtime_epoch=?2",
                    rusqlite::params![started.session_id.as_str(), epoch.get() as i64],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(epoch_state, ("exited".to_owned(), Some("userClose".to_owned())));
            let counts: (i64, i64, i64, i64) = database
                .connection()
                .query_row(
                    "SELECT
                       (SELECT COUNT(*) FROM turns WHERE session_id=?1),
                       (SELECT COUNT(*) FROM session_facts WHERE session_id=?1 AND kind='sessionCloseIntent'),
                       (SELECT COUNT(*) FROM session_facts WHERE session_id=?1 AND kind='closeFinalized'),
                       (SELECT COUNT(*) FROM session_facts WHERE session_id=?1 AND kind='turnCancelIntent')",
                    [started.session_id.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .unwrap();
            assert_eq!(counts, (i64::from(case.prepares_turn()), 1, 1, 0));
            if case.prepares_turn() {
                let expected = match case {
                    CloseBeforeWriteCase::BeginSendAppliedUnknown => {
                        ("deliveryUnknown".to_owned(), "possibleBytes".to_owned())
                    }
                    _ => ("cancelled".to_owned(), "notWritten".to_owned()),
                };
                assert_eq!(
                    query_turn_state(&database, started.session_id.as_str()),
                    expected
                );
            }
            let send_started: i64 = database
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM session_facts WHERE session_id=?1 AND kind='sendStarted'",
                    [started.session_id.as_str()],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(
                send_started,
                i64::from(case == CloseBeforeWriteCase::BeginSendAppliedUnknown)
            );
        };
        run_case.await;
        drop(context);
        drop(sessions);
        drop(scheduler);
        drop(journal);
        journal_task.finish();
        drop(database);
    });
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
