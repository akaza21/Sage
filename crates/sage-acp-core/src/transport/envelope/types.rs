use super::super::{BoundedMethodTag, StructuralError};

pub(super) const ID_STR_MAX: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TopField {
    Id,
    Method,
    Result,
    Error,
}

impl TopField {
    pub(super) const ALL: [Self; 4] = [Self::Id, Self::Method, Self::Result, Self::Error];

    pub(super) fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// The names one dialect gives the id, method, result and error at the top level of a message.
/// An empty name means that the dialect has no such field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvelopeSpec {
    pub(super) keys: [&'static [u8]; 4],
    pub(super) response_type: Option<&'static [u8]>,
}

impl EnvelopeSpec {
    pub const JSON_RPC: Self = Self {
        keys: [b"id", b"method", b"result", b"error"],
        response_type: None,
    };

    pub const CLAUDE_STREAM_JSON: Self = Self {
        keys: [b"request_id", b"type", b"", b""],
        response_type: None,
    };

    pub const PI_RPC: Self = Self {
        keys: [b"id", b"type", b"data", b"error"],
        response_type: Some(b"response"),
    };

    pub(super) fn key(&self, field: TopField) -> &'static [u8] {
        self.keys[field as usize]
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
