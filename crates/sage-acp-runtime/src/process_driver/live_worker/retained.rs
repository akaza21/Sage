use crate::process_driver::reuse::CompletedPump;
use crate::{
    ActiveDispatch, CoordinatorShutdownHandoff, PrepareRecovery, SessionTreeLease, StdinTransport,
};

use super::super::{
    CompletedActivationDriverParts, CompletedDriverParts, HarnessProcess,
    PrepareActivationTurnFailure, PrepareDriverTurnFailure, PreparedActivationTurn,
};

struct RetainedParts<H: HarnessProcess> {
    transport: H::Input,
    control: H::Tree,
    lease: Option<SessionTreeLease>,
    turn: Option<PrepareRecovery>,
    adapter: Option<(H::Adapter, H::Resources)>,
    completed: Option<Box<CompletedPump<H>>>,
}

pub(crate) struct RetainedRecoveryGuard<H: HarnessProcess> {
    phase: &'static str,
    inner: Option<RetainedParts<H>>,
}

impl<H: HarnessProcess> RetainedRecoveryGuard<H> {
    pub(crate) fn phase(&self) -> &'static str {
        self.phase
    }

    pub(crate) fn from_activation_prepare(
        phase: &'static str,
        failure: PrepareActivationTurnFailure<CompletedActivationDriverParts<H>>,
    ) -> Self {
        let (adapter, resources, lease, transport, control) =
            unpack_activation_parts(failure.parts);
        Self {
            phase,
            inner: Some(RetainedParts {
                transport,
                control,
                lease: Some(lease),
                turn: failure.recovery,
                adapter: Some((adapter, resources)),
                completed: None,
            }),
        }
    }

    pub(crate) fn from_driver_prepare(
        phase: &'static str,
        failure: PrepareDriverTurnFailure<CompletedDriverParts<H>>,
    ) -> Self {
        let CompletedDriverParts {
            completed,
            transport,
            control,
            lease,
            ..
        } = failure.parts;
        Self {
            phase,
            inner: Some(RetainedParts {
                transport,
                control,
                lease,
                turn: failure.recovery,
                adapter: None,
                completed: Some(Box::new(completed)),
            }),
        }
    }

    pub(crate) fn from_prepared_turn(
        phase: &'static str,
        prepared: PreparedActivationTurn<H>,
    ) -> Self {
        let (adapter, resources, lease, transport, control) =
            unpack_activation_parts(prepared.parts);
        Self {
            phase,
            inner: Some(RetainedParts {
                transport,
                control,
                lease: Some(lease),
                turn: Some(PrepareRecovery::Committed(Box::new(prepared.dispatch))),
                adapter: Some((adapter, resources)),
                completed: None,
            }),
        }
    }

    pub(crate) fn from_bind_recovery(
        phase: &'static str,
        adapter: H::Adapter,
        resources: H::Resources,
        lease: SessionTreeLease,
        transport: H::Input,
        control: H::Tree,
        dispatch: ActiveDispatch,
    ) -> Self {
        Self {
            phase,
            inner: Some(RetainedParts {
                transport,
                control,
                lease: Some(lease),
                turn: Some(PrepareRecovery::Committed(Box::new(dispatch))),
                adapter: Some((adapter, resources)),
                completed: None,
            }),
        }
    }
}

impl<H: HarnessProcess> Drop for RetainedRecoveryGuard<H> {
    fn drop(&mut self) {
        let Some(mut parts) = self.inner.take() else {
            return;
        };
        parts.transport.close();
        drop(parts.adapter.take());
        drop(parts.completed.take());
        if let Some(turn) = parts.turn.take() {
            turn.release();
        }
        drop(parts.lease.take());
        drop(parts.control);
    }
}

fn unpack_activation_parts<H: HarnessProcess>(
    parts: CompletedActivationDriverParts<H>,
) -> (
    H::Adapter,
    H::Resources,
    SessionTreeLease,
    H::Input,
    H::Tree,
) {
    let CompletedActivationDriverParts {
        parts,
        transport,
        control,
        ..
    } = parts;
    let (adapter, activation_journal, resources, _session) = parts.into_parts();
    let lease = match activation_journal.into_shutdown_handoff() {
        CoordinatorShutdownHandoff::Activation(lease)
        | CoordinatorShutdownHandoff::Runtime(lease) => lease,
    };
    (adapter, resources, lease, transport, control)
}
