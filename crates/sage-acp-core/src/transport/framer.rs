#[cfg(any(test, feature = "test-support"))]
use tokio::io::{AsyncRead, AsyncReadExt};

use sage_core::limits::{LIMITS, UNTERMINATED_LINE_BYTES};

use super::envelope::{
    EnvelopeKind, EnvelopeReason, EnvelopeScanner, EnvelopeSpec, ScannedEnvelope,
};

const READ_CHUNK_BYTES: usize = 8 * 1024;

struct Discarding {
    scanner: EnvelopeScanner,
    fallback_method: Option<super::BoundedMethodTag>,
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
    resync_newline: bool,
    resync_bytes: usize,
    discarding: Option<Box<Discarding>>,
    unadmittable: Option<Box<ScannedEnvelope>>,
    rejected_method: Option<Box<super::BoundedMethodTag>>,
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

    pub fn take_rejected_method(&mut self) -> Option<super::BoundedMethodTag> {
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
        if self.pending.capacity() < chunk.len() {
            self.pending
                .try_reserve_exact(chunk.len())
                .map_err(|_| FrameError::Io)?;
            if self.pending.capacity() > READ_CHUNK_BYTES {
                self.pending = Vec::new();
                return Err(FrameError::Io);
            }
        }
        self.pending.extend_from_slice(chunk);
        self.drain_pending()
    }

    /// Reads exactly one bounded frame and keeps any further frames of the
    /// same chunk for the next call.
    pub(crate) fn read_frame(
        &mut self,
        input: &mut impl std::io::Read,
    ) -> Result<Option<Frame>, FrameError> {
        let mut chunk = [0_u8; 8 * 1024];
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
            match self.accept_byte(byte) {
                Ok(Some(frame)) => return Ok(Some(frame)),
                Ok(None) if self.unadmittable.is_some() => return Ok(None),
                Ok(None) => {}
                Err(error) => return Err(error),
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
        if self.assembly.is_empty()
            && !self.pending_cr
            && self.discarding.is_none()
            && !self.resync_newline
        {
            Ok(None)
        } else {
            self.reset_frame();
            Err(FrameError::PartialEof)
        }
    }

    pub fn is_frame_aligned(&self) -> bool {
        !self.has_pending_input()
            && self.assembly.is_empty()
            && !self.pending_cr
            && self.discarding.is_none()
            && !self.resync_newline
            && self.unadmittable.is_none()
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
        self.assembly.clear();
        self.pending_cr = false;
        self.discarding = None;
        self.resync_newline = true;
        self.resync_bytes = 0;
    }

    #[cfg(test)]
    pub fn reset(&mut self) {
        self.assembly.clear();
        self.pending.clear();
        self.pending_cursor = 0;
        self.pending_cr = false;
        self.eof_seen = false;
        self.resync_newline = false;
        self.resync_bytes = 0;
        self.discarding = None;
        self.unadmittable = None;
    }

    fn accept_byte(&mut self, byte: u8) -> Result<Option<Frame>, FrameError> {
        if byte == b'\0' {
            self.reset_frame();
            return Err(FrameError::Nul);
        }
        if byte == b'\n' {
            self.pending_cr = false;
            if self.resync_newline {
                self.resync_newline = false;
                self.resync_bytes = 0;
                return Ok(None);
            }
            if let Some(discarding) = self.discarding.take() {
                let envelope = discarding.scanner.finish(EnvelopeReason::Oversize);
                if envelope.kind == EnvelopeKind::Malformed {
                    self.record_rejected_method(envelope.method.or(discarding.fallback_method));
                    return Err(FrameError::Oversize);
                }
                self.unadmittable = Some(Box::new(envelope));
                return Ok(None);
            }
            if std::str::from_utf8(&self.assembly).is_err() {
                self.reset_frame();
                return Err(FrameError::InvalidUtf8);
            }
            return Ok(Some(Frame(std::mem::take(&mut self.assembly))));
        }
        if self.resync_newline {
            self.resync_bytes = self.resync_bytes.saturating_add(1);
            if self.resync_bytes > UNTERMINATED_LINE_BYTES {
                self.reset_frame();
                return Err(FrameError::Oversize);
            }
            return Ok(None);
        }
        if self.pending_cr {
            self.reset_frame();
            return Err(FrameError::UnexpectedDelimiter);
        }
        if byte == b'\r' {
            self.pending_cr = true;
            return Ok(None);
        }
        if let Some(discarding) = &mut self.discarding {
            if discarding.scanner.bytes_seen() >= UNTERMINATED_LINE_BYTES as u64
                || discarding.scanner.feed(byte).is_err()
            {
                let method = discarding
                    .scanner
                    .method_tag()
                    .or(discarding.fallback_method);
                self.enter_resync(method);
                return Err(FrameError::Oversize);
            }
            return Ok(None);
        }
        let maximum = frame_limit();
        if self.assembly.len() >= maximum {
            let fallback_method = super::extract_wire_tag(&self.assembly);
            let mut scanner = EnvelopeScanner::new(self.spec);
            for &existing in &self.assembly {
                if scanner.feed(existing).is_err() {
                    let method = scanner.method_tag().or(fallback_method);
                    self.enter_resync(method);
                    return Err(FrameError::Oversize);
                }
            }
            if scanner.feed(byte).is_err() {
                let method = scanner.method_tag().or(fallback_method);
                self.enter_resync(method);
                return Err(FrameError::Oversize);
            }
            self.assembly.clear();
            self.discarding = Some(Box::new(Discarding {
                scanner,
                fallback_method,
            }));
            return Ok(None);
        }
        self.reserve_for_next(maximum)?;
        self.assembly.push(byte);
        Ok(None)
    }

    fn enter_resync(&mut self, method: Option<super::BoundedMethodTag>) {
        self.record_rejected_method(method);
        self.assembly.clear();
        self.pending_cr = false;
        self.discarding = None;
        self.resync_newline = true;
        self.resync_bytes = 0;
    }

    fn reserve_for_next(&mut self, maximum: usize) -> Result<(), FrameError> {
        if self.assembly.len() < self.assembly.capacity() {
            return Ok(());
        }
        let remaining = maximum.saturating_sub(self.assembly.capacity());
        if remaining == 0 {
            self.record_rejected_method(super::extract_wire_tag(&self.assembly));
            return Err(FrameError::Oversize);
        }
        self.assembly
            .try_reserve_exact(remaining.min(READ_CHUNK_BYTES))
            .map_err(|_| FrameError::Io)?;
        if self.assembly.capacity() > maximum {
            self.assembly = Vec::new();
            return Err(FrameError::Io);
        }
        Ok(())
    }

    fn record_rejected_method(&mut self, method: Option<super::BoundedMethodTag>) {
        self.rejected_method = method.map(Box::new);
    }

    fn reset_frame(&mut self) {
        let method = self
            .discarding
            .as_ref()
            .and_then(|discarding| {
                discarding
                    .scanner
                    .method_tag()
                    .or(discarding.fallback_method)
            })
            .or_else(|| super::extract_wire_tag(&self.assembly));
        self.record_rejected_method(method);
        self.assembly.clear();
        self.pending_cr = false;
        self.resync_newline = false;
        self.resync_bytes = 0;
        self.discarding = None;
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

    #[cfg(test)]
    pub(super) fn assembly_capacity(&self) -> usize {
        self.decoder.capacities().0
    }
}

pub(super) fn frame_limit() -> usize {
    usize::try_from(LIMITS.wire.frame_bytes).expect("wire frame limit fits usize")
}

#[cfg(test)]
#[path = "framer_tests.rs"]
mod tests;
