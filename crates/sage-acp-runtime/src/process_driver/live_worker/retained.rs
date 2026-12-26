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

    pub(crate) fn from_activation(
        phase: &'static str,
        parts: CompletedActivationDriverParts<H>,
        turn: Option<PrepareRecovery>,
    ) -> Self {
        let (adapter, journal, resources, _) = parts.parts.into_parts();
        Self {
            phase,
            _adapter: Some((adapter, resources)),
            _completed: None,
            _turn: turn,
            _lease: Some(journal.into_lease()),
            _control: parts.control,
            transport: parts.transport,
        }
    }

    pub(crate) fn from_driver(
        phase: &'static str,
        parts: CompletedDriverParts<H>,
        turn: Option<PrepareRecovery>,
    ) -> Self {
        Self {
            phase,
            _adapter: None,
            _completed: Some(Box::new(parts.completed)),
            _turn: turn,
            _lease: parts.lease,
            _control: parts.control,
            transport: parts.transport,
        }
    }
}

impl<H: HarnessProcess> Drop for RetainedRecoveryGuard<H> {
    fn drop(&mut self) {
        self.transport.close();
    }
}

pub(crate) fn halted<H: HarnessProcess, P>(
    phase: &'static str,
    failure: PrepareTurnFailure<P>,
    retain: fn(&'static str, P, Option<PrepareRecovery>) -> RetainedRecoveryGuard<H>,
) -> FirstTurnWorkerState<H> {
    tracing::warn!(
        recovery_phase = phase,
        error = %failure.error,
        recovery_kind = failure.recovery.as_ref().map(PrepareRecovery::kind),
        "ACP worker halted after failing to prepare a Turn"
    );
    let retained = retain(phase, failure.parts, failure.recovery);
    FirstTurnWorkerState::Recovery(FirstTurnWorkerRecovery::Halted(Box::new(retained)))
}
