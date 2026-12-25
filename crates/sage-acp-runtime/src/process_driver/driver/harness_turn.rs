use crate::AdapterBatchJournal;

use super::ProcessAdapterDriver;
use crate::process_driver::{
    DispatchSource, DriverError, DriverProgress, HarnessProcess, TreeLeaseOwner,
};

impl<H: HarnessProcess, J: AdapterBatchJournal, L: TreeLeaseOwner> ProcessAdapterDriver<H, J, L> {
    pub(crate) async fn adopt_started_turn(&mut self, now_millis: i64) -> Result<(), DriverError> {
        self.ensure_running()?;
        if let Err(error) = self.pump.adopt_started_turn(now_millis).await {
            return Err(self.pump_error(error));
        }
        let mut progress = DriverProgress::default();
        loop {
            self.flush_all_ingress(DispatchSource::Ingress, now_millis, &mut progress)
                .await?;
            match self.pump.drain_stdout_deferred(now_millis).await {
                Ok(true) => progress.accepted_frames += 1,
                Ok(false) => return Ok(()),
                Err(error) => return Err(self.pump_error(error)),
            }
        }
    }
}
