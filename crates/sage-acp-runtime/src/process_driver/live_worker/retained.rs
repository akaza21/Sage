use crate::process_driver::reuse::CompletedPump;
use crate::{PrepareRecovery, SessionTreeLease, StdinTransport};

use super::super::{
    CompletedActivationDriverParts, CompletedDriverParts, HarnessProcess, PrepareTurnFailure,
};
use super::{FirstTurnWorkerRecovery, FirstTurnWorkerState};

pub(crate) struct RetainedRecoveryGuard<H: HarnessProcess> {
    phase: &'static str,
    _adapter: Option<(H::Adapter, H::Resources)>,
    _completed: Option<Box<CompletedPump<H>>>,
    _turn: Option<PrepareRecovery>,
    _lease: Option<SessionTreeLease>,
    _control: H::Tree,
    transport: H::Input,
}

impl<H: HarnessProcess> RetainedRecoveryGuard<H> {
    pub(crate) fn phase(&self) -> &'static str {
        self.phase
    }
}

impl<H: HarnessProcess> Drop for RetainedRecoveryGuard<H> {
    fn drop(&mut self) {
        self.transport.close();
    }
}

pub(crate) trait RetainParts<H: HarnessProcess> {
    fn retain(self, phase: &'static str, turn: Option<PrepareRecovery>)
    -> RetainedRecoveryGuard<H>;
}

impl<H: HarnessProcess> RetainParts<H> for CompletedActivationDriverParts<H> {
    fn retain(
        self,
        phase: &'static str,
        turn: Option<PrepareRecovery>,
    ) -> RetainedRecoveryGuard<H> {
        let (adapter, journal, resources, _) = self.parts.into_parts();
        RetainedRecoveryGuard {
            phase,
            _adapter: Some((adapter, resources)),
            _completed: None,
            _turn: turn,
            _lease: Some(journal.into_lease()),
            _control: self.control,
            transport: self.transport,
        }
    }
}

impl<H: HarnessProcess> RetainParts<H> for CompletedDriverParts<H> {
    fn retain(
        self,
        phase: &'static str,
        turn: Option<PrepareRecovery>,
    ) -> RetainedRecoveryGuard<H> {
        RetainedRecoveryGuard {
            phase,
            _adapter: None,
            _completed: Some(Box::new(self.completed)),
            _turn: turn,
            _lease: self.lease,
            _control: self.control,
            transport: self.transport,
        }
    }
}

pub(crate) fn halted<H: HarnessProcess>(
    phase: &'static str,
    failure: PrepareTurnFailure<impl RetainParts<H>>,
) -> FirstTurnWorkerState<H> {
    tracing::warn!(
        recovery_phase = phase,
        error = %failure.error,
        recovery_kind = failure.recovery.as_ref().map(PrepareRecovery::kind),
        "ACP worker halted after failing to prepare a Turn"
    );
    let retained = failure.parts.retain(phase, failure.recovery);
    FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Halted(Box::new(retained)))
}
