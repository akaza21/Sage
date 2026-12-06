use super::{
    CompletedActivationDriverParts, HarnessAdapter, ResourceMapper, StdinTransport,
    idle_diagnostic::log_idle_frame_rejection,
};
use crate::runtime::AdapterPumpError;

impl<A, J, R, T, C> CompletedActivationDriverParts<A, J, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
{
    pub(crate) fn accept_idle_stdout_chunk(
        &mut self,
        chunk: &[u8],
    ) -> Result<(), AdapterPumpError> {
        if self.parts.child_read_pending() {
            self.idle_decoder.enable_recoverable_oversize();
        } else {
            self.idle_decoder.disable_recoverable_oversize();
        }
        self.idle_decoder
            .set_oversize_skip(self.parts.skips_oversize_frames());
        let mut frame = if chunk.is_empty() {
            self.idle_decoder.drain_pending()
        } else {
            self.idle_decoder.push_chunk(chunk)
        }
        .map_err(|error| {
            let method = self
                .idle_decoder
                .take_rejected_method()
                .or_else(|| sage_acp_core::transport::extract_wire_tag(chunk));
            AdapterPumpError::Frame(sage_acp_core::transport::FrameFailure::from_transport(
                error, method,
            ))
        })?;
        let mut nonfatal_refusal = None;
        loop {
            if let Some(id) = self.idle_decoder.take_oversize_id() {
                self.parts.accept_oversized_response(id).map_err(|_| {
                    AdapterPumpError::Frame(sage_acp_core::transport::FrameFailure::kind_only(
                        sage_acp_core::transport::FrameFailureKind::OversizedAnswer,
                    ))
                })?;
                if !self.parts.child_read_pending() {
                    self.idle_decoder.disable_recoverable_oversize();
                }
            }
            if let Some(frame) = frame {
                if let Err(structural_error) = self.parts.validate_ingress(&frame) {
                    let batch = self
                        .parts
                        .recover_structural_frame(&frame, structural_error)
                        .map_err(|_| {
                            log_idle_frame_rejection(&frame, "invalid-structure");
                            AdapterPumpError::Frame(
                                sage_acp_core::transport::FrameFailure::from_structure(
                                    structural_error,
                                    &frame,
                                    self.parts.frame_rejection_note(),
                                ),
                            )
                        })?;
                    self.parts.accept_idle_batch(batch, &mut self.transport)?;
                } else if crate::runtime::activation_pump::is_available_commands_update(
                    &frame,
                    self.parts.session().external_session_id.as_str(),
                ) {
                    self.parts.receive_command_update(&frame).map_err(|_| {
                        AdapterPumpError::Frame(
                            sage_acp_core::transport::FrameFailure::from_command_update(
                                &frame,
                                self.parts.frame_rejection_note(),
                            ),
                        )
                    })?;
                } else {
                    match self.parts.ingest_idle_frame(&frame) {
                        Ok(batch) => {
                            if let Err(error) =
                                self.parts.accept_idle_batch(batch, &mut self.transport)
                            {
                                log_idle_frame_rejection(&frame, "non-ignorable-event");
                                return Err(error);
                            }
                        }
                        Err(
                            sage_acp_core::adapter::AdapterRuntimeError::ConfigMutationRejected,
                        ) => {
                            nonfatal_refusal =
                                Some(crate::runtime::NonfatalRefusal::ConfigMutation);
                        }
                        Err(
                            sage_acp_core::adapter::AdapterRuntimeError::BatchBytes
                            | sage_acp_core::adapter::AdapterRuntimeError::BatchCount,
                        ) => {
                            return Err(AdapterPumpError::BatchCapacity);
                        }
                        Err(_) => {
                            log_idle_frame_rejection(&frame, "adapter-rejected");
                            return Err(AdapterPumpError::Frame(
                                sage_acp_core::transport::FrameFailure::from_adapter(
                                    &frame,
                                    self.parts.frame_rejection_note(),
                                ),
                            ));
                        }
                    }
                }
            }
            if self.parts.turn_started() || !self.idle_decoder.has_pending_input() {
                return nonfatal_refusal.map_or(Ok(()), |nonfatal_refusal| {
                    Err(AdapterPumpError::Refused(nonfatal_refusal))
                });
            }
            frame = self.idle_decoder.drain_pending().map_err(|error| {
                let method = self.idle_decoder.take_rejected_method();
                AdapterPumpError::Frame(sage_acp_core::transport::FrameFailure::from_transport(
                    error, method,
                ))
            })?;
        }
    }
}
