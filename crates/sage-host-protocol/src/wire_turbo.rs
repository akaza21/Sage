//! Unified binary stream framing (`0x01`/`0x02`) and bounded raw-DEFLATE JSON framing
//! (`0x03`/`0x04`/`0x05`) for remote-host transports (`perf/remote-wire-turbo`).

use crate::codec::{
    AssemblerMode, CodecError, FramePartAssembler, WireFrameBytes, decode_frame_bytes,
    validate_frame_len,
};
use crate::frame::{MAX_RPC_FRAME_BYTES, MAX_UPLOAD_FRAME_BYTES, WireFrame};
use crate::rpc::{ArtifactOpResponse, HostRequest, HostResponse, WorkspaceOpResponse};

pub use crate::wire_turbo_deflate::{
    BIN_TAG_DEFLATE_JSON, BIN_TAG_DEFLATE_PART_FIN, BIN_TAG_DEFLATE_PART_MID,
    DEFLATE_LEN_HEADER_BYTES, DEFLATE_MIN_BYTES, DEFLATE_SINGLE_HEADER_BYTES, DeflatePartSlice,
    DeflateWireParts, DeflatedWireFrame, WireCodecConfig, decode_deflated_json_frame,
    inflate_json_bytes, try_compress_json_for_wire, try_compress_json_with_part_limit,
};

/// Leading tag for raw binary `WireFrame::TerminalData` envelopes.
pub const BIN_TAG_TERMINAL_DATA: u8 = 0x01;
/// Leading tag for raw binary `WireFrame::TunnelData` envelopes.
pub const BIN_TAG_TUNNEL_DATA: u8 = 0x02;

/// Binary stream envelope header length: `[tag: u8][id: u64 BE][stream_seq: u64 BE]`.
pub const BINARY_STREAM_HEADER_BYTES: usize = 17;
/// Maximum raw chunk payload admitted in a binary `TerminalData` or `TunnelData` frame.
pub const MAX_BINARY_STREAM_CHUNK_BYTES: usize = MAX_RPC_FRAME_BYTES - BINARY_STREAM_HEADER_BYTES;

pub const fn is_binary_stream_tag(tag: u8) -> bool {
    matches!(tag, BIN_TAG_TERMINAL_DATA | BIN_TAG_TUNNEL_DATA)
}

pub const fn is_deflate_tag(tag: u8) -> bool {
    matches!(
        tag,
        BIN_TAG_DEFLATE_JSON | BIN_TAG_DEFLATE_PART_MID | BIN_TAG_DEFLATE_PART_FIN
    )
}

pub const fn is_turbo_tag(tag: u8) -> bool {
    is_binary_stream_tag(tag) || is_deflate_tag(tag)
}

fn is_incompressible_mime(mime: &str) -> bool {
    let essence = mime.split(';').next().unwrap_or(mime).trim();
    essence.eq_ignore_ascii_case("image/png")
        || essence.eq_ignore_ascii_case("image/jpeg")
        || essence.eq_ignore_ascii_case("image/webp")
        || essence.eq_ignore_ascii_case("image/gif")
        || essence.eq_ignore_ascii_case("application/zip")
        || essence.eq_ignore_ascii_case("application/pdf")
        || essence
            .get(..6)
            .is_some_and(|p| p.eq_ignore_ascii_case("video/") || p.eq_ignore_ascii_case("audio/"))
}

/// Returns `false` for handshake, binary-stream, or already-compressed media frames so callers
/// bypass DEFLATE allocation completely.
pub fn is_compressible_frame(frame: &WireFrame) -> bool {
    if matches!(
        frame,
        WireFrame::Hello { .. }
            | WireFrame::HelloAck { .. }
            | WireFrame::TerminalData { .. }
            | WireFrame::TunnelData { .. }
            | WireFrame::RpcRequest {
                payload: HostRequest::StagePromptAttachment { .. },
                ..
            }
            | WireFrame::RpcResponse {
                result: Ok(HostResponse::WorkspaceOp(
                    WorkspaceOpResponse::PreviewChunk { is_text: false, .. }
                )),
                ..
            }
    ) {
        return false;
    }
    if let WireFrame::RpcResponse {
        result: Ok(HostResponse::ArtifactOp(ArtifactOpResponse::BlobChunk { mime, .. })),
        ..
    } = frame
    {
        return !is_incompressible_mime(mime);
    }
    true
}

/// Extracts `(tag, id, stream_seq, chunk)` when `frame` is `TerminalData` or `TunnelData`.
pub fn as_binary_stream_frame(frame: &WireFrame) -> Option<(u8, u64, u64, &[u8])> {
    match frame {
        WireFrame::TerminalData {
            handle,
            stream_seq,
            chunk,
        } => Some((
            BIN_TAG_TERMINAL_DATA,
            *handle,
            *stream_seq,
            chunk.as_slice(),
        )),
        WireFrame::TunnelData {
            tunnel_id,
            stream_seq,
            chunk,
        } => Some((
            BIN_TAG_TUNNEL_DATA,
            *tunnel_id,
            *stream_seq,
            chunk.as_slice(),
        )),
        _ => None,
    }
}

/// Builds a stack-allocated 21-byte header `[wire_len: u32 BE][tag: u8][id: u64 BE][seq: u64 BE]`
/// for zero-copy vectored writes on SSH and local IPC transports.
pub fn binary_stream_length_prefixed_header(
    tag: u8,
    id: u64,
    stream_seq: u64,
    chunk_len: usize,
) -> Result<[u8; 21], CodecError> {
    if !is_binary_stream_tag(tag) {
        return Err(CodecError::InvalidFramePart);
    }
    if chunk_len > MAX_BINARY_STREAM_CHUNK_BYTES {
        return Err(CodecError::FrameTooLarge {
            len: BINARY_STREAM_HEADER_BYTES.saturating_add(chunk_len),
            max_bytes: MAX_RPC_FRAME_BYTES,
        });
    }
    let wire_len = u32::try_from(BINARY_STREAM_HEADER_BYTES + chunk_len).map_err(|_| {
        CodecError::FrameTooLarge {
            len: BINARY_STREAM_HEADER_BYTES.saturating_add(chunk_len),
            max_bytes: MAX_RPC_FRAME_BYTES,
        }
    })?;
    let mut hdr = [0u8; 21];
    hdr[0..4].copy_from_slice(&wire_len.to_be_bytes());
    hdr[4] = tag;
    hdr[5..13].copy_from_slice(&id.to_be_bytes());
    hdr[13..21].copy_from_slice(&stream_seq.to_be_bytes());
    Ok(hdr)
}

/// Encodes a binary `TerminalData` (`0x01`) or `TunnelData` (`0x02`) envelope without base64/JSON.
pub fn encode_binary_stream_frame(
    tag: u8,
    id: u64,
    stream_seq: u64,
    chunk: &[u8],
) -> Result<Vec<u8>, CodecError> {
    let hdr = binary_stream_length_prefixed_header(tag, id, stream_seq, chunk.len())?;
    let mut out = Vec::with_capacity(BINARY_STREAM_HEADER_BYTES + chunk.len());
    out.extend_from_slice(&hdr[4..21]);
    out.extend_from_slice(chunk);
    Ok(out)
}

pub fn encode_binary_terminal_data(
    handle: u64,
    stream_seq: u64,
    chunk: &[u8],
) -> Result<Vec<u8>, CodecError> {
    encode_binary_stream_frame(BIN_TAG_TERMINAL_DATA, handle, stream_seq, chunk)
}

pub fn encode_binary_tunnel_data(
    tunnel_id: u64,
    stream_seq: u64,
    chunk: &[u8],
) -> Result<Vec<u8>, CodecError> {
    encode_binary_stream_frame(BIN_TAG_TUNNEL_DATA, tunnel_id, stream_seq, chunk)
}

/// Decodes a binary `0x01` (`TerminalData`) or `0x02` (`TunnelData`) envelope into a `WireFrame`.
pub fn decode_binary_stream_frame(bytes: &[u8]) -> Result<WireFrame, CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::EmptyFrame);
    }
    if bytes.len() > MAX_RPC_FRAME_BYTES {
        return Err(CodecError::FrameTooLarge {
            len: bytes.len(),
            max_bytes: MAX_RPC_FRAME_BYTES,
        });
    }
    if bytes.len() < BINARY_STREAM_HEADER_BYTES {
        return Err(CodecError::InvalidFramePart);
    }
    let id = u64::from_be_bytes([
        bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8],
    ]);
    let stream_seq = u64::from_be_bytes([
        bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15], bytes[16],
    ]);
    let chunk = bytes[BINARY_STREAM_HEADER_BYTES..].to_vec();
    match bytes[0] {
        BIN_TAG_TERMINAL_DATA => Ok(WireFrame::TerminalData {
            handle: id,
            stream_seq,
            chunk,
        }),
        BIN_TAG_TUNNEL_DATA => Ok(WireFrame::TunnelData {
            tunnel_id: id,
            stream_seq,
            chunk,
        }),
        _ => Err(CodecError::InvalidFramePart),
    }
}

/// Decodes a WebSocket `Message::Text` part (plain or `0x1e` multipart JSON).
pub fn push_ws_text_frame(
    assembler: &mut FramePartAssembler,
    text: &str,
) -> Result<Option<(WireFrame, WireFrameBytes)>, CodecError> {
    let bytes = text.as_bytes();
    if bytes.first().is_some_and(|&b| is_turbo_tag(b)) {
        assembler.reset();
        return Err(CodecError::InvalidFramePart);
    }
    let Some((completed, stats)) = assembler.push_part_measured(bytes, 0)? else {
        return Ok(None);
    };
    let frame = decode_completed_json(assembler, &completed)?;
    Ok(Some((frame, stats)))
}

/// Decodes a WebSocket `Message::Binary` part (`0x01`/`0x02` binary stream or `0x03`..=`0x05`
/// deflated JSON) enforcing negotiated `cfg` capabilities fail-closed.
pub fn push_ws_binary_frame(
    assembler: &mut FramePartAssembler,
    bytes: &[u8],
    cfg: WireCodecConfig,
) -> Result<Option<(WireFrame, WireFrameBytes)>, CodecError> {
    push_turbo_packet(assembler, bytes, 0, cfg)
}

/// Decodes one length-prefixed stream packet (SSH/IPC, `framing_overhead = 4`) supporting
/// binary stream frames, plain/multipart JSON, and (when enabled) deflated JSON.
pub fn push_stream_packet(
    assembler: &mut FramePartAssembler,
    payload: &[u8],
    framing_overhead: u64,
    cfg: WireCodecConfig,
) -> Result<Option<(WireFrame, WireFrameBytes)>, CodecError> {
    if payload.is_empty() {
        assembler.reset();
        return Err(CodecError::EmptyFrame);
    }
    if is_turbo_tag(payload[0]) {
        return push_turbo_packet(assembler, payload, framing_overhead, cfg);
    }
    let Some((completed, stats)) = assembler.push_part_measured(payload, framing_overhead)? else {
        return Ok(None);
    };
    let frame = decode_completed_json(assembler, &completed)?;
    Ok(Some((frame, stats)))
}

fn decode_completed_json(
    assembler: &mut FramePartAssembler,
    completed: &[u8],
) -> Result<WireFrame, CodecError> {
    let cap = assembler.max_bytes.min(MAX_UPLOAD_FRAME_BYTES);
    let frame = match decode_frame_bytes(completed, cap) {
        Ok(frame) => frame,
        Err(err) => {
            assembler.reset();
            return Err(err);
        }
    };
    if let Err(err) = validate_frame_len(
        u32::try_from(completed.len()).unwrap_or(u32::MAX),
        frame.max_frame_bytes(),
    ) {
        assembler.reset();
        return Err(err);
    }
    Ok(frame)
}

fn push_turbo_packet(
    assembler: &mut FramePartAssembler,
    bytes: &[u8],
    framing_overhead: u64,
    cfg: WireCodecConfig,
) -> Result<Option<(WireFrame, WireFrameBytes)>, CodecError> {
    assembler.received_bytes = assembler.received_bytes.saturating_add(bytes.len() as u64);
    if bytes.is_empty() {
        assembler.reset();
        return Err(CodecError::EmptyFrame);
    }
    let cap = assembler.max_bytes.min(MAX_UPLOAD_FRAME_BYTES);
    match bytes[0] {
        BIN_TAG_TERMINAL_DATA | BIN_TAG_TUNNEL_DATA => {
            decode_binary_stream_packet(assembler, bytes, framing_overhead, cfg)
        }
        BIN_TAG_DEFLATE_JSON => crate::wire_turbo_deflate::decode_deflate_single(
            assembler,
            bytes,
            framing_overhead,
            cfg,
            cap,
        ),
        BIN_TAG_DEFLATE_PART_MID => crate::wire_turbo_deflate::push_deflate_mid(
            assembler,
            bytes,
            framing_overhead,
            cfg,
            cap,
        ),
        BIN_TAG_DEFLATE_PART_FIN => crate::wire_turbo_deflate::push_deflate_fin(
            assembler,
            bytes,
            framing_overhead,
            cfg,
            cap,
        ),
        _ => {
            assembler.reset();
            Err(CodecError::InvalidFramePart)
        }
    }
}

fn decode_binary_stream_packet(
    assembler: &mut FramePartAssembler,
    bytes: &[u8],
    framing_overhead: u64,
    cfg: WireCodecConfig,
) -> Result<Option<(WireFrame, WireFrameBytes)>, CodecError> {
    if !cfg.allow_binary_streams || assembler.mode != AssemblerMode::Idle {
        assembler.reset();
        return Err(CodecError::InvalidFramePart);
    }
    let binary_cap = assembler.max_bytes.min(MAX_RPC_FRAME_BYTES);
    if bytes.len() > binary_cap {
        assembler.reset();
        return Err(CodecError::FrameTooLarge {
            len: bytes.len(),
            max_bytes: binary_cap,
        });
    }
    let frame = match decode_binary_stream_frame(bytes) {
        Ok(frame) => frame,
        Err(err) => {
            assembler.reset();
            return Err(err);
        }
    };
    let chunk_len = bytes.len().saturating_sub(BINARY_STREAM_HEADER_BYTES) as u64;
    let stats = WireFrameBytes {
        logical: chunk_len,
        framed: framing_overhead.saturating_add(bytes.len() as u64),
        parts: 1,
    };
    assembler.received_stats += stats;
    Ok(Some((frame, stats)))
}
