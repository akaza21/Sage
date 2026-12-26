use crate::ActivationJournal;
use crate::{ProcessTreeControl, StdinTransport};
use sage_acp_core::TreeExit;

use super::{ActivationDriverError, ActivationProcessDriver, State};
use crate::process_driver::{HarnessProcess, PendingExit, TeardownCause};

impl<H: HarnessProcess, J: ActivationJournal> ActivationProcessDriver<H, J> {
    pub(super) fn record_exit(&mut self, exit: TreeExit, now_millis: i64) {
        PendingExit::record_exit(
            &mut self.pending_exit,
            exit,
            now_millis,
            &mut self.transport,
            &self.control,
        );
    }

    pub(super) fn record_reader_eof(&mut self, now_millis: i64) {
        self.pending_exit = Some(PendingExit::after_reader_eof(now_millis));
    }

    pub(super) fn pending_exit_deadline_millis(&self) -> Option<i64> {
        self.pending_exit.map(|pending| pending.deadline_millis)
    }

    pub(super) fn settle_due_exit(&mut self, now_millis: i64) -> Result<(), ActivationDriverError> {
        if self
            .pending_exit
            .is_some_and(|pending| now_millis >= pending.deadline_millis)
        {
            return Err(self
                .latch_pending_exit()
                .unwrap_or_else(|| self.latch(TeardownCause::ProcessExit)));
        }
        Ok(())
    }

    pub(super) fn latch_pending_exit(&mut self) -> Option<ActivationDriverError> {
        let pending = self.pending_exit?;
        let Some(exit) = pending.exit else {
            self.pending_exit = None;
            return Some(self.latch(TeardownCause::ReaderEof));
        };
        self.pending_exit = None;
        if matches!(self.state, State::Running | State::ProjectionRecovery) {
            self.pump.force_teardown();
            self.transport.close();
            self.state = State::Teardown(TeardownCause::ProcessExit);
        }
        let stopping =
            pending.termination_requested || self.control.request_termination(exit).is_ok();
        Some(if stopping {
            ActivationDriverError::TeardownRequired(TeardownCause::ProcessExit)
        } else {
            ActivationDriverError::Tree
        })
    }
}
