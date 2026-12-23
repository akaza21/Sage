use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use sage_acp_core::PromptSendError;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::AdapterTurnCursor;

use super::super::bounded_thread::{BoundedThread, ThreadWaitError};
pub(crate) use super::types::{StartNotification, TerminalNotification};

use super::types::HostState;
use super::{
    actor::Actor,
    mailbox::{Envelope, HostMailbox},
    types::{
        HostCancelIntent, HostCloseIntent, HostCommand, HostError, HostOutcome, HostPromptIntent,
        HostReply, RuntimeEngine, RuntimeShutdownRecovery,
    },
};

pub struct RuntimeHost {
    pub(super) mailbox: Arc<HostMailbox>,
    thread: Mutex<Option<BoundedThread>>,
    pub lifecycle: AtomicU8,
    shutdown_recovery: Option<Arc<dyn RuntimeShutdownRecovery>>,
    controls: host_control_gate::ControlGate,
    #[cfg(any(test, feature = "test-support", all(windows, feature = "fixture")))]
    timeout_override: Option<TimeoutOverride>,
    #[cfg(any(test, feature = "test-support"))]
    timeout_override_suspended: std::sync::atomic::AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    pub last_shutdown_phase: Mutex<&'static str>,
}

#[cfg(any(test, feature = "test-support", all(windows, feature = "fixture")))]
#[derive(Clone, Copy)]
enum TimeoutOverride {
    #[cfg(any(test, feature = "test-support"))]
    Duration(Duration),
    #[cfg_attr(
        not(all(windows, feature = "fixture")),
        expect(dead_code, reason = "only the Windows fixture lane sets a deadline")
    )]
    Deadline {
        operation: Instant,
        cleanup: Instant,
    },
}

#[path = "host_session_config.rs"]
mod host_session_config;

#[path = "host_control_gate.rs"]
mod host_control_gate;
pub use host_control_gate::IdleParkClaim;

#[path = "host_dispatch.rs"]
mod host_dispatch;

impl RuntimeHost {
    #[cfg(any(test, feature = "test-support"))]
    pub fn start<E: RuntimeEngine>(engine: E) -> Result<Self, HostError> {
        Self::start_inner(engine, None, None)
    }

    pub fn start_with_shutdown_recovery<E, R>(
        engine: E,
        shutdown_recovery: Arc<R>,
    ) -> Result<Self, HostError>
    where
        E: RuntimeEngine,
        R: RuntimeShutdownRecovery + 'static,
    {
        let shutdown_recovery: Arc<dyn RuntimeShutdownRecovery> = shutdown_recovery;
        Self::start_inner(engine, None, Some(shutdown_recovery))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn start_with_timeout<E: RuntimeEngine>(
        engine: E,
        timeout: Duration,
    ) -> Result<Self, HostError> {
        Self::start_inner(engine, Some(TimeoutOverride::Duration(timeout)), None)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn start_with_timeout_and_shutdown_recovery<E, R>(
        engine: E,
        timeout: Duration,
        shutdown_recovery: Arc<R>,
    ) -> Result<Self, HostError>
    where
        E: RuntimeEngine,
        R: RuntimeShutdownRecovery + 'static,
    {
        let shutdown_recovery: Arc<dyn RuntimeShutdownRecovery> = shutdown_recovery;
        Self::start_inner(
            engine,
            Some(TimeoutOverride::Duration(timeout)),
            Some(shutdown_recovery),
        )
    }

    #[cfg(all(any(test, feature = "test-support"), windows, feature = "fixture"))]
    pub fn start_with_deadline<E: RuntimeEngine>(
        engine: E,
        operation: Instant,
        cleanup: Instant,
    ) -> Result<Self, HostError> {
        Self::start_inner(
            engine,
            Some(TimeoutOverride::Deadline { operation, cleanup }),
            None,
        )
    }

    #[cfg(all(windows, feature = "fixture"))]
    pub fn start_with_deadline_and_shutdown_recovery<E, R>(
        engine: E,
        operation: Instant,
        cleanup: Instant,
        shutdown_recovery: Arc<R>,
    ) -> Result<Self, HostError>
    where
        E: RuntimeEngine,
        R: RuntimeShutdownRecovery + 'static,
    {
        let shutdown_recovery: Arc<dyn RuntimeShutdownRecovery> = shutdown_recovery;
        Self::start_inner(
            engine,
            Some(TimeoutOverride::Deadline { operation, cleanup }),
            Some(shutdown_recovery),
        )
    }

    fn start_inner<E: RuntimeEngine>(
        engine: E,
        #[cfg(any(test, feature = "test-support", all(windows, feature = "fixture")))]
        timeout_override: Option<TimeoutOverride>,
        #[cfg(not(any(test, feature = "test-support", all(windows, feature = "fixture"))))]
        _timeout_override: Option<Duration>,
        shutdown_recovery: Option<Arc<dyn RuntimeShutdownRecovery>>,
    ) -> Result<Self, HostError> {
        let mailbox = Arc::new(HostMailbox::new()?);
        let actor_mailbox = Arc::clone(&mailbox);
        let thread = BoundedThread::spawn("sage-acp-runtime-host", move || {
            Actor::new(engine).run(actor_mailbox)
        })
        .map_err(|_| HostError::Unavailable)?;
        Ok(Self {
            mailbox,
            thread: Mutex::new(Some(thread)),
            lifecycle: AtomicU8::new(HOST_RUNNING),
            shutdown_recovery,
            controls: host_control_gate::ControlGate::default(),
            #[cfg(any(test, feature = "test-support", all(windows, feature = "fixture")))]
            timeout_override,
            #[cfg(any(test, feature = "test-support"))]
            timeout_override_suspended: std::sync::atomic::AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            last_shutdown_phase: Mutex::new("none"),
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn without_timeout_override<T>(&self, body: impl FnOnce() -> T) -> T {
        self.timeout_override_suspended
            .store(true, Ordering::Release);
        let outcome = body();
        self.timeout_override_suspended
            .store(false, Ordering::Release);
        outcome
    }

    pub fn activate(&self, owner: RuntimeOwner) -> Result<HostOutcome, HostError> {
        self.outcome(HostCommand::Activate(owner))
    }

    pub fn resolve_permission(
        &self,
        owner: RuntimeOwner,
        request_id: sage_acp_protocol::contract::SageServerRequestId,
        decision: sage_acp_protocol::permissions::PermissionDecision,
    ) -> Result<HostOutcome, HostError> {
        self.outcome(HostCommand::ResolvePermission {
            owner,
            request_id,
            decision,
        })
    }

    pub fn prepare_prompt(
        &self,
        intent: HostPromptIntent,
    ) -> Result<sage_acp_protocol::contract::SageTurnId, HostError> {
        match self.submit(HostCommand::PreparePrompt(intent))? {
            HostReply::Prepared(turn_id) => Ok(turn_id),
            HostReply::Outcome(_) | HostReply::NativeRpc(_) | HostReply::State(_) => {
                Err(HostError::State)
            }
        }
    }

    pub(crate) fn dispatch_prepared(
        &self,
        owner: RuntimeOwner,
        turn_id: sage_acp_protocol::contract::SageTurnId,
    ) -> Result<HostOutcome, HostError> {
        self.outcome(HostCommand::DispatchPrompt { owner, turn_id })
    }

    pub fn send(
        &self,
        intent: HostPromptIntent,
    ) -> Result<HostOutcome, PromptSendError<HostError>> {
        let started = Instant::now();
        let owner = intent.owner();
        let turn_id = self.prepare_prompt(intent).map_err(|error| {
            crate::prompt_diagnostics::failed(
                "host.prepare",
                started,
                &error,
                self.lifecycle.load(Ordering::Acquire),
            );
            if error.refused_before_prepare() {
                PromptSendError::not_started(error)
            } else {
                PromptSendError::unknown(error)
            }
        })?;
        let prepared_ms = started.elapsed().as_millis();
        self.dispatch_prepared(owner, turn_id)
            .inspect_err(|error| {
                crate::prompt_diagnostics::failed(
                    "host.dispatch",
                    started,
                    error,
                    (
                        "prepared_ms",
                        prepared_ms,
                        "lifecycle",
                        self.lifecycle.load(Ordering::Acquire),
                    ),
                );
            })
            .map_err(|error| {
                PromptSendError::unknown(match error {
                    HostError::RecoveryRequired | HostError::Deadline | HostError::Closed => {
                        HostError::DeliveryUnknown
                    }
                    error => error,
                })
            })
    }

    pub fn cancel(&self, intent: HostCancelIntent) -> Result<HostOutcome, HostError> {
        self.outcome(HostCommand::Cancel(intent))
    }

    pub fn steer(&self, intent: super::types::HostSteerIntent) -> Result<HostOutcome, HostError> {
        self.outcome(HostCommand::Steer(intent))
    }

    #[cfg(test)]
    pub fn accept_terminal(
        &self,
        owner: RuntimeOwner,
        cursor: AdapterTurnCursor,
    ) -> Result<HostOutcome, HostError> {
        self.outcome(HostCommand::Terminal { owner, cursor })
    }

    #[cfg(test)]
    pub fn project_switched(
        &self,
        project: sage_acp_protocol::contract::SageProjectId,
    ) -> Result<HostOutcome, HostError> {
        self.outcome(HostCommand::ProjectSwitched(project))
    }

    pub fn project_switched_until(
        &self,
        project: sage_acp_protocol::contract::SageProjectId,
        deadline: Instant,
    ) -> Result<HostOutcome, HostError> {
        self.outcome_until(HostCommand::ProjectSwitched(project), deadline)
    }

    pub fn state(&self) -> Result<HostState, HostError> {
        match self.submit(HostCommand::State)? {
            HostReply::State(state) => Ok(state),
            HostReply::Outcome(_) | HostReply::NativeRpc(_) | HostReply::Prepared(_) => {
                Err(HostError::State)
            }
        }
    }

    #[cfg(test)]
    pub fn begin_close(&self, intent: HostCloseIntent) -> Result<HostOutcome, HostError> {
        self.outcome(HostCommand::BeginClose(intent))
    }

    #[cfg(test)]
    pub fn finish_close(&self, intent: HostCloseIntent) -> Result<HostOutcome, HostError> {
        self.outcome(HostCommand::FinishClose(intent))
    }

    pub fn recover_close(&self, intent: HostCloseIntent) -> Result<HostOutcome, HostError> {
        self.outcome(HostCommand::RecoverClose(intent))
    }

    pub fn close(&self, intent: HostCloseIntent) -> Result<HostOutcome, HostError> {
        let started = Instant::now();
        let budget = sage_acp_core::close_budget();
        self.outcome_with_timeout(HostCommand::BeginClose(intent.clone()), budget)?;
        self.outcome_with_timeout(
            HostCommand::FinishClose(intent),
            budget.saturating_sub(started.elapsed()),
        )
    }

    pub fn shutdown_recovery_before(
        &self,
        deadline: Instant,
    ) -> Result<Option<sage_acp_core::ZeroProcessToken>, HostError> {
        self.shutdown_before(deadline)?;
        self.shutdown_recovery
            .as_ref()
            .map(|recovery| recovery.shutdown_recovery_before(deadline))
            .transpose()
    }

    pub fn has_shutdown_recovery(&self) -> bool {
        self.shutdown_recovery.is_some()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn is_awaiting_exit(&self) -> bool {
        self.lifecycle.load(Ordering::Acquire) == HOST_AWAITING_EXIT
    }

    pub fn abandon_startup(&self) -> Result<(), HostError> {
        self.mailbox.close();
        self.lifecycle.store(HOST_AWAITING_EXIT, Ordering::Release);
        self.join_with_timeout(self.cleanup_timeout())
    }
}

impl Drop for RuntimeHost {
    fn drop(&mut self) {
        if self.thread.get_mut().is_ok_and(|thread| thread.is_none()) {
            return;
        }
        let started = Instant::now();
        let budget = self.cleanup_timeout();
        if self.lifecycle.load(Ordering::Acquire) == HOST_RUNNING
            && self.outcome(HostCommand::Shutdown).is_ok()
        {
            self.lifecycle
                .store(HOST_SHUTDOWN_ACKNOWLEDGED, Ordering::Release);
        } else {
            self.mailbox.close();
        }
        let _ = self.join_with_timeout(budget.saturating_sub(started.elapsed()));
    }
}

pub(super) const HOST_RUNNING: u8 = 0;
pub(super) const HOST_AWAITING_EXIT: u8 = 1;
pub(super) const HOST_SHUTDOWN_ACKNOWLEDGED: u8 = 2;
pub(super) const HOST_JOINED: u8 = 3;
