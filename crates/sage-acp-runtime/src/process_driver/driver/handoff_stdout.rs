use std::time::Duration;

use crate::AdapterBatchJournal;

use super::ProcessAdapterDriver;
use crate::process_driver::{
    DriverError, DriverMailbox, DriverProgress, HarnessProcess, TreeLeaseOwner,
};

impl<H: HarnessProcess, J: AdapterBatchJournal, L: TreeLeaseOwner> ProcessAdapterDriver<H, J, L> {
    pub(crate) async fn read_handoff_stdout(
        &mut self,
        mailbox: &DriverMailbox,
        patience: Duration,
    ) -> Result<bool, DriverError> {
        self.ensure_running()?;
        if self.pending_exit.is_some() {
            return Ok(false);
        }
        let queued = mailbox
            .queued_handoff_stdout()
            .map_or(0, |chunks| chunks.len());
        let now_millis = self.clock.now_millis();
        let mut progress = DriverProgress::default();
        let mut read = false;
        for _ in 0..queued {
            if self.pump.next_turn_started() {
                break;
            }
            let Some(chunk) = mailbox.pop_handoff_stdout() else {
                break;
            };
            read = true;
            let mut accepted = self
                .pump
                .push_stdout_chunk_deferred(&chunk, now_millis)
                .await;
            while accepted.map_err(|error| self.pump_error(error))? {
                self.flush_all_ingress(now_millis, &mut progress).await?;
                accepted = self.pump.drain_stdout_deferred(now_millis).await;
            }
        }
        let flushed = self.pump.flush_deferred().await;
        if flushed.map_err(|error| self.pump_error(error))? || read {
            self.flush_all_ingress(now_millis, &mut progress).await?;
            return Ok(true);
        }
        Ok(self.pump.awaits_rest_of_frame() && mailbox.wait_for_handoff_stdout(patience))
    }
}
