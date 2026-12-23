use super::{
    CompletedActivationDriverParts, HarnessAdapter, ResourceMapper, StdinTransport,
    idle_diagnostic::log_idle_frame_rejection,
};
use crate::AdapterPumpError;

impl<A, J, R, T, C> CompletedActivationDriverParts<A, J, R, T, C>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport,
{
    pub(crate) fn ready_to_bind(&self) -> bool {
        self.idle_decoder.is_frame_aligned() || self.parts.native_rpc_pending()
    }

    pub fn accept_idle_stdout_chunk(&mut self, chunk: &[u8]) -> Result<(), AdapterPumpError> {
        self.idle_decoder
            .set_envelope_spec(self.parts.envelope_spec());
        let mut frame = if chunk.is_empty() {
            self.idle_decoder.drain_pending()
        } else {
            self.idle_decoder.push_chunk(chunk)
        }
        .map_err(|error| {
            let method = self
                .idle_decoder
                .take_rejected_method()
                .or_else(|| sage_acp_core::extract_wire_tag(chunk));
            AdapterPumpError::Frame(sage_acp_core::FrameFailure::from_transport(error, method))
        })?;
        let mut nonfatal_refusal = None;
        loop {
            if let Some(envelope) = self.idle_decoder.take_unadmittable()
                && let Some(batch) = self
                    .parts
                    .route_unadmittable(envelope)
                    .map_err(AdapterPumpError::Frame)?
            {
                self.parts.accept_idle_batch(batch, &mut self.transport)?;
            }
            if let Some(frame) = frame {
                match self.parts.decode_ingress(&frame) {
                    Err(structural_error) => {
                        match self.parts.recover_or_route_dense(&frame, structural_error) {
                            Ok(Some(batch)) => {
                                self.parts.accept_idle_batch(batch, &mut self.transport)?;
                            }
                            Ok(None) => {}
                            Err(failure) => {
                                log_idle_frame_rejection(&frame, "invalid-structure");
                                return Err(AdapterPumpError::Frame(failure));
                            }
                        }
                    }
                    Ok(_)
                        if crate::activation_pump::is_available_commands_update(
                            &frame,
                            self.parts.session().external_session_id.as_str(),
                        ) =>
                    {
                        self.parts.receive_command_update(&frame).map_err(|_| {
                            AdapterPumpError::Frame(
                                sage_acp_core::FrameFailure::from_command_update(
                                    &frame,
                                    self.parts.frame_rejection_note(),
                                ),
                            )
                        })?;
                    }
                    Ok(decoded) => match self.parts.ingest_decoded_idle_frame(&frame, decoded) {
                        Ok(batch) => {
                            if let Err(error) =
                                self.parts.accept_idle_batch(batch, &mut self.transport)
                            {
                                log_idle_frame_rejection(&frame, "non-ignorable-event");
                                return Err(error);
                            }
                        }
                        Err(sage_acp_core::AdapterRuntimeError::ConfigMutationRejected) => {
                            nonfatal_refusal = Some(crate::NonfatalRefusal::ConfigMutation);
                        }
                        Err(
                            sage_acp_core::AdapterRuntimeError::BatchBytes
                            | sage_acp_core::AdapterRuntimeError::BatchCount,
                        ) => {
                            return Err(AdapterPumpError::BatchCapacity);
                        }
                        Err(_) => {
                            log_idle_frame_rejection(&frame, "adapter-rejected");
                            return Err(AdapterPumpError::Frame(
                                sage_acp_core::FrameFailure::from_adapter(
                                    &frame,
                                    self.parts.frame_rejection_note(),
                                ),
                            ));
                        }
                    },
                }
            }
            if self.parts.turn_started() || !self.idle_decoder.has_pending_input() {
                return nonfatal_refusal.map_or(Ok(()), |nonfatal_refusal| {
                    Err(AdapterPumpError::Refused(nonfatal_refusal))
                });
            }
            frame = self.idle_decoder.drain_pending().map_err(|error| {
                let method = self.idle_decoder.take_rejected_method();
                AdapterPumpError::Frame(sage_acp_core::FrameFailure::from_transport(error, method))
            })?;
        }
    }
}
