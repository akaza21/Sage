use sage_acp_core::Prompt;
use sage_acp_protocol::{
    contract::{ClientIntentId, RequiredText, SageProjectId, SageServerRequestId, SageTurnId},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};
use sage_acp_store::{AdapterTurnCursor, CloseSessionCommand, PrepareTurnCommand, SendObservation};
use std::{sync::mpsc, time::Instant};

mod command;
mod notification;
pub(crate) use notification::{StartNotification, TerminalNotification};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostState {
    Cold,
    Idle,
    Running,
    Draining,
    Recovery,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptWrite {
    Complete,
    ZeroBytes,
    PossibleBytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOutcome {
    Activated,
    PromptAccepted,
    SteerQueued,
    CancelQueued,
    PermissionResolved,
    SessionConfigured,
    TurnStarted,
    TurnTerminal,
    BackgroundTurnContinues,
    ProjectSwitchObserved,
    CloseStarted,
    Closed,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostError {
    #[error("the bounded runtime-host queue is full")]
    Capacity,
    #[error("{0}")]
    RepositoryBusy(sage_acp_store::RepositoryPause),
    #[error("the runtime host is unavailable")]
    Unavailable,
    #[error("the runtime-host intent is stale or foreign")]
    Intent,
    #[error("the runtime host cannot accept this command in its current state")]
    State,
    #[error("the harness rejected the session configuration mutation")]
    ConfigMutationRejected,
    #[error("the harness rejected the native Goal mutation")]
    GoalMutationRejected,
    #[error("the harness requires sign-in before it can continue")]
    SignInRequired,
    #[error("{0}")]
    PromptRefused(&'static str),
    #[error("prompt delivery may have written bytes and cannot be replayed")]
    DeliveryUnknown,
    #[error("the one permitted zero-byte prompt retry is exhausted")]
    RetryExhausted,
    #[error("runtime ownership requires authoritative recovery")]
    RecoveryRequired,
    #[error("the runtime operation exceeded its bounded deadline")]
    Deadline,
    #[error("the runtime operation's deadline passed before it was sent")]
    NotDispatched,
    #[error("the Steer acknowledgement timed out; the message may have been delivered")]
    SteerOutcomeUnknown,
    #[error("the agent closed this request before your answer arrived, so nothing was sent")]
    PermissionWithdrawn,
    #[error("the runtime host is closed")]
    Closed,
}

impl HostError {
    pub(crate) fn refused_before_prepare(&self) -> bool {
        matches!(
            self,
            Self::Capacity | Self::Intent | Self::RepositoryBusy(_) | Self::PromptRefused(_)
        )
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct HostPromptIntent {
    pub command: PrepareTurnCommand,
    pub access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
}

impl HostPromptIntent {
    pub fn owner(&self) -> RuntimeOwner {
        self.command.owner.clone()
    }

    pub(crate) fn actual_bytes(&self) -> usize {
        owner_bytes(&self.command.owner)
            + self.command.client_intent_id.as_str().len()
            + self.command.prompt.retained_bytes()
            + size_of::<u64>() * 2
    }
}

pub(crate) fn owner_bytes(owner: &RuntimeOwner) -> usize {
    owner.id_bytes() + size_of::<u64>()
}

#[derive(Clone, PartialEq, Eq)]
pub struct HostCancelIntent {
    pub owner: RuntimeOwner,
    pub turn_id: SageTurnId,
    pub client_intent_id: ClientIntentId,
    pub now_millis: i64,
}

impl HostCancelIntent {
    pub(crate) fn actual_bytes(&self) -> usize {
        owner_bytes(&self.owner)
            + self.turn_id.as_str().len()
            + self.client_intent_id.as_str().len()
            + size_of::<i64>()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct HostSteerIntent {
    pub owner: RuntimeOwner,
    pub turn_id: SageTurnId,
    pub prompt: Prompt,
    pub client_message_id: RequiredText<512>,
}

impl HostSteerIntent {
    pub(crate) fn actual_bytes(&self) -> usize {
        owner_bytes(&self.owner)
            + self.turn_id.as_str().len()
            + self.prompt.retained_bytes()
            + self.client_message_id.as_str().len()
    }
}

pub(crate) fn close_bytes(command: &CloseSessionCommand) -> usize {
    owner_bytes(&command.owner)
        + command.client_intent_id.as_str().len()
        + size_of::<u64>()
        + size_of::<i64>()
}

#[derive(Clone, PartialEq, Eq)]
pub struct HostCloseIntent {
    pub command: CloseSessionCommand,
}

impl HostCloseIntent {
    pub fn owner(&self) -> RuntimeOwner {
        self.command.owner.clone()
    }
}

type OperationCompletionCallback<T> = Box<dyn FnOnce(Result<T, HostError>) + Send + 'static>;

pub struct OperationCompletionSink<T>(Option<OperationCompletionCallback<T>>);
pub type ConfigCompletionSink = OperationCompletionSink<()>;
pub type SteerCompletionSink = OperationCompletionSink<()>;
pub type NativeRpcCompletionSink = OperationCompletionSink<sage_acp_core::NativeRpcReply>;

impl<T> OperationCompletionSink<T> {
    pub fn new(complete: impl FnOnce(Result<T, HostError>) + Send + 'static) -> Self {
        Self(Some(Box::new(complete)))
    }

    pub fn complete(mut self, result: Result<T, HostError>) {
        if let Some(complete) = self.0.take() {
            complete(result);
        }
    }
}

impl<T> Drop for OperationCompletionSink<T> {
    fn drop(&mut self) {
        if let Some(complete) = self.0.take() {
            complete(Err(HostError::Closed));
        }
    }
}

pub(super) struct Completion {
    pub(super) id: u64,
    pub(super) result: Result<HostReply, HostError>,
}

impl Completion {
    pub(super) fn answers(&self, pending: &Option<PendingOperation>) -> bool {
        pending
            .as_ref()
            .is_some_and(|pending| pending.id == self.id)
    }
}

pub(super) struct PendingOperation {
    pub(super) id: u64,
    pub(super) reply: mpsc::SyncSender<Result<HostReply, HostError>>,
    pub(super) deadline: Instant,
    /// The agent's state stays known when this one runs out of time.
    pub(super) passive: bool,
}

pub(super) struct Pending<T> {
    pub(super) intent: T,
    pub(super) begun: bool,
}

impl<T: Clone> Pending<T> {
    pub(super) fn new(intent: &T, begun: bool) -> Self {
        Self {
            intent: intent.clone(),
            begun,
        }
    }
}

pub trait RuntimeEngine: Send + 'static {
    fn begin_native_rpc(
        &mut self,
        _intent: &sage_acp_core::NativeRpcIntent,
        _deadline: Instant,
        completion: NativeRpcCompletionSink,
    ) -> Result<(), HostError> {
        completion.complete(Err(HostError::State));
        Ok(())
    }
    fn begin_configure_session(
        &mut self,
        _intent: &sage_acp_protocol::session_config::ConfigIntent,
        _deadline: Instant,
        completion: ConfigCompletionSink,
    ) -> Result<(), HostError> {
        completion.complete(Err(HostError::State));
        Ok(())
    }
    fn abandon_configuration(&mut self, _deadline: Instant) {}
    fn resolve_permission(
        &mut self,
        _owner: &RuntimeOwner,
        _request_id: &SageServerRequestId,
        _decision: PermissionDecision,
    ) -> Result<(), HostError> {
        Err(HostError::State)
    }
    fn activate(&mut self, owner: &RuntimeOwner) -> Result<(), HostError>;
    fn prepare_prompt(&mut self, intent: &HostPromptIntent) -> Result<SageTurnId, HostError>;
    fn dispatch_prompt(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<PromptWrite, HostError>;
    fn begin_steer(
        &mut self,
        _intent: &HostSteerIntent,
        _deadline: Instant,
        completion: SteerCompletionSink,
    ) -> Result<(), HostError> {
        completion.complete(Err(HostError::State));
        Ok(())
    }
    fn retry_prompt(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        self.dispatch_prompt(owner, turn_id)
    }
    fn observe_send(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        observation: SendObservation,
    ) -> Result<(), HostError>;
    fn begin_cancel(&mut self, intent: &HostCancelIntent) -> Result<(), HostError>;
    fn dispatch_cancel(&mut self, intent: &HostCancelIntent) -> Result<(), HostError>;
    fn accept_terminal(&mut self, cursor: &AdapterTurnCursor) -> Result<(), HostError>;
    fn accept_latest_completed(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_close(&mut self, intent: &HostCloseIntent) -> Result<(), HostError>;
    fn converge_zero(&mut self, intent: &HostCloseIntent) -> Result<(), HostError>;
    fn finalize_close(&mut self, intent: &HostCloseIntent) -> Result<(), HostError>;
    fn begin_park(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    fn park_zero(&mut self, _deadline: Instant) -> Result<(), HostError> {
        Ok(())
    }
    fn shutdown(&mut self, deadline: Instant) -> Result<(), HostError>;
}

pub trait RuntimeShutdownRecovery: Send + Sync {
    fn shutdown_recovery_before(
        &self,
        deadline: Instant,
    ) -> Result<sage_acp_core::ZeroProcessToken, HostError>;
}

pub(super) enum HostCommand {
    ConfigureSession(sage_acp_protocol::session_config::ConfigIntent),
    ConfigureNextTurn(sage_acp_protocol::session_config::ConfigIntent),
    NativeRpc(sage_acp_core::NativeRpcIntent),
    ResolvePermission {
        owner: RuntimeOwner,
        request_id: SageServerRequestId,
        decision: PermissionDecision,
    },
    Activate(RuntimeOwner),
    PreparePrompt(HostPromptIntent),
    DispatchPrompt {
        owner: RuntimeOwner,
        turn_id: SageTurnId,
    },
    Steer(HostSteerIntent),
    Cancel(HostCancelIntent),
    TurnStarted {
        owner: RuntimeOwner,
        turn_id: SageTurnId,
    },
    Terminal {
        owner: RuntimeOwner,
        cursor: AdapterTurnCursor,
    },
    ProjectSwitched(SageProjectId),
    State,
    BeginClose(HostCloseIntent),
    FinishClose(HostCloseIntent),
    RecoverClose(HostCloseIntent),
    AcceptDurableCompleted,
    BeginPark,
    FinishPark,
    Shutdown,
}

pub(super) enum HostReply {
    Outcome(HostOutcome),
    NativeRpc(sage_acp_core::NativeRpcReply),
    Prepared(SageTurnId),
    State(HostState),
}

impl HostReply {
    pub(super) fn outcome(self) -> Result<HostOutcome, HostError> {
        match self {
            Self::Outcome(outcome) => Ok(outcome),
            _ => Err(HostError::State),
        }
    }
}
