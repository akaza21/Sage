use sage_acp_core::{HarnessAdapter, ResourceMapper};

use super::{
    super::{AdapterPump, batch_journal::AdapterBatchJournal, error::AdapterPumpError},
    unadmittable::DecodedStep,
};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(super) fn decode_chunk(&mut self, chunk: &[u8]) -> Result<DecodedStep, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Err(AdapterPumpError::Intent);
        }
        let read = self.decoder.push_chunk(chunk);
        DecodedStep::take(&mut self.decoder, read, chunk).map_err(AdapterPumpError::Frame)
    }

    pub(super) fn decode_pending(&mut self) -> Result<DecodedStep, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Ok(DecodedStep::None);
        }
        let read = self.decoder.drain_pending();
        DecodedStep::take(&mut self.decoder, read, &[]).map_err(AdapterPumpError::Frame)
    }

    pub(super) fn decode_finish(&mut self) -> Result<DecodedStep, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Ok(DecodedStep::None);
        }
        let read = self.decoder.finish();
        DecodedStep::take(&mut self.decoder, read, &[]).map_err(AdapterPumpError::Frame)
    }
}
