#[cfg(any(test, feature = "test-support"))]
use tokio::io::{AsyncRead, AsyncReadExt};

use sage_core::limits::{LIMITS, UNTERMINATED_LINE_BYTES};

use super::envelope::{
    EnvelopeKind, EnvelopeReason, EnvelopeScanner, EnvelopeSpec, ScannedEnvelope,
};
use super::{BoundedMethodTag, extract_wire_tag};

const READ_CHUNK_BYTES: usize = 8 * 1024;
const FRAME_LIMIT: usize = LIMITS.wire.frame_bytes as usize;

struct Discarding {
    scanner: EnvelopeScanner,
    fallback_method: Option<BoundedMethodTag>,
}

impl Discarding {
    fn method(&self) -> Option<BoundedMethodTag> {
        self.scanner.method_tag().or(self.fallback_method)
    }
}

/// A validated UTF-8 JSON frame. Raw bytes are deliberately private and this
/// type intentionally has no `Debug`, `Clone`, or serialization implementation.
pub struct Frame(Vec<u8>);

#[expect(clippy::len_without_is_empty, reason = "a frame is never empty")]
impl Frame {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    Io,
    InvalidUtf8,
    Nul,
    Oversize,
    PartialEof,
    UnexpectedDelimiter,
    ChunkCapacity,
    InputPending,
    AfterEof,
}

impl FrameError {
    pub fn diagnostic_label(self) -> &'static str {
        match self {
            Self::Io => "transport I/O or capacity reservation failed",
            Self::InvalidUtf8 => "invalid UTF-8 sequence in protocol frame",
            Self::Nul => "embedded NUL byte in protocol frame",
            Self::Oversize => "protocol frame exceeded maximum byte limit",
            Self::PartialEof => "incomplete protocol frame before EOF",
            Self::UnexpectedDelimiter => "unexpected CR/LF delimiter in protocol frame",
            Self::ChunkCapacity => "inbound read chunk exceeded buffer limit",
            Self::InputPending => "unread frame bytes remained pending",
            Self::AfterEof => "inbound bytes arrived after stream EOF",
        }
    }
}

/// `push_chunk`, `drain_pending`, and `finish` each yield at most one frame
/// (or stop early when an oversized `ScannedEnvelope` is ready to be taken).
/// When `has_pending_input` is true, callers must drain until it becomes false
/// before pushing another chunk.
#[derive(Default)]
pub struct IncrementalFrameDecoder {
    spec: EnvelopeSpec,
    assembly: Vec<u8>,
    pending: Vec<u8>,
    pending_cursor: usize,
    pending_cr: bool,
    eof_seen: bool,
    /// Bytes skipped so far while looking for the end of a line that was given up.
    skipped: Option<usize>,
    discarding: Option<Box<Discarding>>,
    unadmittable: Option<Box<ScannedEnvelope>>,
    rejected_method: Option<Box<BoundedMethodTag>>,
}

impl IncrementalFrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_envelope_spec(spec: EnvelopeSpec) -> Self {
        Self {
            spec,
            ..Self::default()
        }
    }

    pub fn set_envelope_spec(&mut self, spec: EnvelopeSpec) {
        self.spec = spec;
    }

    pub fn take_rejected_method(&mut self) -> Option<BoundedMethodTag> {
        self.rejected_method.take().map(|tag| *tag)
    }

    pub fn take_unadmittable(&mut self) -> Option<ScannedEnvelope> {
        self.unadmittable.take().map(|envelope| *envelope)
    }

    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<Option<Frame>, FrameError> {
        if self.eof_seen {
            return Err(FrameError::AfterEof);
        }
        if self.has_pending_input() {
            return Err(FrameError::InputPending);
        }
        if chunk.len() > READ_CHUNK_BYTES {
            return Err(FrameError::ChunkCapacity);
        }
        self.pending.clear();
        self.pending_cursor = 0;
        reserve(&mut self.pending, chunk.len(), READ_CHUNK_BYTES)?;
        self.pending.extend_from_slice(chunk);
        self.drain_pending()
    }

    /// Reads exactly one bounded frame and keeps any further frames of the
    /// same chunk for the next call.
    pub(crate) fn read_frame(
        &mut self,
        input: &mut impl std::io::Read,
    ) -> Result<Option<Frame>, FrameError> {
        let mut chunk = [0_u8; READ_CHUNK_BYTES];
        loop {
            if let Some(frame) = self.drain_pending()? {
                return Ok(Some(frame));
            }
            let read = input.read(&mut chunk).map_err(|_| FrameError::Io)?;
            if read == 0 {
                return self.finish();
            }
            if let Some(frame) = self.push_chunk(&chunk[..read])? {
                return Ok(Some(frame));
            }
        }
    }

    pub fn drain_pending(&mut self) -> Result<Option<Frame>, FrameError> {
        while self.pending_cursor < self.pending.len() {
            let byte = self.pending[self.pending_cursor];
            self.pending_cursor += 1;
            let frame = self.accept_byte(byte)?;
            if frame.is_some() || self.unadmittable.is_some() {
                return Ok(frame);
            }
        }
        self.pending.clear();
        self.pending_cursor = 0;
        Ok(None)
    }

    pub fn finish(&mut self) -> Result<Option<Frame>, FrameError> {
        self.eof_seen = true;
        if let Some(frame) = self.drain_pending()? {
            return Ok(Some(frame));
        }
        if self.unadmittable.is_some() {
            return Ok(None);
        }
        if self.at_line_start() {
            return Ok(None);
        }
        self.reject(FrameError::PartialEof)
    }

    pub fn is_frame_aligned(&self) -> bool {
        !self.has_pending_input() && self.at_line_start() && self.unadmittable.is_none()
    }

    fn at_line_start(&self) -> bool {
        self.assembly.is_empty()
            && !self.pending_cr
            && self.discarding.is_none()
            && self.skipped.is_none()
    }

    pub fn has_pending_input(&self) -> bool {
        self.pending_cursor < self.pending.len()
    }

    /// Discards any remaining bytes of the current line up to and including the
    /// next `\n` while preserving all subsequent buffered lines in `pending`.
    /// Used by shared-host readers to resync after mid-line framing errors
    /// (`Nul`, `UnexpectedDelimiter`) without losing sibling frames in the same
    /// read chunk.
    pub fn discard_current_line(&mut self) {
        self.start_line(Some(0));
    }

    fn start_line(&mut self, skipped: Option<usize>) {
        self.assembly.clear();
        self.pending_cr = false;
        self.discarding = None;
        self.skipped = skipped;
    }

    #[cfg(test)]
    pub fn reset(&mut self) {
        *self = Self::with_envelope_spec(self.spec);
    }

    fn accept_byte(&mut self, byte: u8) -> Result<Option<Frame>, FrameError> {
        if byte == b'\0' {
            return self.reject(FrameError::Nul);
        }
        if byte == b'\n' {
            return self.end_line();
        }
        if let Some(skipped) = &mut self.skipped {
            *skipped += 1;
            if *skipped > UNTERMINATED_LINE_BYTES {
                return self.reject(FrameError::Oversize);
            }
            return Ok(None);
        }
        if self.pending_cr {
            return self.reject(FrameError::UnexpectedDelimiter);
        }
        if byte == b'\r' {
            self.pending_cr = true;
            return Ok(None);
        }
        if let Some(discarding) = &mut self.discarding {
            if discarding.scanner.bytes_seen() >= UNTERMINATED_LINE_BYTES as u64
                || discarding.scanner.feed(byte).is_err()
            {
                let method = discarding.method();
                return self.give_up_line(method);
            }
            return Ok(None);
        }
        if self.assembly.len() >= FRAME_LIMIT {
            let mut discarding = Discarding {
                scanner: EnvelopeScanner::new(self.spec),
                fallback_method: extract_wire_tag(&self.assembly),
            };
            let mut line = self.assembly.iter().chain(std::slice::from_ref(&byte));
            if !line.all(|&byte| discarding.scanner.feed(byte).is_ok()) {
                return self.give_up_line(discarding.method());
            }
            self.assembly.clear();
            self.discarding = Some(Box::new(discarding));
            return Ok(None);
        }
        if self.assembly.len() == self.assembly.capacity() {
            let room = (FRAME_LIMIT - self.assembly.len()).min(READ_CHUNK_BYTES);
            reserve(&mut self.assembly, room, FRAME_LIMIT)?;
        }
        self.assembly.push(byte);
        Ok(None)
    }

    fn end_line(&mut self) -> Result<Option<Frame>, FrameError> {
        self.pending_cr = false;
        if self.skipped.take().is_some() {
            return Ok(None);
        }
        if let Some(discarding) = self.discarding.take() {
            let envelope = discarding.scanner.finish(EnvelopeReason::Oversize);
            if envelope.kind == EnvelopeKind::Malformed {
                self.rejected_method = discarding.method().map(Box::new);
                return Err(FrameError::Oversize);
            }
            self.unadmittable = Some(Box::new(envelope));
            return Ok(None);
        }
        if std::str::from_utf8(&self.assembly).is_err() {
            return self.reject(FrameError::InvalidUtf8);
        }
        Ok(Some(Frame(std::mem::take(&mut self.assembly))))
    }

    fn give_up_line(
        &mut self,
        method: Option<BoundedMethodTag>,
    ) -> Result<Option<Frame>, FrameError> {
        self.rejected_method = method.map(Box::new);
        self.start_line(Some(0));
        Err(FrameError::Oversize)
    }

    fn reject(&mut self, error: FrameError) -> Result<Option<Frame>, FrameError> {
        let method = match &self.discarding {
            Some(discarding) => discarding.method(),
            None => extract_wire_tag(&self.assembly),
        };
        self.rejected_method = method.map(Box::new);
        self.start_line(None);
        Err(error)
    }

    #[cfg(test)]
    pub(super) fn capacities(&self) -> (usize, usize) {
        (self.assembly.capacity(), self.pending.capacity())
    }
}

#[cfg(any(test, feature = "test-support"))]
pub struct FrameReader<R> {
    input: R,
    read_buffer: [u8; READ_CHUNK_BYTES],
    decoder: IncrementalFrameDecoder,
}

#[cfg(any(test, feature = "test-support"))]
impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub fn new(input: R) -> Self {
        Self {
            input,
            read_buffer: [0; READ_CHUNK_BYTES],
            decoder: IncrementalFrameDecoder::new(),
        }
    }

    pub async fn read_frame(&mut self) -> Result<Option<Frame>, FrameError> {
        loop {
            if let Some(frame) = self.decoder.drain_pending()? {
                return Ok(Some(frame));
            }
            let read = self
                .input
                .read(&mut self.read_buffer)
                .await
                .map_err(|_| FrameError::Io)?;
            if read == 0 {
                return self.decoder.finish();
            }
            if let Some(frame) = self.decoder.push_chunk(&self.read_buffer[..read])? {
                return Ok(Some(frame));
            }
        }
    }
}

fn reserve(buffer: &mut Vec<u8>, room: usize, limit: usize) -> Result<(), FrameError> {
    buffer.try_reserve_exact(room).map_err(|_| FrameError::Io)?;
    if buffer.capacity() > limit {
        *buffer = Vec::new();
        return Err(FrameError::Io);
    }
    Ok(())
}

#[cfg(test)]
#[path = "framer_tests.rs"]
mod tests;
