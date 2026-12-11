use std::io::{ErrorKind, Write};

use sage_core::limits::LIMITS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameWriteError {
    Empty,
    InvalidDelimiter,
    InvalidUtf8,
    Nul,
    Oversize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameWriteOutcome {
    Complete,
    ZeroByteFailure,
    DeliveryUnknown { bytes_written: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundFrameClass {
    Ordinary,
    /// An ACP `session/prompt` request, which may carry image blocks.
    Prompt,
}

pub struct OutboundFrame {
    payload: Vec<u8>,
    class: OutboundFrameClass,
}

impl OutboundFrame {
    pub fn new(payload: Vec<u8>) -> Result<Self, FrameWriteError> {
        Self::new_with_class(payload, OutboundFrameClass::Ordinary)
    }

    pub fn new_prompt(payload: Vec<u8>) -> Result<Self, FrameWriteError> {
        Self::new_with_class(payload, OutboundFrameClass::Prompt)
    }

    fn new_with_class(
        payload: Vec<u8>,
        class: OutboundFrameClass,
    ) -> Result<Self, FrameWriteError> {
        validate_payload(&payload, class)?;
        Ok(Self { payload, class })
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
    pub fn wire_len(&self) -> usize {
        self.payload
            .len()
            .checked_add(1)
            .expect("validated frame length")
    }
    pub fn class(&self) -> OutboundFrameClass {
        self.class
    }
}

pub(crate) fn write_json_line_blocking<W: Write>(
    output: &mut W,
    frame: &OutboundFrame,
) -> FrameWriteOutcome {
    let mut written = 0_usize;
    for bytes in [frame.payload(), b"\n".as_slice()] {
        let mut offset = 0_usize;
        while offset < bytes.len() {
            match output.write(&bytes[offset..]) {
                Ok(0) => {
                    return if written == 0 {
                        FrameWriteOutcome::ZeroByteFailure
                    } else {
                        FrameWriteOutcome::DeliveryUnknown {
                            bytes_written: written,
                        }
                    };
                }
                Ok(count) => {
                    written += count;
                    offset += count;
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    return if written == 0 {
                        FrameWriteOutcome::ZeroByteFailure
                    } else {
                        FrameWriteOutcome::DeliveryUnknown {
                            bytes_written: written,
                        }
                    };
                }
            }
        }
    }
    if output.flush().is_err() {
        return FrameWriteOutcome::DeliveryUnknown {
            bytes_written: written,
        };
    }
    FrameWriteOutcome::Complete
}

fn validate_payload(payload: &[u8], class: OutboundFrameClass) -> Result<(), FrameWriteError> {
    if payload.is_empty() {
        return Err(FrameWriteError::Empty);
    }
    let limit = match class {
        OutboundFrameClass::Ordinary => LIMITS.wire.frame_bytes as usize,
        OutboundFrameClass::Prompt => sage_core::limits::PROMPT_FRAME_BYTES,
    };
    if payload.len() > limit {
        return Err(FrameWriteError::Oversize);
    }
    if payload.contains(&b'\0') {
        return Err(FrameWriteError::Nul);
    }
    if payload.contains(&b'\r') || payload.contains(&b'\n') {
        return Err(FrameWriteError::InvalidDelimiter);
    }
    std::str::from_utf8(payload).map_err(|_| FrameWriteError::InvalidUtf8)?;
    Ok(())
}
