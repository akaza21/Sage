mod command_catalog;
mod diagnostic;
mod egress;
mod framer;
mod ingress;
mod oversize_id;
mod request_digest;
mod writer;

pub(crate) use command_catalog::CommandWirePath;
pub(crate) use diagnostic::{BoundedMethodTag, FrameFailure, FrameFailureKind, extract_wire_tag};
#[cfg(test)]
pub(crate) use egress::BoundedQueue;
#[cfg(all(test, feature = "acp-fixture"))]
pub(crate) use egress::EgressQueue;
pub(crate) use egress::{QueueError, ReservedQueue};
#[cfg(test)]
pub(crate) use framer::FrameReader;
pub(crate) use framer::{Frame, FrameError, IncrementalFrameDecoder};
#[cfg(test)]
pub(crate) use ingress::validate_structure;
pub(crate) use ingress::{StructuralError, validate_structure_with_catalog};
pub(crate) use request_digest::{request_payload_digest, request_value_digest};
pub(crate) use writer::{FrameWriteOutcome, OutboundFrame, OutboundFrameClass};

#[cfg(test)]
mod tests;
