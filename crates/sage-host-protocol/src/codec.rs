use std::iter::FusedIterator;
use std::ops::AddAssign;

use crate::codec_json::{JsonValidationError, validate_json_structure_raw};
use crate::frame::{FRAME_PART_PREFIX, MAX_RPC_FRAME_BYTES, SOCKET_FRAME_PART_BYTES, WireFrame};

pub use crate::codec_json::{MAX_JSON_DEPTH, MAX_JSON_NODES};

/// Maximum idle scratch buffer capacity retained by `FramePartAssembler` after `reset()` (`#1412`).
pub const ASSEMBLER_RETAIN_CAPACITY_BYTES: usize = 64 * 1024;

pub fn validate_json_structure(bytes: &[u8], max_bytes: usize) -> Result<(), CodecError> {
    validate_json_structure_raw(bytes, max_bytes).map_err(Into::into)
}

impl From<JsonValidationError> for CodecError {
    fn from(err: JsonValidationError) -> Self {
        match err {
            JsonValidationError::EmptyFrame => Self::EmptyFrame,
            JsonValidationError::FrameTooLarge { len, max_bytes } => {
                Self::FrameTooLarge { len, max_bytes }
            }
            JsonValidationError::NulByte => Self::NulByte,
            JsonValidationError::InvalidUtf8 => Self::InvalidUtf8,
            JsonValidationError::DepthExceeded { max_depth } => Self::DepthExceeded { max_depth },
            JsonValidationError::NodeLimitExceeded { max_nodes } => {
                Self::NodeLimitExceeded { max_nodes }
            }
            JsonValidationError::DuplicateKey => Self::DuplicateKey,
            JsonValidationError::RootNotObject => Self::RootNotObject,
            JsonValidationError::Truncated => Self::Truncated,
            JsonValidationError::InvalidJson => Self::InvalidJson,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CodecError {
    #[error("frame payload is empty")]
    EmptyFrame,
    #[error("frame length {len} exceeds maximum {max_bytes} bytes")]
    FrameTooLarge { len: usize, max_bytes: usize },
    #[error("frame contains raw NUL byte")]
    NulByte,
    #[error("frame is not valid UTF-8")]
    InvalidUtf8,
    #[error("frame JSON nesting depth exceeds maximum {max_depth}")]
    DepthExceeded { max_depth: usize },
    #[error("frame JSON node count exceeds maximum {max_nodes}")]
    NodeLimitExceeded { max_nodes: usize },
    #[error("frame JSON object contains duplicate key")]
    DuplicateKey,
    #[error("frame root must be a JSON object")]
    RootNotObject,
    #[error("frame JSON is truncated before completion")]
    Truncated,
    #[error("invalid JSON syntax in frame")]
    InvalidJson,
    #[error("invalid multipart frame part")]
    InvalidFramePart,
    #[error("invalid compressed frame payload")]
    InvalidCompressedFrame,
    #[error("frame deserialization error: {message}")]
    Deserialization { message: String },
    #[error("frame serialization error: {message}")]
    Serialization { message: String },
}

/// Logical JSON vs framed wire byte accounting for a frame or stream (`#1384`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WireFrameBytes {
    pub logical: u64,
    pub framed: u64,
    pub parts: u32,
}

impl AddAssign for WireFrameBytes {
    fn add_assign(&mut self, rhs: Self) {
        self.logical = self.logical.saturating_add(rhs.logical);
        self.framed = self.framed.saturating_add(rhs.framed);
        self.parts = self.parts.saturating_add(rhs.parts);
    }
}

pub fn validate_frame_len(len: u32, max_bytes: usize) -> Result<usize, CodecError> {
    let size = len as usize;
    if size == 0 {
        return Err(CodecError::EmptyFrame);
    }
    if size > max_bytes {
        return Err(CodecError::FrameTooLarge {
            len: size,
            max_bytes,
        });
    }
    Ok(size)
}

pub fn decode_length_prefixed_header(
    header: [u8; 4],
    max_bytes: usize,
) -> Result<usize, CodecError> {
    let len = u32::from_be_bytes(header);
    validate_frame_len(len, max_bytes)
}

pub fn encode_length_prefixed(frame: &WireFrame) -> Result<Vec<u8>, CodecError> {
    let json = encode_frame(frame)?;
    let len = u32::try_from(json.len()).map_err(|_| CodecError::FrameTooLarge {
        len: json.len(),
        max_bytes: frame.max_frame_bytes(),
    })?;
    let mut out = Vec::with_capacity(4 + json.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(json.as_bytes());
    Ok(out)
}

pub fn decode_frame_bytes(bytes: &[u8], max_bytes: usize) -> Result<WireFrame, CodecError> {
    validate_json_structure(bytes, max_bytes)?;
    serde_json::from_slice(bytes).map_err(|err| CodecError::Deserialization {
        message: err.to_string(),
    })
}

pub fn encode_frame(frame: &WireFrame) -> Result<String, CodecError> {
    let json = serde_json::to_string(frame).map_err(|err| CodecError::Serialization {
        message: err.to_string(),
    })?;
    let max_bytes = frame.max_frame_bytes();
    let len = json.len();
    match validate_json_structure(json.as_bytes(), max_bytes) {
        Err(CodecError::NodeLimitExceeded { .. } | CodecError::DepthExceeded { .. }) => {
            Err(CodecError::FrameTooLarge { len, max_bytes })
        }
        checked => checked.map(|()| json),
    }
}

/// Borrowed slice of one wire frame part produced without heap copies (`#1412`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramePartSlice<'a> {
    /// `None` for unfragmented single-part frames; `Some([0x1e, b'M' | b'F'])` for multipart frames.
    pub prefix: Option<[u8; 2]>,
    /// Valid UTF-8 char-boundary payload slice borrowed directly from the encoded JSON string.
    pub payload: &'a str,
}

impl<'a> FramePartSlice<'a> {
    pub const fn wire_len(&self) -> usize {
        let prefix_len = match self.prefix {
            Some(_) => 2,
            None => 0,
        };
        prefix_len + self.payload.len()
    }

    pub const fn is_final(&self) -> bool {
        match self.prefix {
            None | Some([_, b'F']) => true,
            Some(_) => false,
        }
    }

    /// Builds a stack-allocated length-prefixed header (`4` bytes single-part, `6` bytes multipart)
    /// for zero-copy vectored writes on SSH/IPC transports (`#1412`).
    pub fn length_prefixed_header(&self) -> Result<([u8; 6], usize), CodecError> {
        let wire_len = self.wire_len();
        let len = u32::try_from(wire_len).map_err(|_| CodecError::FrameTooLarge {
            len: wire_len,
            max_bytes: u32::MAX as usize,
        })?;
        let mut header = [0u8; 6];
        header[..4].copy_from_slice(&len.to_be_bytes());
        if let Some(prefix) = self.prefix {
            header[4] = prefix[0];
            header[5] = prefix[1];
            Ok((header, 6))
        } else {
            Ok((header, 4))
        }
    }
}

/// Zero-copy iterator yielding UTF-8-aligned `FramePartSlice` chunks from an encoded JSON frame (`#1412`).
#[derive(Debug, Clone, Copy)]
pub struct FrameParts<'a> {
    json: &'a str,
    part_bytes: usize,
    offset: usize,
    single_part: bool,
    done: bool,
}

impl<'a> FrameParts<'a> {
    /// Computes logical vs framed byte totals across all remaining parts without heap allocation (`#1384`).
    pub fn measure_wire_bytes(self, per_part_overhead: u64) -> WireFrameBytes {
        let mut stats = WireFrameBytes::default();
        for part in self {
            stats.logical = stats.logical.saturating_add(part.payload.len() as u64);
            stats.framed = stats
                .framed
                .saturating_add(per_part_overhead.saturating_add(part.wire_len() as u64));
            stats.parts = stats.parts.saturating_add(1);
        }
        stats
    }
}

impl<'a> Iterator for FrameParts<'a> {
    type Item = FramePartSlice<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        if self.single_part {
            self.done = true;
            return Some(FramePartSlice {
                prefix: None,
                payload: self.json,
            });
        }
        let max_payload = self.part_bytes - 2;
        let remaining = self.json.len() - self.offset;
        let end = if remaining <= max_payload {
            self.json.len()
        } else {
            let mut candidate = self.offset + max_payload;
            while candidate > self.offset && !self.json.is_char_boundary(candidate) {
                candidate -= 1;
            }
            candidate
        };
        let is_final = end == self.json.len();
        let payload = &self.json[self.offset..end];
        self.offset = end;
        if is_final {
            self.done = true;
        }
        Some(FramePartSlice {
            prefix: Some([FRAME_PART_PREFIX, if is_final { b'F' } else { b'M' }]),
            payload,
        })
    }
}

impl FusedIterator for FrameParts<'_> {}

/// Streams UTF-8-aligned frame parts borrowing directly from `json` without copying (`#1412`).
pub fn iter_frame_parts(json: &str, part_bytes: usize) -> Result<FrameParts<'_>, CodecError> {
    if json.is_empty() {
        return Err(CodecError::EmptyFrame);
    }
    if part_bytes < 6 {
        return Err(CodecError::InvalidFramePart);
    }
    Ok(FrameParts {
        json,
        part_bytes,
        offset: 0,
        single_part: json.len() <= part_bytes,
        done: false,
    })
}

/// Streams UTF-8-aligned frame parts using `SOCKET_FRAME_PART_BYTES` (`48 KiB`, `#1412`).
pub fn iter_socket_frame_parts(json: &str) -> Result<FrameParts<'_>, CodecError> {
    iter_frame_parts(json, SOCKET_FRAME_PART_BYTES)
}

pub fn split_frame_parts(json: &str) -> Result<Vec<Vec<u8>>, CodecError> {
    split_frame_parts_with_limit(json, SOCKET_FRAME_PART_BYTES)
}

pub fn split_frame_parts_with_limit(
    json: &str,
    part_bytes: usize,
) -> Result<Vec<Vec<u8>>, CodecError> {
    let mut parts = Vec::new();
    for part in iter_frame_parts(json, part_bytes)? {
        let mut buf = Vec::with_capacity(part.wire_len());
        if let Some(prefix) = part.prefix {
            buf.extend_from_slice(&prefix);
        }
        buf.extend_from_slice(part.payload.as_bytes());
        parts.push(buf);
    }
    Ok(parts)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AssemblerMode {
    Idle,
    Json,
    Deflate,
}

pub struct FramePartAssembler {
    pub(crate) max_bytes: usize,
    pub(crate) mode: AssemblerMode,
    pub(crate) buffer: Vec<u8>,
    pub(crate) received_bytes: u64,
    pub(crate) current_framed: u64,
    pub(crate) current_parts: u32,
    pub(crate) received_stats: WireFrameBytes,
}

impl Default for FramePartAssembler {
    fn default() -> Self {
        Self::new(MAX_RPC_FRAME_BYTES)
    }
}

impl FramePartAssembler {
    pub const fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            mode: AssemblerMode::Idle,
            buffer: Vec::new(),
            received_bytes: 0,
            current_framed: 0,
            current_parts: 0,
            received_stats: WireFrameBytes {
                logical: 0,
                framed: 0,
                parts: 0,
            },
        }
    }

    pub fn take_received_bytes(&mut self) -> u64 {
        std::mem::take(&mut self.received_bytes)
    }

    pub fn take_received_stats(&mut self) -> WireFrameBytes {
        std::mem::take(&mut self.received_stats)
    }

    pub fn buffer_capacity(&self) -> usize {
        self.buffer.capacity()
    }

    pub fn is_in_progress(&self) -> bool {
        self.mode != AssemblerMode::Idle
    }

    pub fn reset(&mut self) {
        self.mode = AssemblerMode::Idle;
        self.current_framed = 0;
        self.current_parts = 0;
        if self.buffer.capacity() > ASSEMBLER_RETAIN_CAPACITY_BYTES {
            self.buffer = Vec::new();
        } else {
            self.buffer.clear();
        }
    }

    pub fn push_part(&mut self, part: &[u8]) -> Result<Option<Vec<u8>>, CodecError> {
        self.push_part_measured(part, 0)
            .map(|completed| completed.map(|(bytes, _)| bytes))
    }

    /// Pushes one transport part while recording logical vs framed wire bytes (`#1384`, `#1412`).
    pub fn push_part_measured(
        &mut self,
        part: &[u8],
        framing_overhead: u64,
    ) -> Result<Option<(Vec<u8>, WireFrameBytes)>, CodecError> {
        self.received_bytes += part.len() as u64;
        if part.is_empty() {
            self.reset();
            return Err(CodecError::EmptyFrame);
        }
        if part[0] == FRAME_PART_PREFIX {
            if self.mode == AssemblerMode::Deflate || part.len() < 3 {
                self.reset();
                return Err(CodecError::InvalidFramePart);
            }
            let tag = part[1];
            let payload = &part[2..];
            if std::str::from_utf8(payload).is_err() {
                self.reset();
                return Err(CodecError::InvalidUtf8);
            }
            let next_len = self.buffer.len().saturating_add(payload.len());
            if next_len > self.max_bytes {
                self.reset();
                return Err(CodecError::FrameTooLarge {
                    len: next_len,
                    max_bytes: self.max_bytes,
                });
            }
            self.current_framed = self
                .current_framed
                .saturating_add(framing_overhead.saturating_add(part.len() as u64));
            self.current_parts = self.current_parts.saturating_add(1);
            match tag {
                b'M' => {
                    self.mode = AssemblerMode::Json;
                    self.buffer.extend_from_slice(payload);
                    Ok(None)
                }
                b'F' => {
                    self.buffer.extend_from_slice(payload);
                    let completed = std::mem::take(&mut self.buffer);
                    let stats = WireFrameBytes {
                        logical: completed.len() as u64,
                        framed: self.current_framed,
                        parts: self.current_parts,
                    };
                    self.mode = AssemblerMode::Idle;
                    self.current_framed = 0;
                    self.current_parts = 0;
                    self.received_stats += stats;
                    Ok(Some((completed, stats)))
                }
                _ => {
                    self.reset();
                    Err(CodecError::InvalidFramePart)
                }
            }
        } else {
            if self.mode != AssemblerMode::Idle {
                self.reset();
                return Err(CodecError::InvalidFramePart);
            }
            if part.len() > self.max_bytes {
                self.reset();
                return Err(CodecError::FrameTooLarge {
                    len: part.len(),
                    max_bytes: self.max_bytes,
                });
            }
            let stats = WireFrameBytes {
                logical: part.len() as u64,
                framed: framing_overhead.saturating_add(part.len() as u64),
                parts: 1,
            };
            self.received_stats += stats;
            Ok(Some((part.to_vec(), stats)))
        }
    }
}
