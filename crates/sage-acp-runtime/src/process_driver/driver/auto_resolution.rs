use crate::AdapterBatchJournal;

use super::ProcessAdapterDriver;
use crate::process_driver::{
    DispatchSource, DriverError, DriverProgress, HarnessProcess, TeardownCause, TreeLeaseOwner,
};

impl<H: HarnessProcess, J: AdapterBatchJournal, L: TreeLeaseOwner> ProcessAdapterDriver<H, J, L> {
    pub(super) async fn auto_resolve_due(
        &mut self,
        now_millis: i64,
        progress: &mut DriverProgress,
    ) -> Result<(), DriverError> {
        match self.pump.auto_resolve_due(now_millis).await {
            Ok(false) => return Ok(()),
            Ok(true) => {}
            Err(error) => return Err(self.pump_error(error)),
        }
        self.flush_all_ingress(DispatchSource::Ingress, now_millis, progress)
            .await?;
        if progress.zero_byte_failures != 0 {
            return Err(self.latch(TeardownCause::MandatoryDenyFailure));
        }
        Ok(())
    }
}
