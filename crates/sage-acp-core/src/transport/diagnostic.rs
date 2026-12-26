use super::method_tag::{BoundedMethodTag, extract_wire_tag};
use super::{Frame, FrameError, StructuralError};

/// Specific, bounded, non-secret classification of a protocol frame failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameFailureKind {
    Transport(FrameError),
    Structure(StructuralError),
    OversizedAnswer,
    AdapterRejected,
    CommandUpdate,
    IdleEgress,
    PayloadContract,
}

impl FrameFailureKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Transport(error) => error.diagnostic_label(),
            Self::Structure(error) => error.diagnostic_label(),
            Self::OversizedAnswer => "unexpected or malformed oversized RPC response",
            Self::AdapterRejected => "adapter rejected protocol frame",
            Self::CommandUpdate => "invalid available commands update frame",
            Self::IdleEgress => "adapter emitted disallowed egress while idle",
            Self::PayloadContract => "payload violated durable contract bounds",
        }
    }
}

/// Actionable, `Copy`-safe metadata for a rejected protocol frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameFailure {
    pub kind: FrameFailureKind,
    pub method: Option<BoundedMethodTag>,
    pub note: Option<&'static str>,
}

impl FrameFailure {
    pub fn kind_only(kind: FrameFailureKind) -> Self {
        Self {
            kind,
            method: None,
            note: None,
        }
    }

    pub fn from_adapter(frame: &Frame, note: Option<&'static str>) -> Self {
        Self::for_frame(FrameFailureKind::AdapterRejected, frame, note)
    }

    pub fn for_frame(kind: FrameFailureKind, frame: &Frame, note: Option<&'static str>) -> Self {
        Self {
            kind,
            method: extract_wire_tag(frame.as_bytes()),
            note,
        }
    }

    pub fn from_envelope(envelope: &super::ScannedEnvelope, note: Option<&'static str>) -> Self {
        let kind = match envelope.reason {
            super::EnvelopeReason::Oversize => FrameFailureKind::Transport(FrameError::Oversize),
            super::EnvelopeReason::Dense(error) => FrameFailureKind::Structure(error),
        };
        Self {
            kind,
            method: envelope.method,
            note,
        }
    }

    pub fn summary(&self) -> String {
        let note = self.note.map(|note| format!(": {note}"));
        let method = self.method.map(|method| format!(" (method: {method})"));
        format!(
            "harness sent a malformed protocol frame: {}{}{}",
            self.kind.label(),
            note.unwrap_or_default(),
            method.unwrap_or_default()
        )
    }
}

impl std::fmt::Display for FrameFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.summary())
    }
}

impl std::error::Error for FrameFailure {}
