use crate::codec_json::{JsonValidationError, validate_json_structure_raw};
use crate::frame::{FRAME_PART_PREFIX, MAX_RPC_FRAME_BYTES, SOCKET_FRAME_PART_BYTES, WireFrame};

pub use crate::codec_json::{MAX_JSON_DEPTH, MAX_JSON_NODES};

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
    #[error("frame deserialization error: {message}")]
    Deserialization { message: String },
    #[error("frame serialization error: {message}")]
    Serialization { message: String },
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

pub fn split_frame_parts(json: &str) -> Result<Vec<Vec<u8>>, CodecError> {
    split_frame_parts_with_limit(json, SOCKET_FRAME_PART_BYTES)
}

pub fn split_frame_parts_with_limit(
    json: &str,
    part_bytes: usize,
) -> Result<Vec<Vec<u8>>, CodecError> {
    if json.is_empty() {
        return Err(CodecError::EmptyFrame);
    }
    if part_bytes < 6 {
        return Err(CodecError::InvalidFramePart);
    }
    if json.len() <= part_bytes {
        return Ok(vec![json.as_bytes().to_vec()]);
    }
    let max_payload = part_bytes - 2;
    let mut parts = Vec::new();
    let mut offset = 0;
    while offset < json.len() {
        let remaining = json.len() - offset;
        let end = if remaining <= max_payload {
            json.len()
        } else {
            let mut candidate = offset + max_payload;
            while candidate > offset && !json.is_char_boundary(candidate) {
                candidate -= 1;
            }
            if candidate == offset {
                return Err(CodecError::InvalidUtf8);
            }
            candidate
        };
        let is_final = end == json.len();
        let mut part = Vec::with_capacity(2 + (end - offset));
        part.push(FRAME_PART_PREFIX);
        part.push(if is_final { b'F' } else { b'M' });
        part.extend_from_slice(&json.as_bytes()[offset..end]);
        parts.push(part);
        offset = end;
    }
    Ok(parts)
}

pub struct FramePartAssembler {
    max_bytes: usize,
    in_progress: bool,
    buffer: Vec<u8>,
    received_bytes: u64,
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
            in_progress: false,
            buffer: Vec::new(),
            received_bytes: 0,
        }
    }

    pub fn take_received_bytes(&mut self) -> u64 {
        std::mem::take(&mut self.received_bytes)
    }

    pub fn is_in_progress(&self) -> bool {
        self.in_progress
    }

    pub fn reset(&mut self) {
        self.in_progress = false;
        self.buffer.clear();
    }

    pub fn push_part(&mut self, part: &[u8]) -> Result<Option<Vec<u8>>, CodecError> {
        self.received_bytes += part.len() as u64;
        if part.is_empty() {
            self.reset();
            return Err(CodecError::EmptyFrame);
        }
        if part[0] == FRAME_PART_PREFIX {
            if part.len() < 3 {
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
            match tag {
                b'M' => {
                    self.in_progress = true;
                    self.buffer.extend_from_slice(payload);
                    Ok(None)
                }
                b'F' => {
                    self.buffer.extend_from_slice(payload);
                    let completed = std::mem::take(&mut self.buffer);
                    self.in_progress = false;
                    Ok(Some(completed))
                }
                _ => {
                    self.reset();
                    Err(CodecError::InvalidFramePart)
                }
            }
        } else {
            if self.in_progress {
                self.reset();
                return Err(CodecError::InvalidFramePart);
            }
            if part.len() > self.max_bytes {
                return Err(CodecError::FrameTooLarge {
                    len: part.len(),
                    max_bytes: self.max_bytes,
                });
            }
            Ok(Some(part.to_vec()))
        }
    }
}
