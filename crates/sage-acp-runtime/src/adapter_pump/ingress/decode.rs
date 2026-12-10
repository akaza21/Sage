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
        let was_aligned = self.decoder_frame_aligned;
        let frame = self.decoder.push_chunk(chunk).map_err(|error| {
            self.decoder_frame_aligned = false;
            let method = self
                .decoder
                .take_rejected_method()
                .or_else(|| sage_acp_core::extract_wire_tag(chunk));
            AdapterPumpError::Frame(sage_acp_core::FrameFailure::from_transport(error, method))
        })?;
        let step = if let Some(envelope) = self.decoder.take_unadmittable() {
            DecodedStep::Unadmittable(Box::new(envelope))
        } else if let Some(frame) = frame {
            DecodedStep::Frame(frame)
        } else {
            DecodedStep::None
        };
        self.decoder_frame_aligned = match &step {
            DecodedStep::Frame(_) | DecodedStep::Unadmittable(_) => {
                !self.decoder.has_pending_input()
            }
            DecodedStep::None => was_aligned && chunk.is_empty(),
        };
        Ok(step)
    }

    pub(super) fn decode_pending(&mut self) -> Result<DecodedStep, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Ok(DecodedStep::None);
        }
        let frame = self.decoder.drain_pending().map_err(|error| {
            self.decoder_frame_aligned = false;
            let method = self.decoder.take_rejected_method();
            AdapterPumpError::Frame(sage_acp_core::FrameFailure::from_transport(error, method))
        })?;
        let step = if let Some(envelope) = self.decoder.take_unadmittable() {
            DecodedStep::Unadmittable(Box::new(envelope))
        } else if let Some(frame) = frame {
            DecodedStep::Frame(frame)
        } else {
            DecodedStep::None
        };
        if !matches!(step, DecodedStep::None) && !self.decoder.has_pending_input() {
            self.decoder_frame_aligned = true;
        }
        Ok(step)
    }

    pub(super) fn decode_finish(&mut self) -> Result<DecodedStep, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Ok(DecodedStep::None);
        }
        let frame = self.decoder.finish().map_err(|error| {
            self.decoder_frame_aligned = false;
            let method = self.decoder.take_rejected_method();
            AdapterPumpError::Frame(sage_acp_core::FrameFailure::from_transport(error, method))
        })?;
        let step = if let Some(envelope) = self.decoder.take_unadmittable() {
            DecodedStep::Unadmittable(Box::new(envelope))
        } else if let Some(frame) = frame {
            DecodedStep::Frame(frame)
        } else {
            DecodedStep::None
        };
        self.decoder_frame_aligned = !self.decoder.has_pending_input();
        Ok(step)
    }
}
