use sage_acp_core::{
    AdapterBatch, EnvelopeKind, EnvelopeReason, Frame, FrameFailure, FrameFailureKind,
    HarnessAdapter, OversizedResponseOutcome, ResourceMapper, ScannedEnvelope, StructuralError,
    scan_envelope,
};

pub(crate) enum DecodedStep {
    None,
    Frame(Frame),
    Unadmittable(ScannedEnvelope),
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
                method = envelope.method.map(|m| m.as_str()).unwrap_or("unknown"),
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
                method = envelope.method.map(|m| m.as_str()).unwrap_or("unknown"),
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
    Err(FrameFailure::from_structure(
        error,
        frame,
        adapter.frame_rejection_note(),
    ))
}
