use crate::AdapterBatchJournal;

use super::ProcessAdapterDriver;
use crate::process_driver::{DriverError, DriverProgress, HarnessProcess, TreeLeaseOwner};

impl<H: HarnessProcess, J: AdapterBatchJournal, L: TreeLeaseOwner> ProcessAdapterDriver<H, J, L> {
    pub(crate) async fn adopt_started_turn(&mut self, now_millis: i64) -> Result<(), DriverError> {
        self.ensure_running()?;
        self.pump
            .adopt_started_turn(now_millis)
            .await
            .map_err(|error| self.pump_error(error))?;
        let mut progress = DriverProgress::default();
        loop {
            self.flush_all_ingress(now_millis, &mut progress).await?;
            let drained = self.pump.drain_stdout_deferred(now_millis).await;
            if !drained.map_err(|error| self.pump_error(error))? {
                return Ok(());
            }
        }
    }
}
