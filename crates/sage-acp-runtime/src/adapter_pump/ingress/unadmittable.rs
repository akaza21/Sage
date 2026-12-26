use sage_acp_core::{
    AdapterBatch, AdapterRuntimeError, EnvelopeKind, EnvelopeReason, Frame, FrameError,
    FrameFailure, FrameFailureKind, HarnessAdapter, IncrementalFrameDecoder,
    OversizedResponseOutcome, ResourceMapper, ScannedEnvelope, StructuralError, extract_wire_tag,
    scan_envelope,
};

#[derive(Clone, Copy)]
pub(crate) enum StdoutRead<'a> {
    Chunk(&'a [u8]),
    Buffered,
    End,
}

pub(crate) enum DecodedStep {
    None,
    Frame(Frame),
    Unadmittable(Box<ScannedEnvelope>),
}

impl DecodedStep {
    pub(crate) fn read(
        decoder: &mut IncrementalFrameDecoder,
        read: StdoutRead<'_>,
    ) -> Result<Self, FrameFailure> {
        let (frame, chunk) = match read {
            StdoutRead::Chunk(chunk) => (decoder.push_chunk(chunk), chunk),
            StdoutRead::Buffered => (decoder.drain_pending(), &[][..]),
            StdoutRead::End => (decoder.finish(), &[][..]),
        };
        let frame = frame.map_err(|error| transport_failure(decoder, error, chunk))?;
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

pub(crate) enum IngestFailure {
    Frame(FrameFailure),
    Adapter(AdapterRuntimeError),
}

pub(crate) fn ingest_frame<A: HarnessAdapter, R: ResourceMapper>(
    adapter: &mut A,
    frame: &Frame,
    resources: &R,
) -> Result<Option<AdapterBatch>, IngestFailure> {
    let decoded = match adapter.decode_ingress(frame) {
        Ok(decoded) => decoded,
        Err(error) => {
            return recover_or_route_dense_frame(adapter, frame, error, resources)
                .map_err(IngestFailure::Frame);
        }
    };
    match adapter.ingest_decoded(frame, decoded, resources) {
        Ok(batch) => Ok(Some(batch)),
        Err(AdapterRuntimeError::Frame) => Err(IngestFailure::Frame(FrameFailure::from_adapter(
            frame,
            adapter.frame_rejection_note(),
        ))),
        Err(error) => Err(IngestFailure::Adapter(error)),
    }
}
