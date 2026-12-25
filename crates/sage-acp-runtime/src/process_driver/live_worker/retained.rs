use crate::process_driver::reuse::CompletedPump;
use crate::{PrepareRecovery, SessionTreeLease, StdinTransport};

use super::super::{CompletedActivationDriverParts, CompletedDriverParts, HarnessProcess};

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

    pub(crate) fn from_activation(
        phase: &'static str,
        parts: CompletedActivationDriverParts<H>,
        turn: Option<PrepareRecovery>,
    ) -> Self {
        let (adapter, journal, resources, _) = parts.parts.into_parts();
        Self {
            phase,
            inner: Some(RetainedParts {
                transport: parts.transport,
                control: parts.control,
                lease: Some(journal.into_lease()),
                turn,
                adapter: Some((adapter, resources)),
                completed: None,
            }),
        }
    }

    pub(crate) fn from_driver(
        phase: &'static str,
        parts: CompletedDriverParts<H>,
        turn: Option<PrepareRecovery>,
    ) -> Self {
        Self {
            phase,
            inner: Some(RetainedParts {
                transport: parts.transport,
                control: parts.control,
                lease: parts.lease,
                turn,
                adapter: None,
                completed: Some(Box::new(parts.completed)),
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
