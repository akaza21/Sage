use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use crate::{
    ConfigCompletionSink, HostCancelIntent, HostError, HostPromptIntent, HostSteerIntent,
    NativeRpcCompletionSink, PromptWrite, SteerCompletionSink,
    deadline::monotonic_deadline_millis,
    runtime_host::{close_bytes, owner_bytes},
};
use sage_acp_core::TreeExit;
use sage_acp_protocol::{
    contract::{SageServerRequestId, SageTurnId},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};
use sage_acp_store::{AdapterTurnCursor, CloseSessionCommand, SendObservation};

use super::{ControlMessage, DriverMailbox, MailboxError};

mod port;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkerZeroProof {
    pub(super) owner: RuntimeOwner,
    pub(super) token: u64,
}

pub(crate) enum WorkerCommand {
    ConfigureSession {
        intent: sage_acp_protocol::session_config::ConfigIntent,
        completion: ConfigCompletionSink,
    },
    NativeRpc {
        intent: sage_acp_core::NativeRpcIntent,
        completion: NativeRpcCompletionSink,
    },
    AbandonConfiguration {
        owner: RuntimeOwner,
    },
    ResolvePermission {
        owner: RuntimeOwner,
        request_id: SageServerRequestId,
        decision: PermissionDecision,
    },
    PreparePrompt(HostPromptIntent),
    DispatchPrompt {
        owner: RuntimeOwner,
        turn_id: SageTurnId,
    },
    Steer {
        intent: HostSteerIntent,
        completion: SteerCompletionSink,
    },
    ObserveSend {
        owner: RuntimeOwner,
        turn_id: SageTurnId,
        observation: SendObservation,
    },
    BeginCancel(HostCancelIntent),
    DispatchCancel(HostCancelIntent),
    AcceptTerminal {
        owner: RuntimeOwner,
        cursor: AdapterTurnCursor,
    },
    AcceptLatestCompleted,
    BeginClose(CloseSessionCommand),
    WaitZero {
        owner: RuntimeOwner,
    },
    FinalizeClose {
        command: CloseSessionCommand,
        proof: WorkerZeroProof,
    },
    BeginPark,
    ParkAfterZero {
        owner: RuntimeOwner,
    },
    Shutdown,
}

pub(crate) enum WorkerReply {
    Prepared(SageTurnId),
    Write(PromptWrite),
    Unit,
    Zero(WorkerZeroProof),
}

impl WorkerReply {
    fn unit(self) -> Result<(), HostError> {
        match self {
            Self::Unit => Ok(()),
            _ => Err(HostError::State),
        }
    }
}

pub(crate) struct WorkerEnvelope {
    pub(super) command: WorkerCommand,
    pub(super) reply: mpsc::SyncSender<Result<WorkerReply, HostError>>,
    pub(super) deadline: Instant,
}

pub(crate) struct WorkerResponder(pub(super) mpsc::SyncSender<Result<WorkerReply, HostError>>);

impl WorkerCommand {
    fn deadline_millis(&self) -> u64 {
        use sage_core::limits::LIMITS;
        match self {
            Self::DispatchCancel(_) => LIMITS.deadlines_ms.cancel_dispatch,
            Self::BeginCancel(_)
            | Self::AcceptTerminal { .. }
            | Self::AcceptLatestCompleted
            | Self::BeginClose(_)
            | Self::WaitZero { .. }
            | Self::FinalizeClose { .. }
            | Self::BeginPark
            | Self::ParkAfterZero { .. }
            | Self::Shutdown => sage_acp_core::close_budget_ms(),
            Self::ConfigureSession { .. }
            | Self::NativeRpc { .. }
            | Self::AbandonConfiguration { .. }
            | Self::ResolvePermission { .. }
            | Self::PreparePrompt(_)
            | Self::DispatchPrompt { .. }
            | Self::Steer { .. }
            | Self::ObserveSend { .. } => LIMITS.deadlines_ms.ordinary_rpc,
        }
    }

    fn carries_prompt(&self) -> bool {
        matches!(self, Self::PreparePrompt(_) | Self::Steer { .. })
    }

    fn is_control(&self) -> bool {
        !matches!(
            self,
            Self::ConfigureSession { .. }
                | Self::NativeRpc { .. }
                | Self::PreparePrompt(_)
                | Self::DispatchPrompt { .. }
                | Self::Steer { .. }
        )
    }

    fn actual_bytes(&self) -> usize {
        match self {
            Self::ConfigureSession { intent, .. } => intent.actual_bytes(),
            Self::NativeRpc { intent, .. } => intent.actual_bytes(),
            Self::AbandonConfiguration { owner }
            | Self::WaitZero { owner }
            | Self::ParkAfterZero { owner } => owner_bytes(owner) + 1,
            Self::ResolvePermission {
                owner,
                request_id,
                decision,
            } => {
                let answers = match decision {
                    PermissionDecision::Answer(answers) => answers.retained_bytes(),
                    _ => 0,
                };
                owner_bytes(owner) + request_id.as_str().len() + answers + 1
            }
            Self::PreparePrompt(intent) => intent.actual_bytes(),
            Self::DispatchPrompt { owner, turn_id } | Self::ObserveSend { owner, turn_id, .. } => {
                owner_bytes(owner) + turn_id.as_str().len() + size_of::<SendObservation>()
            }
            Self::Steer { intent, .. } => intent.actual_bytes(),
            Self::BeginCancel(intent) | Self::DispatchCancel(intent) => intent.actual_bytes(),
            Self::AcceptTerminal { owner, cursor } => {
                owner_bytes(owner) + cursor.turn_id().as_str().len() + 32
            }
            Self::BeginClose(command) => close_bytes(command),
            Self::FinalizeClose { command, proof } => {
                close_bytes(command) + owner_bytes(&proof.owner) + 16
            }
            Self::AcceptLatestCompleted | Self::BeginPark | Self::Shutdown => 1,
        }
    }
}

impl DriverMailbox {
    pub(crate) fn submit_worker(
        &self,
        command: WorkerCommand,
    ) -> Result<mpsc::Receiver<Result<WorkerReply, HostError>>, MailboxError> {
        let deadline = Instant::now() + Duration::from_millis(command.deadline_millis());
        self.submit_worker_until(command, deadline)
    }

    pub(super) fn submit_worker_until(
        &self,
        command: WorkerCommand,
        deadline: Instant,
    ) -> Result<mpsc::Receiver<Result<WorkerReply, HostError>>, MailboxError> {
        let bytes = command.actual_bytes();
        let control = command.is_control();
        let prompt = command.carries_prompt();
        let deadline_millis =
            monotonic_deadline_millis(deadline.saturating_duration_since(Instant::now()));
        let mut retained = Some(command);
        let mut response = None;
        let build = || {
            let (reply, receiver) = mpsc::sync_channel(1);
            response = Some(receiver);
            ControlMessage::Worker(WorkerEnvelope {
                command: retained.take().expect("worker command retained"),
                reply,
                deadline,
            })
        };
        if control {
            self.try_push_control(bytes, deadline_millis, build)?;
        } else {
            self.try_push_data(bytes, prompt, build)?;
        }
        response.ok_or(MailboxError::Closed)
    }
}

fn map_mailbox(error: MailboxError) -> HostError {
    match error {
        MailboxError::Full | MailboxError::InvalidChunk => HostError::Capacity,
        MailboxError::Closed => HostError::Closed,
    }
}

pub struct ProcessLivePort {
    pub(super) owner: RuntimeOwner,
    mailbox: Arc<DriverMailbox>,
    deadline_abort: Arc<dyn WorkerDeadlineAbort>,
    pub(super) managed_runner: Option<Arc<super::LiveRunnerHandle>>,
    zero_proof: Option<WorkerZeroProof>,
    #[cfg(any(test, feature = "test-support"))]
    finish_park_failure: bool,
}

pub(crate) trait WorkerDeadlineAbort: Send + Sync + 'static {
    fn request_termination(&self, reason: TreeExit);
}

impl<F: Fn(TreeExit) + Send + Sync + 'static> WorkerDeadlineAbort for F {
    fn request_termination(&self, reason: TreeExit) {
        self(reason);
    }
}

impl ProcessLivePort {
    #[cfg(test)]
    pub(crate) fn new(
        owner: RuntimeOwner,
        mailbox: Arc<DriverMailbox>,
        deadline_abort: Arc<dyn WorkerDeadlineAbort>,
    ) -> Self {
        Self {
            owner,
            mailbox,
            deadline_abort,
            managed_runner: None,
            zero_proof: None,
            #[cfg(any(test, feature = "test-support"))]
            finish_park_failure: false,
        }
    }

    pub fn new_managed(owner: RuntimeOwner, runner: Arc<super::LiveRunnerHandle>) -> Self {
        let mailbox = runner.mailbox();
        let deadline_abort: Arc<dyn WorkerDeadlineAbort> = runner.clone();
        Self {
            owner,
            mailbox,
            deadline_abort,
            managed_runner: Some(runner),
            zero_proof: None,
            #[cfg(any(test, feature = "test-support"))]
            finish_park_failure: false,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_finish_park_failure(&mut self) {
        self.finish_park_failure = true;
    }

    pub(super) fn call(&self, command: WorkerCommand) -> Result<WorkerReply, HostError> {
        let deadline = Instant::now() + Duration::from_millis(command.deadline_millis());
        self.call_until(command, deadline)
    }

    pub(super) fn call_until(
        &self,
        command: WorkerCommand,
        deadline: Instant,
    ) -> Result<WorkerReply, HostError> {
        let started = Instant::now();
        let kind = match &command {
            WorkerCommand::PreparePrompt(_) => "prepare_prompt",
            WorkerCommand::DispatchPrompt { .. } => "dispatch_prompt",
            WorkerCommand::ObserveSend { .. } => "observe_send",
            _ => "control",
        };
        let budget_ms = deadline.saturating_duration_since(started).as_millis();
        let response = self
            .mailbox
            .submit_worker_until(command, deadline)
            .map_err(map_mailbox)
            .inspect_err(|error| {
                crate::prompt_diagnostics::failed(
                    "port.submit",
                    started,
                    error,
                    (kind, budget_ms, self.mailbox.diagnostic_state()),
                );
            })?;
        match response.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(reply) => reply,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.mailbox.close();
                self.deadline_abort.request_termination(TreeExit::Deadline);
                Err(HostError::Deadline)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(HostError::Closed),
        }
        .inspect_err(|error| {
            crate::prompt_diagnostics::failed(
                "port.reply",
                started,
                error,
                (kind, budget_ms, self.mailbox.diagnostic_state()),
            );
        })
    }
}
