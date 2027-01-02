//! Length-prefixed SSH/IPC wire framing (`48 KiB` multipart JSON and zero-copy `0x01`/`0x02`
//! binary stream envelopes for `TerminalData` and `TunnelData`).

use std::io::IoSlice;

use sage_host_protocol::codec::{
    CodecError, FramePartAssembler, FramePartSlice, WireFrameBytes, decode_length_prefixed_header,
    encode_frame, iter_socket_frame_parts,
};
use sage_host_protocol::frame::{MAX_UPLOAD_FRAME_BYTES, SOCKET_FRAME_PART_BYTES, WireFrame};
use sage_host_protocol::wire_turbo::{
    WireCodecConfig, as_binary_stream_frame, binary_stream_length_prefixed_header,
    push_stream_packet,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::TransportError;

pub async fn read_ssh_wire_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut FramePartAssembler,
) -> Result<Option<WireFrame>, TransportError> {
    read_ssh_wire_frame_measured(reader, assembler)
        .await
        .map(|opt| opt.map(|(frame, _)| frame))
}

pub async fn read_ssh_wire_frame_measured<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut FramePartAssembler,
) -> Result<Option<(WireFrame, WireFrameBytes)>, TransportError> {
    read_ssh_wire_frame_configured(reader, assembler, WireCodecConfig::handshake(true)).await
}

pub async fn read_ssh_wire_frame_configured<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut FramePartAssembler,
    cfg: WireCodecConfig,
) -> Result<Option<(WireFrame, WireFrameBytes)>, TransportError> {
    loop {
        let mut header = [0_u8; 4];
        match reader.read_exact(&mut header).await {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                if assembler.is_in_progress() {
                    assembler.reset();
                    return Err(CodecError::Truncated.into());
                }
                return Ok(None);
            }
            Err(err) => {
                assembler.reset();
                return Err(err.into());
            }
        }
        let len = match decode_length_prefixed_header(header, MAX_UPLOAD_FRAME_BYTES) {
            Ok(len) => len,
            Err(err) => {
                assembler.reset();
                return Err(err.into());
            }
        };
        let mut payload = vec![0_u8; len];
        if let Err(err) = reader.read_exact(&mut payload).await {
            assembler.reset();
            return Err(err.into());
        }
        if let Some(decoded) = push_stream_packet(assembler, &payload, 4, cfg)? {
            return Ok(Some(decoded));
        }
    }
}

pub async fn write_ssh_wire_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    allow_48k_parts: bool,
) -> Result<usize, TransportError> {
    let stats = write_ssh_wire_frame_measured(writer, frame, allow_48k_parts).await?;
    let payload_without_len_prefix = stats.framed.saturating_sub(4 * u64::from(stats.parts));
    Ok(usize::try_from(payload_without_len_prefix).unwrap_or(usize::MAX))
}

pub async fn write_ssh_wire_frame_measured<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    allow_48k_parts: bool,
) -> Result<WireFrameBytes, TransportError> {
    write_ssh_wire_frame_configured(writer, frame, WireCodecConfig::handshake(allow_48k_parts))
        .await
}

pub async fn write_ssh_wire_frame_configured<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    cfg: WireCodecConfig,
) -> Result<WireFrameBytes, TransportError> {
    if cfg.allow_binary_streams
        && let Some((tag, id, stream_seq, chunk)) = as_binary_stream_frame(frame)
    {
        let hdr = binary_stream_length_prefixed_header(tag, id, stream_seq, chunk.len())?;
        write_vectored_pair(writer, &hdr, chunk).await?;
        writer.flush().await?;
        return Ok(WireFrameBytes {
            logical: chunk.len() as u64,
            framed: (hdr.len() + chunk.len()) as u64,
            parts: 1,
        });
    }
    let json = encode_frame(frame)?;
    let mut stats = WireFrameBytes::default();
    if cfg.allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
        for part in iter_socket_frame_parts(&json)? {
            write_frame_part_vectored(writer, part).await?;
            stats += WireFrameBytes {
                logical: part.payload.len() as u64,
                framed: 4 + part.wire_len() as u64,
                parts: 1,
            };
        }
    } else {
        let part = FramePartSlice {
            prefix: None,
            payload: &json,
        };
        write_frame_part_vectored(writer, part).await?;
        stats = WireFrameBytes {
            logical: json.len() as u64,
            framed: 4 + json.len() as u64,
            parts: 1,
        };
    }
    writer.flush().await?;
    Ok(stats)
}

async fn write_frame_part_vectored<W: AsyncWrite + Unpin>(
    writer: &mut W,
    part: FramePartSlice<'_>,
) -> Result<(), TransportError> {
    let (header, header_len) = part.length_prefixed_header()?;
    write_vectored_pair(writer, &header[..header_len], part.payload.as_bytes()).await
}

async fn write_vectored_pair<W: AsyncWrite + Unpin>(
    writer: &mut W,
    head: &[u8],
    body: &[u8],
) -> Result<(), TransportError> {
    let mut head_off = 0_usize;
    let mut body_off = 0_usize;
    while head_off < head.len() || body_off < body.len() {
        let n = std::future::poll_fn(|cx| {
            let mut slices = [IoSlice::new(&[]), IoSlice::new(&[])];
            let mut count = 0_usize;
            if head_off < head.len() {
                slices[count] = IoSlice::new(&head[head_off..]);
                count += 1;
            }
            if body_off < body.len() {
                slices[count] = IoSlice::new(&body[body_off..]);
                count += 1;
            }
            std::pin::Pin::new(&mut *writer).poll_write_vectored(cx, &slices[..count])
        })
        .await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "short vectored write returned 0 bytes",
            )
            .into());
        }
        let head_rem = head.len().saturating_sub(head_off);
        if n <= head_rem {
            head_off += n;
        } else {
            head_off = head.len();
            body_off += n - head_rem;
        }
    }
    Ok(())
}
