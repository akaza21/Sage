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
    pub(super) const RAISED_WHILE_DECODING: [Self; 8] = [
        Self::Depth,
        Self::Nodes,
        Self::ObjectTooLarge,
        Self::ArrayTooLarge,
        Self::DecodedKeyTooLarge,
        Self::DuplicateKey,
        Self::MethodTooLarge,
        Self::MethodType,
    ];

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
