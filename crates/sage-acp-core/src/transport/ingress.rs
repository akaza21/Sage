use serde_json::Value;

use crate::wire::{StrictDecodeConfig, StructuralError, decode_strict_with_catalog};

use super::{CommandWirePath, Frame};

const TRANSPORT_CONFIG: StrictDecodeConfig = StrictDecodeConfig {
    root_depth: 0,
    count_root_node: false,
    check_method: true,
    defer_scalars: false,
    check_raw_numeric_tokens: true,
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
