mod command_catalog;
mod diagnostic;
mod egress;
mod envelope;
mod framer;
mod ingress;
mod request_digest;
mod writer;

pub use crate::wire::StructuralError;
pub use command_catalog::CommandWirePath;
pub use diagnostic::{BoundedMethodTag, FrameFailure, FrameFailureKind, extract_wire_tag};
#[cfg(test)]
pub(crate) use egress::BoundedQueue;
#[cfg(any(test, feature = "test-support"))]
pub use egress::EgressQueue;
pub use egress::{QueueError, ReservedQueue};
pub use envelope::{
    EnvelopeId, EnvelopeKind, EnvelopeReason, EnvelopeScanner, EnvelopeSpec, ScannedEnvelope,
    scan_envelope,
};
#[cfg(any(test, feature = "test-support"))]
pub use framer::FrameReader;
pub use framer::{Frame, FrameError, IncrementalFrameDecoder};
#[cfg(any(test, feature = "test-support"))]
pub use ingress::validate_structure;
pub(crate) use ingress::{
    decode_relaxed_density, decode_structure_with_catalog, validate_transport_bytes,
};
pub use request_digest::{request_payload_digest, request_value_digest};
pub(crate) use writer::write_json_line_blocking;
pub use writer::{FrameWriteError, FrameWriteOutcome, OutboundFrame, OutboundFrameClass};

#[cfg(test)]
mod tests;
