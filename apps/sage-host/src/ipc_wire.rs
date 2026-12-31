//! Length-prefixed `WireFrame` framing with zero-copy 48 KiB multipart streaming (`#1412`, `#1384`).

use std::io::IoSlice;

use sage_host_protocol::codec::{
    CodecError, FramePartAssembler, FramePartSlice, WireFrameBytes, decode_frame_bytes,
    decode_length_prefixed_header, encode_frame, iter_socket_frame_parts, validate_frame_len,
};
use sage_host_protocol::frame::{MAX_UPLOAD_FRAME_BYTES, SOCKET_FRAME_PART_BYTES, WireFrame};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::IpcError;

pub async fn read_wire_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut FramePartAssembler,
) -> Result<Option<WireFrame>, IpcError> {
    Ok(read_wire_frame_measured(reader, assembler)
        .await?
        .map(|(frame, _)| frame))
}

pub async fn read_wire_frame_measured<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut FramePartAssembler,
) -> Result<Option<(WireFrame, WireFrameBytes)>, IpcError> {
    loop {
        let mut header = [0_u8; 4];
        match reader.read_exact(&mut header).await {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                if assembler.is_in_progress() {
                    assembler.reset();
                    return Err(IpcError::Codec(CodecError::Truncated));
                }
                return Ok(None);
            }
            Err(err) => {
                assembler.reset();
                return Err(IpcError::Io(err));
            }
        }
        let len = match decode_length_prefixed_header(header, MAX_UPLOAD_FRAME_BYTES) {
            Ok(len) => len,
            Err(err) => {
                assembler.reset();
                return Err(IpcError::Codec(err));
            }
        };
        let mut payload = vec![0_u8; len];
        if let Err(err) = reader.read_exact(&mut payload).await {
            assembler.reset();
            return Err(IpcError::Io(err));
        }
        let Some((completed, stats)) = assembler.push_part_measured(&payload, 4)? else {
            continue;
        };
        let frame = match decode_frame_bytes(&completed, MAX_UPLOAD_FRAME_BYTES) {
            Ok(frame) => frame,
            Err(err) => {
                assembler.reset();
                return Err(IpcError::Codec(err));
            }
        };
        if let Err(err) = validate_frame_len(
            u32::try_from(completed.len()).unwrap_or(u32::MAX),
            frame.max_frame_bytes(),
        ) {
            assembler.reset();
            return Err(IpcError::Codec(err));
        }
        return Ok(Some((frame, stats)));
    }
}

pub async fn write_wire_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    allow_48k_parts: bool,
) -> Result<(), IpcError> {
    let _ = write_wire_frame_measured(writer, frame, allow_48k_parts).await?;
    Ok(())
}

pub async fn write_wire_frame_measured<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    allow_48k_parts: bool,
) -> Result<WireFrameBytes, IpcError> {
    let json = encode_frame(frame)?;
    write_encoded_measured(writer, &json, allow_48k_parts).await
}

pub(crate) async fn write_encoded_measured<W: AsyncWrite + Unpin>(
    writer: &mut W,
    json: &str,
    allow_48k_parts: bool,
) -> Result<WireFrameBytes, IpcError> {
    let mut stats = WireFrameBytes::default();
    if allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
        for part in iter_socket_frame_parts(json)? {
            let (header, header_len) = part.length_prefixed_header()?;
            write_vectored_all(writer, &header[..header_len], part.payload.as_bytes()).await?;
            stats.logical = stats.logical.saturating_add(part.payload.len() as u64);
            stats.framed = stats.framed.saturating_add(4 + part.wire_len() as u64);
            stats.parts = stats.parts.saturating_add(1);
        }
    } else {
        let part = FramePartSlice {
            prefix: None,
            payload: json,
        };
        let (header, header_len) = part.length_prefixed_header()?;
        write_vectored_all(writer, &header[..header_len], part.payload.as_bytes()).await?;
        stats.logical = json.len() as u64;
        stats.framed = 4 + json.len() as u64;
        stats.parts = 1;
    }
    writer.flush().await?;
    Ok(stats)
}

pub async fn read_raw_packet<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, IpcError> {
    let mut header = [0_u8; 4];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(IpcError::Io(err)),
    }
    let len = decode_length_prefixed_header(header, max_bytes)?;
    let mut payload = vec![0_u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(Some(payload))
}

pub async fn write_raw_packet<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> Result<(), IpcError> {
    let len = u32::try_from(payload.len()).map_err(|_| {
        IpcError::Codec(CodecError::FrameTooLarge {
            len: payload.len(),
            max_bytes: MAX_UPLOAD_FRAME_BYTES,
        })
    })?;
    write_vectored_all(writer, &len.to_be_bytes(), payload).await?;
    Ok(())
}

async fn write_vectored_all<W: AsyncWrite + Unpin>(
    writer: &mut W,
    mut header: &[u8],
    mut payload: &[u8],
) -> std::io::Result<()> {
    while !header.is_empty() || !payload.is_empty() {
        let written = if !header.is_empty() && !payload.is_empty() {
            let bufs = [IoSlice::new(header), IoSlice::new(payload)];
            writer.write_vectored(&bufs).await?
        } else if !header.is_empty() {
            writer.write(header).await?
        } else {
            writer.write(payload).await?
        };
        if written == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "failed to write frame bytes to IPC stream",
            ));
        }
        if written < header.len() {
            header = &header[written..];
        } else {
            let payload_written = written - header.len();
            header = &[];
            payload = &payload[payload_written..];
        }
    }
    Ok(())
}
