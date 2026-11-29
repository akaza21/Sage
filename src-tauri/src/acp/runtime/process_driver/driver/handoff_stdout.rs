use crate::acp::{
    bindings::adapter::{HarnessAdapter, ResourceMapper},
    runtime::AdapterBatchJournal,
};

use super::ProcessAdapterDriver;
use crate::acp::runtime::process_driver::{
    DispatchSource, DriverError, DriverMailbox, DriverProgress, ProcessTreeControl, StdinTransport,
    TreeLeaseOwner,
};

impl<A, J, R, T, C, L> ProcessAdapterDriver<A, J, R, T, C, L>
where
    A: HarnessAdapter,
    J: AdapterBatchJournal,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    L: TreeLeaseOwner,
{
    /// Reads, through this Turn's own pump, the stdout queued behind its
    /// durable terminal that the adapter could not prove repeats it. A
    /// harness may write session-scoped frames just after its terminal (such
    /// as a command lifecycle or a task summary); they belong to this Turn,
    /// which reads them as it would before the terminal was accepted. Reads
    /// only the chunks queued when called, and stops at a Turn the harness
    /// starts on its own, whose stdout stays queued for it. False when
    /// nothing was read.
    pub(crate) async fn read_handoff_stdout(
        &mut self,
        mailbox: &DriverMailbox,
    ) -> Result<bool, DriverError> {
        self.ensure_running()?;
        if self.pending_exit.is_some() || self.pump.next_turn_started() {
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
            let mut produced = match self
                .pump
                .push_stdout_chunk_deferred(&chunk, now_millis)
                .await
            {
                Ok(produced) => produced,
                Err(error) => return Err(self.pump_error(error)),
            };
            loop {
                if produced {
                    progress.accepted_frames += 1;
                    self.flush_all_ingress(DispatchSource::Ingress, now_millis, &mut progress)
                        .await?;
                }
                if !self.pump.has_pending_stdout_input() {
                    break;
                }
                produced = match self.pump.drain_stdout_deferred(now_millis).await {
                    Ok(produced) => produced,
                    Err(error) => return Err(self.pump_error(error)),
                };
                if !produced {
                    break;
                }
            }
        }
        if read {
            if let Err(error) = self.pump.flush_deferred().await {
                return Err(self.pump_error(error));
            }
            self.flush_all_ingress(DispatchSource::Ingress, now_millis, &mut progress)
                .await?;
        }
        Ok(read)
    }
}
