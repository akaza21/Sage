use sage_acp_core::{
    adapter::{HarnessAdapter, ResourceMapper},
    transport::Frame,
};

use super::super::{AdapterPump, batch_journal::AdapterBatchJournal, error::AdapterPumpError};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(super) fn decode_chunk(&mut self, chunk: &[u8]) -> Result<Option<Frame>, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Err(AdapterPumpError::Intent);
        }
        self.configure_oversize_mode();
        let was_aligned = self.decoder_frame_aligned;
        let frame = self.decoder.push_chunk(chunk).map_err(|error| {
            self.decoder_frame_aligned = false;
            let method = self
                .decoder
                .take_rejected_method()
                .or_else(|| sage_acp_core::transport::extract_wire_tag(chunk));
            AdapterPumpError::Frame(sage_acp_core::transport::FrameFailure::from_transport(
                error, method,
            ))
        })?;
        self.accept_oversize_event()?;
        self.decoder_frame_aligned = match &frame {
            Some(_) => !self.decoder.has_pending_input(),
            None if self.oversize_event => !self.decoder.has_pending_input(),
            None => was_aligned && chunk.is_empty(),
        };
        Ok(frame)
    }

    pub(super) fn decode_pending(&mut self) -> Result<Option<Frame>, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Ok(None);
        }
        self.configure_oversize_mode();
        let frame = self.decoder.drain_pending().map_err(|error| {
            self.decoder_frame_aligned = false;
            let method = self.decoder.take_rejected_method();
            AdapterPumpError::Frame(sage_acp_core::transport::FrameFailure::from_transport(
                error, method,
            ))
        })?;
        self.accept_oversize_event()?;
        if (frame.is_some() || self.oversize_event) && !self.decoder.has_pending_input() {
            self.decoder_frame_aligned = true;
        }
        Ok(frame)
    }

    pub(super) fn decode_finish(&mut self) -> Result<Option<Frame>, AdapterPumpError> {
        self.ensure_live()?;
        if self.next_turn_started {
            return Ok(None);
        }
        let frame = self.decoder.finish().map_err(|error| {
            self.decoder_frame_aligned = false;
            let method = self.decoder.take_rejected_method();
            AdapterPumpError::Frame(sage_acp_core::transport::FrameFailure::from_transport(
                error, method,
            ))
        })?;
        self.accept_oversize_event()?;
        self.decoder_frame_aligned = !self.decoder.has_pending_input();
        Ok(frame)
    }

    pub(super) fn configure_oversize_mode(&mut self) {
        self.decoder
            .set_oversize_skip(self.adapter.skips_oversize_frames());
        if self.adapter.child_read_pending() {
            self.decoder.enable_recoverable_oversize();
        } else {
            self.decoder.disable_recoverable_oversize();
        }
    }

    pub(super) fn accept_oversize_event(&mut self) -> Result<(), AdapterPumpError> {
        if self.decoder.take_skipped_oversize() {
            self.adapter.oversize_frame_skipped();
            self.oversize_event = true;
        }
        if let Some(id) = self.decoder.take_oversize_id() {
            self.adapter.accept_oversized_response(id).map_err(|_| {
                AdapterPumpError::Frame(sage_acp_core::transport::FrameFailure::kind_only(
                    sage_acp_core::transport::FrameFailureKind::OversizedAnswer,
                ))
            })?;
            self.oversize_event = true;
            self.configure_oversize_mode();
        }
        Ok(())
    }
}
