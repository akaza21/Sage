//! Bounded raw-DEFLATE JSON framing (`0x03`/`0x04`/`0x05`) with zip-bomb and
//! trailing-byte defenses (`perf/remote-wire-turbo`).

use std::io::{Read, Write};
use std::iter::FusedIterator;

use flate2::Compression;
use flate2::bufread::DeflateDecoder;
use flate2::write::DeflateEncoder;

use crate::codec::{
    AssemblerMode, CodecError, FramePartAssembler, WireFrameBytes, decode_frame_bytes,
    validate_frame_len,
};
use crate::frame::{
    ClientCapabilities, HostCapabilities, MAX_UPLOAD_FRAME_BYTES, SOCKET_FRAME_PART_BYTES,
    WireFrame,
};

/// Leading tag for single-part raw-DEFLATE JSON envelopes.
pub const BIN_TAG_DEFLATE_JSON: u8 = 0x03;
/// Leading tag for non-final multipart raw-DEFLATE JSON parts (`48 KiB` framing).
pub const BIN_TAG_DEFLATE_PART_MID: u8 = 0x04;
/// Leading tag for final multipart raw-DEFLATE JSON part (`48 KiB` framing).
pub const BIN_TAG_DEFLATE_PART_FIN: u8 = 0x05;

/// Single-part deflated frame header: `[0x03][uncompressed_len: u32 BE]`.
pub const DEFLATE_SINGLE_HEADER_BYTES: usize = 5;
/// Uncompressed length prefix inside a deflated payload: `[uncompressed_len: u32 BE]`.
pub const DEFLATE_LEN_HEADER_BYTES: usize = 4;
/// Minimum JSON payload byte length before attempting raw DEFLATE compression.
pub const DEFLATE_MIN_BYTES: usize = 512;

/// Cap on initial inflate output reservation so spoofed length headers never trigger OOM.
const INFLATE_INITIAL_CAPACITY_CAP: usize = 64 * 1024;
const INFLATE_READ_CHUNK_BYTES: usize = 8 * 1024;

/// Post-handshake negotiated framing configuration for a remote transport session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WireCodecConfig {
    pub allow_48k_parts: bool,
    pub allow_deflate: bool,
    pub allow_binary_streams: bool,
}

impl WireCodecConfig {
    /// Handshake framing config for `Hello` / `HelloAck` (always plain uncompressed JSON).
    pub const fn handshake(allow_48k_parts: bool) -> Self {
        Self {
            allow_48k_parts,
            allow_deflate: false,
            allow_binary_streams: false,
        }
    }

    /// Computes symmetric post-handshake codec settings from `Hello` & `HelloAck` capabilities.
    ///
    /// `allow_deflate` activates strictly on WSS (`is_wss == true`); SSH already compresses its
    /// stream and local IPC is loopback.
    pub const fn negotiate(
        client: ClientCapabilities,
        host: HostCapabilities,
        is_wss: bool,
    ) -> Self {
        Self {
            allow_48k_parts: client.frame_parts_48k && host.frame_parts_48k,
            allow_deflate: is_wss && client.frame_compression && host.frame_compression,
            allow_binary_streams: client.binary_stream_frames && host.binary_stream_frames,
        }
    }
}

/// Compressed JSON wire payload ready to send as single-part (`0x03`) or 48 KiB multipart (`0x04`/`0x05`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeflatedWireFrame {
    /// Complete `[0x03][uncompressed_len: u32 BE][raw_deflate..]` binary frame.
    Single(Vec<u8>),
    /// Buffer `[0x03][uncompressed_len: u32 BE][raw_deflate..]` whose `&raw[1..]` splits into
    /// `0x04` (`MID`) / `0x05` (`FIN`) parts of at most `part_bytes`.
    Multipart { raw: Vec<u8>, part_bytes: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeflatePartSlice<'a> {
    pub prefix: Option<u8>,
    pub payload: &'a [u8],
}

impl<'a> DeflatePartSlice<'a> {
    pub const fn wire_len(&self) -> usize {
        let prefix_len = match self.prefix {
            Some(_) => 1,
            None => 0,
        };
        prefix_len + self.payload.len()
    }
}

pub struct DeflateWireParts<'a> {
    body: &'a [u8],
    part_bytes: usize,
    offset: usize,
    single_part: bool,
    done: bool,
}

impl<'a> Iterator for DeflateWireParts<'a> {
    type Item = DeflatePartSlice<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        if self.single_part {
            self.done = true;
            return Some(DeflatePartSlice {
                prefix: None,
                payload: self.body,
            });
        }
        let max_chunk = self.part_bytes - 1;
        let end = self.offset.saturating_add(max_chunk).min(self.body.len());
        let is_final = end == self.body.len();
        let payload = &self.body[self.offset..end];
        self.offset = end;
        if is_final {
            self.done = true;
        }
        let tag = if is_final {
            BIN_TAG_DEFLATE_PART_FIN
        } else {
            BIN_TAG_DEFLATE_PART_MID
        };
        Some(DeflatePartSlice {
            prefix: Some(tag),
            payload,
        })
    }
}

impl FusedIterator for DeflateWireParts<'_> {}

impl DeflatedWireFrame {
    pub fn iter_parts(&self) -> DeflateWireParts<'_> {
        match self {
            Self::Single(raw) => DeflateWireParts {
                body: raw.as_slice(),
                part_bytes: raw.len(),
                offset: 0,
                single_part: true,
                done: false,
            },
            Self::Multipart { raw, part_bytes } => DeflateWireParts {
                body: &raw[1..],
                part_bytes: *part_bytes,
                offset: 0,
                single_part: false,
                done: false,
            },
        }
    }

    pub fn measure_wire_bytes(&self, logical_len: usize, per_part_overhead: u64) -> WireFrameBytes {
        let mut stats = WireFrameBytes {
            logical: logical_len as u64,
            framed: 0,
            parts: 0,
        };
        for part in self.iter_parts() {
            stats.framed = stats
                .framed
                .saturating_add(per_part_overhead.saturating_add(part.wire_len() as u64));
            stats.parts = stats.parts.saturating_add(1);
        }
        stats
    }
}

/// Attempts raw DEFLATE (`Compression::fast`) for an encoded JSON wire frame using
/// `SOCKET_FRAME_PART_BYTES`. Returns `Ok(None)` when compression is disabled, skipped,
/// below `DEFLATE_MIN_BYTES`, or does not strictly shrink wire bytes.
pub fn try_compress_json_for_wire(
    json: &str,
    compressible: bool,
    cfg: WireCodecConfig,
) -> Result<Option<DeflatedWireFrame>, CodecError> {
    try_compress_json_with_part_limit(json, compressible, cfg, SOCKET_FRAME_PART_BYTES)
}

/// Same as `try_compress_json_for_wire` with an explicit multipart byte limit (`>= 8`).
pub fn try_compress_json_with_part_limit(
    json: &str,
    compressible: bool,
    cfg: WireCodecConfig,
    part_bytes: usize,
) -> Result<Option<DeflatedWireFrame>, CodecError> {
    if !cfg.allow_deflate || !compressible || json.len() < DEFLATE_MIN_BYTES {
        return Ok(None);
    }
    if part_bytes < 8 {
        return Err(CodecError::InvalidFramePart);
    }
    if json.len() > MAX_UPLOAD_FRAME_BYTES {
        return Err(CodecError::FrameTooLarge {
            len: json.len(),
            max_bytes: MAX_UPLOAD_FRAME_BYTES,
        });
    }
    let uncompressed_len = u32::try_from(json.len()).map_err(|_| CodecError::FrameTooLarge {
        len: json.len(),
        max_bytes: MAX_UPLOAD_FRAME_BYTES,
    })?;
    let mut raw = Vec::with_capacity(DEFLATE_SINGLE_HEADER_BYTES + (json.len() / 2).min(64 * 1024));
    raw.push(BIN_TAG_DEFLATE_JSON);
    raw.extend_from_slice(&uncompressed_len.to_be_bytes());
    let mut encoder = DeflateEncoder::new(raw, Compression::fast());
    encoder
        .write_all(json.as_bytes())
        .map_err(|_| CodecError::InvalidCompressedFrame)?;
    let raw = encoder
        .finish()
        .map_err(|_| CodecError::InvalidCompressedFrame)?;
    if cfg.allow_48k_parts && raw.len() > part_bytes {
        let body_len = raw.len() - 1;
        let parts = body_len.div_ceil(part_bytes - 1);
        let total_framed = body_len.saturating_add(parts);
        if body_len > MAX_UPLOAD_FRAME_BYTES || total_framed >= json.len() {
            return Ok(None);
        }
        Ok(Some(DeflatedWireFrame::Multipart { raw, part_bytes }))
    } else if raw.len() < json.len() {
        Ok(Some(DeflatedWireFrame::Single(raw)))
    } else {
        Ok(None)
    }
}

/// Inflates `[uncompressed_len: u32 BE][raw_deflate..]` with zip-bomb and trailing-byte guards.
pub fn inflate_json_bytes(payload: &[u8], max_bytes: usize) -> Result<Vec<u8>, CodecError> {
    let limit_cap = max_bytes.min(MAX_UPLOAD_FRAME_BYTES);
    if payload.len() > limit_cap {
        return Err(CodecError::FrameTooLarge {
            len: payload.len(),
            max_bytes: limit_cap,
        });
    }
    if payload.len() < DEFLATE_LEN_HEADER_BYTES {
        return Err(CodecError::InvalidCompressedFrame);
    }
    let declared = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
    let expected_len = validate_frame_len(declared, limit_cap)?;
    let deflate_body = &payload[DEFLATE_LEN_HEADER_BYTES..];
    if deflate_body.is_empty() {
        return Err(CodecError::InvalidCompressedFrame);
    }
    let mut decoder = DeflateDecoder::new(deflate_body);
    let mut out = Vec::with_capacity(expected_len.min(INFLATE_INITIAL_CAPACITY_CAP));
    let mut scratch = [0u8; INFLATE_READ_CHUNK_BYTES];
    loop {
        let n = decoder
            .read(&mut scratch)
            .map_err(|_| CodecError::InvalidCompressedFrame)?;
        if n == 0 {
            break;
        }
        let next_len = out.len().saturating_add(n);
        if next_len > expected_len {
            return Err(CodecError::FrameTooLarge {
                len: next_len,
                max_bytes: expected_len,
            });
        }
        out.extend_from_slice(&scratch[..n]);
    }
    if out.len() != expected_len {
        return Err(CodecError::InvalidCompressedFrame);
    }
    let consumed = decoder.total_in();
    let remaining = decoder.into_inner();
    if consumed != deflate_body.len() as u64 || !remaining.is_empty() {
        return Err(CodecError::InvalidCompressedFrame);
    }
    Ok(out)
}

/// Inflates and validates a deflated JSON payload against structural & per-frame-kind byte caps.
pub fn decode_deflated_json_frame(
    payload: &[u8],
    max_bytes: usize,
) -> Result<(WireFrame, usize), CodecError> {
    let raw = inflate_json_bytes(payload, max_bytes)?;
    let uncompressed_len = raw.len();
    let frame = decode_frame_bytes(&raw, max_bytes.min(MAX_UPLOAD_FRAME_BYTES))?;
    validate_frame_len(
        u32::try_from(uncompressed_len).unwrap_or(u32::MAX),
        frame.max_frame_bytes(),
    )?;
    Ok((frame, uncompressed_len))
}

pub(crate) fn decode_deflate_single(
    assembler: &mut FramePartAssembler,
    bytes: &[u8],
    framing_overhead: u64,
    cfg: WireCodecConfig,
    cap: usize,
) -> Result<Option<(WireFrame, WireFrameBytes)>, CodecError> {
    if !cfg.allow_deflate || assembler.mode != AssemblerMode::Idle {
        assembler.reset();
        return Err(CodecError::InvalidFramePart);
    }
    if bytes.len() > cap {
        assembler.reset();
        return Err(CodecError::FrameTooLarge {
            len: bytes.len(),
            max_bytes: cap,
        });
    }
    let (frame, uncompressed_len) = match decode_deflated_json_frame(&bytes[1..], cap) {
        Ok(decoded) => decoded,
        Err(err) => {
            assembler.reset();
            return Err(err);
        }
    };
    let stats = WireFrameBytes {
        logical: uncompressed_len as u64,
        framed: framing_overhead.saturating_add(bytes.len() as u64),
        parts: 1,
    };
    assembler.received_stats += stats;
    Ok(Some((frame, stats)))
}

pub(crate) fn push_deflate_mid(
    assembler: &mut FramePartAssembler,
    bytes: &[u8],
    framing_overhead: u64,
    cfg: WireCodecConfig,
    cap: usize,
) -> Result<Option<(WireFrame, WireFrameBytes)>, CodecError> {
    if !cfg.allow_deflate || assembler.mode == AssemblerMode::Json || bytes.len() < 2 {
        assembler.reset();
        return Err(CodecError::InvalidFramePart);
    }
    let payload = &bytes[1..];
    let next_len = assembler.buffer.len().saturating_add(payload.len());
    if next_len > cap {
        assembler.reset();
        return Err(CodecError::FrameTooLarge {
            len: next_len,
            max_bytes: cap,
        });
    }
    assembler.mode = AssemblerMode::Deflate;
    assembler.buffer.extend_from_slice(payload);
    assembler.current_framed = assembler
        .current_framed
        .saturating_add(framing_overhead.saturating_add(bytes.len() as u64));
    assembler.current_parts = assembler.current_parts.saturating_add(1);
    Ok(None)
}

pub(crate) fn push_deflate_fin(
    assembler: &mut FramePartAssembler,
    bytes: &[u8],
    framing_overhead: u64,
    cfg: WireCodecConfig,
    cap: usize,
) -> Result<Option<(WireFrame, WireFrameBytes)>, CodecError> {
    if !cfg.allow_deflate || assembler.mode != AssemblerMode::Deflate || bytes.len() < 2 {
        assembler.reset();
        return Err(CodecError::InvalidFramePart);
    }
    let payload = &bytes[1..];
    let next_len = assembler.buffer.len().saturating_add(payload.len());
    if next_len > cap {
        assembler.reset();
        return Err(CodecError::FrameTooLarge {
            len: next_len,
            max_bytes: cap,
        });
    }
    assembler.buffer.extend_from_slice(payload);
    let framed = assembler
        .current_framed
        .saturating_add(framing_overhead.saturating_add(bytes.len() as u64));
    let parts = assembler.current_parts.saturating_add(1);
    let completed = std::mem::take(&mut assembler.buffer);
    assembler.mode = AssemblerMode::Idle;
    assembler.current_framed = 0;
    assembler.current_parts = 0;
    let (frame, uncompressed_len) = decode_deflated_json_frame(&completed, cap)?;
    let stats = WireFrameBytes {
        logical: uncompressed_len as u64,
        framed,
        parts,
    };
    assembler.received_stats += stats;
    Ok(Some((frame, stats)))
}
