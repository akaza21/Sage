use crate::ProcessTreeControl;
use std::time::{Duration, Instant};

use crate::AdapterBatchJournal;
use sage_acp_core::TreeExit;
use sage_core::limits::LIMITS;

use super::ProcessAdapterDriver;
use crate::process_driver::{
    DriverError, HarnessProcess, PendingExit, TeardownCause, TeardownDetail, TreeLeaseOwner,
};

impl<H: HarnessProcess, J: AdapterBatchJournal, L: TreeLeaseOwner> ProcessAdapterDriver<H, J, L> {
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
        self.pending_exit
            .get_or_insert_with(|| PendingExit::after_reader_eof(now_millis));
    }

    pub(crate) fn pending_exit_deadline_millis(&self) -> Option<i64> {
        self.pending_exit.map(|pending| pending.deadline_millis)
    }

    pub(super) async fn settle_due_exit(&mut self, now_millis: i64) -> Result<(), DriverError> {
        let Some(pending) = self.pending_exit else {
            return Ok(());
        };
        if now_millis < pending.deadline_millis {
            return Ok(());
        }
        Err(self.settle_exit(now_millis).await)
    }

    pub(super) async fn settle_exit(&mut self, now_millis: i64) -> DriverError {
        let error = match self.latch_pending_exit() {
            Some(error) => error,
            None => self.latch(TeardownCause::ReaderEof),
        };
        let _ = self.finish_stdout(now_millis).await;
        error
    }

    pub(super) fn latch_pending_exit(&mut self) -> Option<DriverError> {
        let pending = self.pending_exit?;
        let Some(exit) = pending.exit else {
            let error = self.latch(TeardownCause::ReaderEof);
            self.pending_exit = None;
            return Some(error);
        };
        let error =
            self.latch_detailed(TeardownCause::ProcessExit, Some(TeardownDetail::Exit(exit)));
        self.pending_exit = None;
        let terminating =
            pending.termination_requested || self.control.request_termination(exit).is_ok();
        let budget = if terminating {
            Duration::from_millis(LIMITS.deadlines_ms.tree_termination)
        } else {
            Duration::ZERO
        };
        self.harness_error = self.stderr_watermark.and_then(|watermark| {
            self.control
                .harness_error(Instant::now() + budget, watermark)
        });
        Some(if terminating {
            error
        } else {
            DriverError::Tree
        })
    }

    pub(super) async fn latch_after_reader_terminal(
        &mut self,
        cause: TeardownCause,
        now_millis: i64,
    ) -> DriverError {
        if self.pending_exit.is_some() {
            return self.settle_exit(now_millis).await;
        }
        self.latch(cause)
    }
}
