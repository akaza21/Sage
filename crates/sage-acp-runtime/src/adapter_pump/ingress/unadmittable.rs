use sage_acp_core::{
    AdapterBatch, AdapterRuntimeError, EnvelopeKind, EnvelopeReason, Frame, FrameError,
    FrameFailure, FrameFailureKind, HarnessAdapter, IncrementalFrameDecoder,
    OversizedResponseOutcome, ResourceMapper, ScannedEnvelope, StructuralError, extract_wire_tag,
    scan_envelope,
};

use super::{
    super::{
        AdapterPump,
        batch_journal::AdapterBatchJournal,
        error::{AdapterPumpError, NonfatalRefusal},
    },
    shape::IngestMode,
};

pub(crate) enum DecodedStep {
    None,
    Frame(Frame),
    Unadmittable(Box<ScannedEnvelope>),
}

impl DecodedStep {
    pub(crate) fn take(
        decoder: &mut IncrementalFrameDecoder,
        read: Result<Option<Frame>, FrameError>,
        chunk: &[u8],
    ) -> Result<Self, FrameFailure> {
        let frame = read.map_err(|error| transport_failure(decoder, error, chunk))?;
        Ok(match (decoder.take_unadmittable(), frame) {
            (Some(envelope), _) => Self::Unadmittable(Box::new(envelope)),
            (None, Some(frame)) => Self::Frame(frame),
            (None, None) => Self::None,
        })
    }
}

pub(crate) fn transport_failure(
    decoder: &mut IncrementalFrameDecoder,
    error: FrameError,
    chunk: &[u8],
) -> FrameFailure {
    let method = decoder
        .take_rejected_method()
        .or_else(|| extract_wire_tag(chunk));
    FrameFailure {
        kind: FrameFailureKind::Transport(error),
        method,
        note: None,
    }
}

/// Unified Plane A router for oversized (`> 1 MiB`) and structurally dense
/// (`<= 1 MiB` density overflow) envelopes across active, idle, and activation
/// pumps.
pub(crate) fn route_unadmittable_envelope<A: HarnessAdapter>(
    adapter: &mut A,
    envelope: ScannedEnvelope,
) -> Result<Option<AdapterBatch>, FrameFailure> {
    match envelope.kind {
        EnvelopeKind::Request => {
            tracing::warn!(
                method = envelope.method.as_ref().map_or("unknown", |m| m.as_str()),
                bytes = envelope.bytes,
                dense_depth = envelope.dense_depth_exceeded,
                "unadmittable harness request; emitting bounded error reply"
            );
            adapter
                .accept_oversized_request(&envelope)
                .map_err(|_| FrameFailure::from_envelope(&envelope, adapter.frame_rejection_note()))
        }
        EnvelopeKind::Response => {
            let Some(id) = envelope.id.as_ref() else {
                return Ok(None);
            };
            match adapter.accept_oversized_response(id) {
                OversizedResponseOutcome::Matched => Ok(None),
                OversizedResponseOutcome::Unknown => {
                    tracing::warn!(
                        bytes = envelope.bytes,
                        "dropped unmatched or late unadmittable response"
                    );
                    Ok(None)
                }
                OversizedResponseOutcome::Violation => {
                    Err(FrameFailure::kind_only(FrameFailureKind::OversizedAnswer))
                }
            }
        }
        EnvelopeKind::Notification => {
            tracing::warn!(
                method = envelope.method.as_ref().map_or("unknown", |m| m.as_str()),
                bytes = envelope.bytes,
                dense_depth = envelope.dense_depth_exceeded,
                "skipped unadmittable notification"
            );
            adapter
                .oversize_notification(envelope.method, envelope.bytes)
                .map_err(|_| FrameFailure::from_envelope(&envelope, adapter.frame_rejection_note()))
        }
        EnvelopeKind::Malformed => Err(FrameFailure::from_envelope(
            &envelope,
            adapter.frame_rejection_note(),
        )),
    }
}

/// Attempts adapter-level structural recovery first, then falls back to the
/// unified `EnvelopeScanner` route when `error.is_density_overflow()`.
pub(crate) fn recover_or_route_dense_frame<A: HarnessAdapter, R: ResourceMapper>(
    adapter: &mut A,
    frame: &Frame,
    error: StructuralError,
    resources: &R,
) -> Result<Option<AdapterBatch>, FrameFailure> {
    if let Ok(batch) = adapter.recover_structural_frame(frame, error, resources) {
        return Ok(Some(batch));
    }
    if error.is_density_overflow() {
        let envelope = scan_envelope(
            frame.as_bytes(),
            adapter.envelope_spec(),
            EnvelopeReason::Dense(error),
        );
        return route_unadmittable_envelope(adapter, envelope);
    }
    Err(FrameFailure::for_frame(
        FrameFailureKind::Structure(error),
        frame,
        adapter.frame_rejection_note(),
    ))
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(super) async fn accept_unadmittable(
        &mut self,
        envelope: ScannedEnvelope,
        now_millis: i64,
        mode: IngestMode,
    ) -> Result<bool, AdapterPumpError> {
        self.ensure_live()?;
        match route_unadmittable_envelope(&mut self.adapter, envelope) {
            Ok(Some(batch)) => {
                self.accept_batch(batch, now_millis, mode).await?;
                Ok(true)
            }
            Ok(None) => Ok(true),
            Err(failure) => self.fail_frame_for_mode(mode, failure).await,
        }
    }

    pub(super) async fn accept_optional(
        &mut self,
        step: DecodedStep,
        now_millis: i64,
        mode: IngestMode,
    ) -> Result<bool, AdapterPumpError> {
        let frame = match step {
            DecodedStep::None => return Ok(false),
            DecodedStep::Unadmittable(envelope) => {
                return self.accept_unadmittable(*envelope, now_millis, mode).await;
            }
            DecodedStep::Frame(frame) => frame,
        };
        self.ensure_live()?;
        self.enforce_provisional_deadline(now_millis)?;
        let decoded = match self.adapter.decode_ingress(&frame) {
            Ok(decoded) => decoded,
            Err(structural_error) => {
                if self.skip_stdout_preamble(&frame) {
                    return Ok(false);
                }
                match recover_or_route_dense_frame(
                    &mut self.adapter,
                    &frame,
                    structural_error,
                    &self.resources,
                ) {
                    Ok(Some(batch)) => {
                        self.accept_batch(batch, now_millis, mode).await?;
                        return Ok(true);
                    }
                    Ok(None) => return Ok(true),
                    Err(failure) => return self.fail_frame_for_mode(mode, failure).await,
                }
            }
        };
        self.stdout_preamble = None;
        let batch = match self
            .adapter
            .ingest_decoded(&frame, decoded, &self.resources)
        {
            Ok(batch) => {
                self.refresh_provisional_deadline(now_millis);
                batch
            }
            Err(AdapterRuntimeError::MandatoryDenyTeardown) => {
                return self.fail_deferred_mandatory_deny(mode).await;
            }
            Err(AdapterRuntimeError::Frame) => {
                let failure =
                    FrameFailure::from_adapter(&frame, self.adapter.frame_rejection_note());
                return self.fail_frame_for_mode(mode, failure).await;
            }
            Err(error) if let Some(refusal) = NonfatalRefusal::from_adapter(&error) => {
                if matches!(mode, IngestMode::Deferred) && !self.pending.is_empty() {
                    self.flush_deferred().await?;
                }
                if matches!(refusal, NonfatalRefusal::SignIn) {
                    self.fail_turn_for_sign_in(now_millis, frame.len()).await?;
                }
                return Err(refusal.into());
            }
            Err(error) => {
                if matches!(mode, IngestMode::Deferred) && !self.pending.is_empty() {
                    let _ = self.flush_deferred().await;
                }
                self.pending.clear();
                self.teardown = true;
                return Err(error.into());
            }
        };
        self.accept_ingested(batch, now_millis, mode).await?;
        Ok(true)
    }
}
