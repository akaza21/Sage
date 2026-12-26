use sage_acp_core::{AdapterRuntimeError, FrameFailure, FrameFailureKind, HarnessAdapter};

use super::{
    CompletedActivationDriverParts, HarnessProcess, idle_diagnostic::log_idle_frame_rejection,
};
use crate::{
    AdapterPumpError, NonfatalRefusal,
    adapter_pump::ingress::unadmittable::{
        recover_or_route_dense_frame, route_unadmittable_envelope, transport_failure,
    },
};

impl<H: HarnessProcess, J> CompletedActivationDriverParts<H, J> {
    pub(crate) fn ready_to_bind(&self) -> bool {
        self.idle_decoder.is_frame_aligned() || self.parts.adapter.native_rpc_pending()
    }

    pub fn accept_idle_stdout_chunk(&mut self, chunk: &[u8]) -> Result<(), AdapterPumpError> {
        self.idle_decoder
            .set_envelope_spec(self.parts.adapter.envelope_spec());
        let mut frame = if chunk.is_empty() {
            self.idle_decoder.drain_pending()
        } else {
            self.idle_decoder.push_chunk(chunk)
        }
        .map_err(|error| transport_failure(&mut self.idle_decoder, error, chunk))?;
        let mut nonfatal_refusal = None;
        loop {
            if let Some(envelope) = self.idle_decoder.take_unadmittable()
                && let Some(batch) = route_unadmittable_envelope(&mut self.parts.adapter, envelope)?
            {
                self.parts.accept_idle_batch(batch, &mut self.transport)?;
            }
            if let Some(frame) = frame {
                let adapter = &mut self.parts.adapter;
                match adapter.decode_ingress(&frame) {
                    Err(error) => {
                        let batch = recover_or_route_dense_frame(
                            adapter,
                            &frame,
                            error,
                            &self.parts.resources,
                        )
                        .inspect_err(|_| log_idle_frame_rejection(&frame, "invalid-structure"))?;
                        if let Some(batch) = batch {
                            self.parts.accept_idle_batch(batch, &mut self.transport)?;
                        }
                    }
                    Ok(_)
                        if crate::activation_pump::is_available_commands_update(
                            &frame,
                            self.parts.session.external_session_id.as_str(),
                        ) =>
                    {
                        adapter.receive_command_update(&frame).map_err(|_| {
                            FrameFailure::for_frame(
                                FrameFailureKind::CommandUpdate,
                                &frame,
                                adapter.frame_rejection_note(),
                            )
                        })?;
                    }
                    Ok(decoded) => {
                        match adapter.ingest_decoded(&frame, decoded, &self.parts.resources) {
                            Ok(batch) => self
                                .parts
                                .accept_idle_batch(batch, &mut self.transport)
                                .inspect_err(|_| {
                                log_idle_frame_rejection(&frame, "non-ignorable-event");
                            })?,
                            Err(AdapterRuntimeError::ConfigMutationRejected) => {
                                nonfatal_refusal = Some(NonfatalRefusal::ConfigMutation);
                            }
                            Err(
                                AdapterRuntimeError::BatchBytes | AdapterRuntimeError::BatchCount,
                            ) => return Err(AdapterPumpError::BatchCapacity),
                            Err(_) => {
                                log_idle_frame_rejection(&frame, "adapter-rejected");
                                return Err(FrameFailure::from_adapter(
                                    &frame,
                                    adapter.frame_rejection_note(),
                                )
                                .into());
                            }
                        }
                    }
                }
            }
            if self.parts.turn_started() || !self.idle_decoder.has_pending_input() {
                return nonfatal_refusal.map_or(Ok(()), |refusal| Err(refusal.into()));
            }
            frame = self
                .idle_decoder
                .drain_pending()
                .map_err(|error| transport_failure(&mut self.idle_decoder, error, &[]))?;
        }
    }
}
