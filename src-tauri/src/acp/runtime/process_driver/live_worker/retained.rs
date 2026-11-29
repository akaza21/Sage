use crate::acp::{
    bindings::adapter::{HarnessAdapter, ResourceMapper},
    runtime::{
        ActiveDispatch, CompletedPumpParts, CoordinatorActivationJournal,
        CoordinatorShutdownHandoff, PrepareRecovery, SessionTreeLease, SqliteAdapterBatchJournal,
    },
};

use super::super::{
    CompletedActivationDriverParts, CompletedDriverParts, PrepareActivationTurnFailure,
    PrepareDriverTurnFailure, PreparedActivationTurn, ProcessTreeControl, StdinTransport,
};

struct RetainedParts<A, R, T, C> {
    transport: T,
    control: C,
    lease: Option<SessionTreeLease>,
    turn: Option<PrepareRecovery>,
    adapter: Option<(A, R)>,
    completed: Option<Box<CompletedPumpParts<A, SqliteAdapterBatchJournal, R>>>,
}

/// Explicit RAII ownership guard for non-retriable preparation and bind
/// failures. Retains live transport, tree control, adapter state, and
/// fail-closed scheduler leases until zero-process teardown drops this guard.
pub(crate) struct RetainedRecoveryGuard<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
{
    phase: &'static str,
    inner: Option<RetainedParts<A, R, T, C>>,
}

impl<A, R, T, C> RetainedRecoveryGuard<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
{
    pub(crate) fn phase(&self) -> &'static str {
        self.phase
    }

    pub(crate) fn from_activation_prepare(
        phase: &'static str,
        failure: PrepareActivationTurnFailure<
            CompletedActivationDriverParts<A, CoordinatorActivationJournal, R, T, C>,
        >,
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
        failure: PrepareDriverTurnFailure<
            CompletedDriverParts<A, SqliteAdapterBatchJournal, R, T, C, SessionTreeLease>,
        >,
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
        prepared: PreparedActivationTurn<A, R, T, C>,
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
        adapter: A,
        resources: R,
        lease: SessionTreeLease,
        transport: T,
        control: C,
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

impl<A, R, T, C> Drop for RetainedRecoveryGuard<A, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
{
    fn drop(&mut self) {
        let Some(mut parts) = self.inner.take() else {
            return;
        };
        // Close stdin before releasing adapter state, turn reservations, and
        // fail-closed session/tree leases.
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

fn unpack_activation_parts<A, R, T, C>(
    parts: CompletedActivationDriverParts<A, CoordinatorActivationJournal, R, T, C>,
) -> (A, R, SessionTreeLease, T, C) {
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
