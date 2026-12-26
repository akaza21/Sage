use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use sage_acp_protocol::{contract::SageTurnId, scheduler::RuntimeOwner};
use sage_acp_runtime::{HostCancelIntent, HostCloseIntent, HostError, HostOutcome, RuntimeHost};
use sage_acp_store::CloseSessionCommand;

use super::{
    helpers::{map_host_error, map_slot_error},
    types::{ClosedShutdown, LiveHostPhase, LiveHostRecovery, PendingCodexRecovery, Stopped},
};
use crate::service::{
    CodexSessionError, host::retire_preview, live_lanes::Lane, runtime_slot::RuntimeSlotError,
};

const STOP_IGNORED: &str =
    "The agent did not stop, so Sage ended it. Your next message continues this conversation.";
const STOP_OBEY_LIMIT: Duration = Duration::from_secs(5);

impl Lane<'_> {
    pub(crate) fn cancel_session_turn(
        &self,
        intent: HostCancelIntent,
    ) -> Result<HostOutcome, CodexSessionError> {
        let owner = intent.owner.clone();
        let turn_id = intent.turn_id.clone();
        let host = match self.runtime.for_owner(&owner) {
            Ok(host) => host,
            Err(RuntimeSlotError::Recovery) => {
                return self.settle_cancel_by_recovery(&owner, &turn_id);
            }
            Err(error) => return Err(map_slot_error(error)),
        };
        match host.cancel(intent) {
            Ok(outcome) => self
                .finish_cancelled_shutdown(&owner, &turn_id, &host)
                .map(|settled| settled.unwrap_or(outcome)),
            Err(HostError::Intent | HostError::State) if host_failed_closed(&host) => {
                self.settle_cancel_on_failed_host(&owner, &turn_id, &host)
            }
            Err(error) => {
                let phase = LiveHostPhase::CancelEffect;
                Err(self.retain_live_host_error(&owner, &host, phase, error))
            }
        }
    }

    fn settle_cancel_on_failed_host(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        host: &Arc<RuntimeHost>,
    ) -> Result<HostOutcome, CodexSessionError> {
        self.retain_live_failure(owner, host, LiveHostPhase::CancelEffect);
        self.settle_cancel_by_recovery(owner, turn_id)
    }

    fn settle_cancel_by_recovery(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<HostOutcome, CodexSessionError> {
        let _ = self.shutdown_codex_recovery(RuntimeHost::close_deadline());
        self.turn_is_terminal(owner, turn_id)
            .then_some(HostOutcome::CancelQueued)
            .ok_or(CodexSessionError::Recovery)
    }

    /// An outcome is returned only when the agent had to be ended.
    fn finish_cancelled_shutdown(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        host: &Arc<RuntimeHost>,
    ) -> Result<Option<HostOutcome>, CodexSessionError> {
        let obeys_until = Instant::now() + STOP_OBEY_LIMIT;
        while !self.cancel_is_durable(owner, turn_id) {
            let turn_is_over = self.turn_is_terminal(owner, turn_id);
            let ignored = Instant::now() >= obeys_until;
            if ignored || (turn_is_over && host_failed_closed(host)) {
                if !turn_is_over
                    && let Err(error) = self.warn_in_chat(owner, STOP_IGNORED.to_owned())
                {
                    tracing::warn!(?error, "the chat was not told that its agent was ended");
                }
                return self
                    .settle_cancel_on_failed_host(owner, turn_id, host)
                    .map(Some);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let deadline = RuntimeHost::close_deadline();
        let closed = self.converge_closed_shutdown(owner, host, ClosedShutdown::Host, deadline);
        if closed.is_err() {
            self.retain_live_failure(owner, host, LiveHostPhase::CancelEffect);
            return Err(CodexSessionError::Recovery);
        }
        self.park_after_cancel_zero(owner).map(|()| None)
    }

    pub(crate) fn close_session(
        &self,
        command: CloseSessionCommand,
    ) -> Result<HostOutcome, CodexSessionError> {
        let owner = command.owner.clone();
        let intent = HostCloseIntent { command };
        let host = match self.runtime.for_owner(&owner) {
            Ok(host) => host,
            Err(RuntimeSlotError::Recovery) => return self.recover_live_close(&owner, intent),
            Err(error) => return Err(map_slot_error(error)),
        };
        let outcome = host.close(intent.clone()).map_err(|error| {
            let phase = LiveHostPhase::CloseEffect(intent.clone());
            self.retain_live_host_error(&owner, &host, phase, error)
        })?;
        self.finish_close(&owner, &host, intent, outcome, ClosedShutdown::Host)
            .unwrap_or_else(|phase| {
                self.retain_live_failure(&owner, &host, phase);
                Err(CodexSessionError::Recovery)
            })
    }

    fn recover_live_close(
        &self,
        owner: &RuntimeOwner,
        intent: HostCloseIntent,
    ) -> Result<HostOutcome, CodexSessionError> {
        let live = self.take_live_host(|live| live.owner == *owner && !live.keeps_host());
        let Some(LiveHostRecovery { host, phase, .. }) = live else {
            let stopped = matches!(
                self.recovery_slot().as_ref(),
                Some(PendingCodexRecovery::Runtime(held, _)) if held == owner
            );
            if stopped {
                let _ = self.shutdown_codex_recovery(RuntimeHost::close_deadline());
            }
            return Err(CodexSessionError::Recovery);
        };
        let (left, result) = self.resume_live_close(owner, &host, phase, intent);
        self.return_live_host(owner, &host, left);
        result
    }

    fn resume_live_close(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        phase: LiveHostPhase,
        intent: HostCloseIntent,
    ) -> (
        Option<PendingCodexRecovery>,
        Result<HostOutcome, CodexSessionError>,
    ) {
        let left = |phase| Some(PendingCodexRecovery::live_host(owner, host, phase));
        let (outcome, shutdown) = match phase {
            LiveHostPhase::CloseEffect(ref held) | LiveHostPhase::Closed(ref held, ..)
                if *held != intent =>
            {
                return (left(phase), Err(CodexSessionError::Intent));
            }
            LiveHostPhase::CloseEffect(_) => match host.recover_close(intent.clone()) {
                Ok(outcome) => (outcome, ClosedShutdown::Host),
                Err(error) => {
                    let phase = LiveHostPhase::CloseEffect(intent);
                    return (left(phase), Err(map_host_error(error)));
                }
            },
            LiveHostPhase::Closed(_, outcome, shutdown) => (outcome, shutdown),
            phase => {
                let recovery = LiveHostRecovery {
                    owner: owner.clone(),
                    host: Arc::clone(host),
                    phase,
                };
                let left = self.shutdown_live_host(recovery, RuntimeHost::close_deadline());
                return (left, Err(CodexSessionError::Recovery));
            }
        };
        match self.finish_close(owner, host, intent, outcome, shutdown) {
            Ok(result) => (None, result),
            Err(phase) => (left(phase), Err(CodexSessionError::Recovery)),
        }
    }

    #[expect(clippy::result_large_err, reason = "Err returns owned recovery state")]
    fn finish_close(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        intent: HostCloseIntent,
        outcome: HostOutcome,
        shutdown: ClosedShutdown,
    ) -> Result<Result<HostOutcome, CodexSessionError>, LiveHostPhase> {
        let deadline = RuntimeHost::close_deadline();
        match self.converge_closed_shutdown(owner, host, shutdown, deadline) {
            Ok(()) => Ok(retire_preview(self.host.as_ref(), owner)
                .then_some(outcome)
                .ok_or(CodexSessionError::Recovery)),
            Err(shutdown) => Err(LiveHostPhase::Closed(intent, outcome, shutdown)),
        }
    }

    pub(super) fn converge_closed_shutdown(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        shutdown: ClosedShutdown,
        deadline: Instant,
    ) -> Result<(), ClosedShutdown> {
        let stopped = match shutdown {
            ClosedShutdown::Host => host
                .shutdown_recovery_before(deadline)
                .map_err(|_| ClosedShutdown::Host)?
                .map(Stopped::Token),
            ClosedShutdown::Exited(stopped) => stopped,
        };
        let proof = stopped
            .map(|stopped| stopped.prove(owner))
            .transpose()
            .map_err(|stopped| ClosedShutdown::Exited(Some(stopped)))?;
        match self.runtime.release(owner, host) {
            Err(RuntimeSlotError::Recovery) => self.runtime.release_recovered(owner, host),
            released => released,
        }
        .map_err(|_| ClosedShutdown::Exited(proof.map(Stopped::Proof)))
    }
}

pub(super) fn host_failed_closed(host: &RuntimeHost) -> bool {
    matches!(host.state(), Ok(sage_acp_runtime::HostState::Recovery))
}
