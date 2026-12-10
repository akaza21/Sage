use super::super::{BoundedMethodTag, StructuralError};

pub(super) const ID_STR_MAX: usize = 512;

/// Dialect-specific top-level envelope key specification (up to 4 keys).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvelopeSpec {
    pub id_key: &'static [u8],
    pub method_key: &'static [u8],
    pub result_key: Option<&'static [u8]>,
    pub error_key: Option<&'static [u8]>,
    pub response_type: Option<&'static [u8]>,
}

impl EnvelopeSpec {
    pub const JSON_RPC: Self = Self {
        id_key: b"id",
        method_key: b"method",
        result_key: Some(b"result"),
        error_key: Some(b"error"),
        response_type: None,
    };

    pub const CLAUDE_STREAM_JSON: Self = Self {
        id_key: b"request_id",
        method_key: b"type",
        result_key: None,
        error_key: None,
        response_type: None,
    };

    pub const PI_RPC: Self = Self {
        id_key: b"id",
        method_key: b"type",
        result_key: Some(b"data"),
        error_key: Some(b"error"),
        response_type: Some(b"response"),
    };

    pub(super) fn key_bytes(&self, index: u8) -> Option<&'static [u8]> {
        match index {
            0 => Some(self.id_key),
            1 => Some(self.method_key),
            2 => self.result_key,
            3 => self.error_key,
            _ => None,
        }
    }

    pub(super) fn initial_mask(&self) -> u8 {
        let mut mask = 0b0011_u8;
        if self.result_key.is_some() {
            mask |= 0b0100;
        }
        if self.error_key.is_some() {
            mask |= 0b1000;
        }
        mask
    }
}

impl Default for EnvelopeSpec {
    fn default() -> Self {
        Self::JSON_RPC
    }
}

/// Inline, heap-free representation of a captured top-level request/response id.
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "inline fixed-size string id keeps EnvelopeScanner zero-heap"
)]
pub enum EnvelopeId {
    Num(u64),
    Str { bytes: [u8; ID_STR_MAX], len: u16 },
    Unaddressable,
}

impl EnvelopeId {
    pub(super) fn from_str_bytes(raw: &[u8]) -> Self {
        let mut bytes = [0_u8; ID_STR_MAX];
        let len = raw.len().min(ID_STR_MAX);
        bytes[..len].copy_from_slice(&raw[..len]);
        Self::Str {
            bytes,
            len: len as u16,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str { bytes, len } => std::str::from_utf8(&bytes[..usize::from(*len)]).ok(),
            _ => None,
        }
    }

    pub fn to_json_value(&self) -> Option<serde_json::Value> {
        match self {
            Self::Num(value) => Some(serde_json::Value::from(*value)),
            Self::Str { .. } => self.as_str().map(serde_json::Value::from),
            Self::Unaddressable => None,
        }
    }
}

impl std::fmt::Debug for EnvelopeId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Num(value) => write!(f, "Num({value})"),
            Self::Str { .. } => write!(f, "Str({:?})", self.as_str().unwrap_or("")),
            Self::Unaddressable => f.write_str("Unaddressable"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeKind {
    Request,
    Response,
    Notification,
    Malformed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeReason {
    Oversize,
    Dense(StructuralError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedEnvelope {
    pub kind: EnvelopeKind,
    pub id: Option<EnvelopeId>,
    pub method: Option<BoundedMethodTag>,
    pub bytes: u64,
    pub dense_depth_exceeded: bool,
    pub reason: EnvelopeReason,
}
