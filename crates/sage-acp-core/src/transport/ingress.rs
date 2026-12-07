use serde_json::Value;

use crate::wire::{StrictDecodeConfig, decode_strict_with_catalog};

use super::{CommandWirePath, Frame};

const TRANSPORT_CONFIG: StrictDecodeConfig = StrictDecodeConfig {
    root_depth: 0,
    count_root_node: false,
    check_method: true,
    defer_scalars: false,
    check_raw_numeric_tokens: true,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralError {
    ArrayTooLarge,
    Batch,
    DecodedKeyTooLarge,
    Depth,
    DuplicateKey,
    MethodTooLarge,
    MethodType,
    Nodes,
    NumericTokenTooLarge,
    ObjectTooLarge,
    RootType,
    Syntax,
}

impl StructuralError {
    pub fn diagnostic_label(self) -> &'static str {
        match self {
            Self::ArrayTooLarge => "array entry count limit exceeded",
            Self::Batch => "JSON-RPC batch frames are not supported",
            Self::DecodedKeyTooLarge => "object key byte limit exceeded",
            Self::Depth => "JSON nesting depth limit exceeded",
            Self::DuplicateKey => "duplicate JSON object key",
            Self::MethodTooLarge => "JSON-RPC method name limit exceeded",
            Self::MethodType => "invalid JSON-RPC method type",
            Self::Nodes => "JSON node count limit exceeded",
            Self::NumericTokenTooLarge => "JSON numeric token limit exceeded",
            Self::ObjectTooLarge => "object member count limit exceeded",
            Self::RootType => "protocol frame root is not a JSON object",
            Self::Syntax => "invalid JSON syntax",
        }
    }

    pub fn is_density_overflow(self) -> bool {
        matches!(
            self,
            Self::ArrayTooLarge
                | Self::ObjectTooLarge
                | Self::Nodes
                | Self::Depth
                | Self::DecodedKeyTooLarge
        )
    }
}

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
