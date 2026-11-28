use sage_core::limits::LIMITS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameWriteError {
    Empty,
    InvalidDelimiter,
    InvalidUtf8,
    Nul,
    Oversize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameWriteOutcome {
    Complete,
    ZeroByteFailure,
    DeliveryUnknown { bytes_written: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutboundFrameClass {
    Ordinary,
    /// An ACP `session/prompt` request, which may carry image blocks.
    Prompt,
}

pub(crate) struct OutboundFrame {
    payload: Vec<u8>,
    class: OutboundFrameClass,
}

impl OutboundFrame {
    pub(crate) fn new(payload: Vec<u8>) -> Result<Self, FrameWriteError> {
        Self::new_with_class(payload, OutboundFrameClass::Ordinary)
    }

    pub(crate) fn new_prompt(payload: Vec<u8>) -> Result<Self, FrameWriteError> {
        Self::new_with_class(payload, OutboundFrameClass::Prompt)
    }

    fn new_with_class(
        payload: Vec<u8>,
        class: OutboundFrameClass,
    ) -> Result<Self, FrameWriteError> {
        validate_payload(&payload, class)?;
        Ok(Self { payload, class })
    }

    pub(crate) fn payload(&self) -> &[u8] {
        &self.payload
    }
    pub(crate) fn wire_len(&self) -> usize {
        self.payload
            .len()
            .checked_add(1)
            .expect("validated frame length")
    }
    pub(crate) fn class(&self) -> OutboundFrameClass {
        self.class
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_frames_are_capped_at_the_wire_limit() {
        let payload = vec![b' '; LIMITS.wire.frame_bytes as usize + 1];
        assert_eq!(
            OutboundFrame::new(payload).err(),
            Some(FrameWriteError::Oversize)
        );
    }

    #[test]
    fn delimiter_is_rejected() {
        assert_eq!(
            OutboundFrame::new(b"{}\n".to_vec()).err(),
            Some(FrameWriteError::InvalidDelimiter)
        );
    }
}
