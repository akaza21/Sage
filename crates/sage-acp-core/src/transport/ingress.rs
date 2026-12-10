use sage_core::limits::LIMITS;
use serde_json::Value;

use crate::wire::{StrictDecodeConfig, StructuralError, decode_strict_with_catalog};

use super::{CommandWirePath, Frame};

const TRANSPORT_CONFIG: StrictDecodeConfig = StrictDecodeConfig {
    root_depth: 0,
    count_root_node: false,
    check_method: true,
    defer_scalars: false,
    check_raw_numeric_tokens: true,
    relax_density: false,
};

const RELAXED_DENSITY_TRANSPORT_CONFIG: StrictDecodeConfig = StrictDecodeConfig {
    relax_density: true,
    ..TRANSPORT_CONFIG
};

#[cfg(any(test, feature = "test-support"))]
pub fn validate_structure(frame: &Frame) -> Result<(), StructuralError> {
    decode_structure_with_catalog(frame, || CommandWirePath::for_frame(frame.as_bytes()))
        .map(|_| ())
}

pub(crate) fn decode_structure_with_catalog(
    frame: &Frame,
    catalog: impl FnOnce() -> CommandWirePath,
) -> Result<Value, StructuralError> {
    decode_strict_with_catalog(frame.as_bytes(), TRANSPORT_CONFIG, catalog)
}

pub(crate) fn decode_relaxed_density(frame: &Frame) -> Result<Value, StructuralError> {
    decode_strict_with_catalog(frame.as_bytes(), RELAXED_DENSITY_TRANSPORT_CONFIG, || {
        CommandWirePath::Other
    })
}

pub(crate) fn validate_transport_bytes(raw: &[u8]) -> Result<(), StructuralError> {
    if raw.is_empty() || raw.len() as u64 > LIMITS.wire.frame_bytes || raw.contains(&0) {
        return Err(StructuralError::Syntax);
    }
    decode_strict_with_catalog(raw, TRANSPORT_CONFIG, || CommandWirePath::for_frame(raw))
        .map(|_| ())
}
