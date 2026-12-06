use crate::bindings::adapter::{AdapterBatch, HarnessAdapter, ResourceMapper};

use super::super::{AdapterPump, batch_journal::AdapterBatchJournal, error::AdapterPumpError};
use super::shape::IngestMode;

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(super) async fn accept_ingested(
        &mut self,
        batch: AdapterBatch,
        now_millis: i64,
        mode: IngestMode,
    ) -> Result<(), AdapterPumpError> {
        self.accept_batch(batch, now_millis, mode).await?;
        loop {
            match self.adapter.held_batch() {
                Ok(Some(batch)) => self.accept_batch(batch, now_millis, mode).await?,
                Ok(None) => return Ok(()),
                Err(error) => return self.fail_deferred_protocol(mode, error.into()).await,
            }
        }
    }
}
