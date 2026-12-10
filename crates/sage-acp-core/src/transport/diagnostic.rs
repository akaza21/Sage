use sage_core::limits::LIMITS;

use super::{Frame, FrameError, StructuralError};

const METHOD_TAG_MAX: usize = 64;
const METHOD_SCAN_BYTES: usize = 32_768;

/// Bounded, `Copy`-safe ASCII identifier extracted from a frame header (`"method"` or `"type"`),
/// strictly stripped of path-like or secret-like sequences before diagnostics or storage.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BoundedMethodTag {
    len: u8,
    bytes: [u8; METHOD_TAG_MAX],
}

impl BoundedMethodTag {
    pub fn from_str_sanitized(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('/')
            || trimmed.contains("..")
            || trimmed.contains("//")
            || trimmed.contains('\\')
            || trimmed.contains(":\\")
            || trimmed.contains('?')
            || trimmed.contains('=')
            || trimmed.contains('@')
        {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("sk-") || lower.contains("bearer") || lower.contains("token=") {
            return None;
        }
        if !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.' | b':'))
        {
            return None;
        }
        let clipped = trimmed.len().min(METHOD_TAG_MAX);
        let mut bytes = [0_u8; METHOD_TAG_MAX];
        bytes[..clipped].copy_from_slice(&trimmed.as_bytes()[..clipped]);
        Some(Self {
            len: clipped as u8,
            bytes,
        })
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("")
    }
}

impl std::fmt::Debug for BoundedMethodTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::fmt::Display for BoundedMethodTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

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

    pub fn from_transport(error: FrameError, method: Option<BoundedMethodTag>) -> Self {
        Self {
            kind: FrameFailureKind::Transport(error),
            method,
            note: None,
        }
    }

    pub fn from_structure(
        error: StructuralError,
        frame: &Frame,
        note: Option<&'static str>,
    ) -> Self {
        Self {
            kind: FrameFailureKind::Structure(error),
            method: extract_wire_tag(frame.as_bytes()),
            note,
        }
    }

    pub fn from_adapter(frame: &Frame, note: Option<&'static str>) -> Self {
        Self {
            kind: FrameFailureKind::AdapterRejected,
            method: extract_wire_tag(frame.as_bytes()),
            note,
        }
    }

    pub fn from_command_update(frame: &Frame, note: Option<&'static str>) -> Self {
        Self {
            kind: FrameFailureKind::CommandUpdate,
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
        let mut out = format!(
            "harness sent a malformed protocol frame: {}",
            self.kind.label()
        );
        if let Some(note) = self.note {
            out.push_str(": ");
            out.push_str(note);
        }
        if let Some(method) = self.method {
            out.push_str(" (method: ");
            out.push_str(method.as_str());
            out.push(')');
        }
        out
    }
}

impl std::fmt::Display for FrameFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.summary())
    }
}

impl std::error::Error for FrameFailure {}

/// Scans at most the opening header prefix of `bytes` for a top-level JSON `"method"` or `"type"`
/// string without allocating a full DOM, staying O(<=32 KiB) even on multi-megabyte frames.
pub fn extract_wire_tag(bytes: &[u8]) -> Option<BoundedMethodTag> {
    let limit = bytes
        .len()
        .min(LIMITS.wire.frame_bytes as usize)
        .min(METHOD_SCAN_BYTES);
    let prefix = &bytes[..limit];
    if let Some(method) = scan_top_level_string_field(prefix, b"method")
        && let Some(tag) = BoundedMethodTag::from_str_sanitized(method)
    {
        return Some(tag);
    }
    let kind = scan_top_level_string_field(prefix, b"type")?;
    BoundedMethodTag::from_str_sanitized(kind)
}

fn scan_top_level_string_field<'a>(bytes: &'a [u8], key: &[u8]) -> Option<&'a str> {
    let mut i = skip_ws(bytes, 0);
    if *bytes.get(i)? != b'{' {
        return None;
    }
    i += 1;
    let mut depth = 1usize;
    let mut expect_key = true;
    while i < bytes.len() {
        i = skip_ws(bytes, i);
        let b = *bytes.get(i)?;
        match b {
            b'"' => {
                let (end, val_bytes) = scan_string(bytes, i)?;
                i = end;
                if depth == 1 && expect_key {
                    let after_key = skip_ws(bytes, i);
                    if bytes.get(after_key) == Some(&b':') {
                        let val_start = skip_ws(bytes, after_key + 1);
                        if val_bytes == key && bytes.get(val_start) == Some(&b'"') {
                            let (_, target) = scan_string(bytes, val_start)?;
                            return std::str::from_utf8(target).ok();
                        }
                        i = after_key + 1;
                        expect_key = false;
                        continue;
                    }
                }
                expect_key = false;
            }
            b'{' | b'[' => {
                depth += 1;
                expect_key = b == b'{';
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return None;
                }
                expect_key = false;
                i += 1;
            }
            b',' => {
                expect_key = depth == 1;
                i += 1;
            }
            _ => {
                expect_key = false;
                i += 1;
            }
        }
    }
    None
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while let Some(b) = bytes.get(i) {
        if b.is_ascii_whitespace() {
            i += 1;
        } else {
            break;
        }
    }
    i
}

fn scan_string(bytes: &[u8], start: usize) -> Option<(usize, &[u8])> {
    let mut i = start + 1;
    let content_start = i;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some((i + 1, &bytes[content_start..i])),
            _ => i += 1,
        }
    }
    None
}
