//! Local IPC and Tailscale WebSocket frame reader/writer wrappers for `sage-host`.

use std::time::Duration;

use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use sage_host_protocol::codec::{
    CodecError, FramePartAssembler, WireFrameBytes, encode_frame, iter_socket_frame_parts,
};
use sage_host_protocol::frame::{
    MAX_UPLOAD_FRAME_BYTES, PING_TIMEOUT_MS, SOCKET_FRAME_PART_BYTES, WireFrame,
};
use sage_host_protocol::wire_turbo::{
    BINARY_STREAM_HEADER_BYTES, DeflatedWireFrame, WireCodecConfig, is_compressible_frame,
    push_stream_packet, push_ws_binary_frame, push_ws_text_frame, try_compress_json_for_wire,
};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use crate::daemon_lanes::OutboundFrame;
use crate::ipc::{LocalStream, read_raw_packet, write_encoded_measured, write_raw_packet};

const CLIENT_READ_TIMEOUT: Duration = Duration::from_millis(PING_TIMEOUT_MS * 2);
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) enum ClientReader<S> {
    Local(ReadHalf<LocalStream>),
    Ws(SplitStream<WebSocketStream<S>>),
}

pub(crate) enum ClientWriter<S> {
    Local(WriteHalf<LocalStream>),
    Ws {
        sink: SplitSink<WebSocketStream<S>, Message>,
        part_scratch: String,
    },
}

pub(crate) enum WriteFrameError {
    FrameTooLarge,
    Transport,
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> ClientReader<S> {
    pub(crate) fn is_ws(&self) -> bool {
        matches!(self, Self::Ws(_))
    }

    pub(crate) async fn read_frame(
        &mut self,
        assembler: &mut FramePartAssembler,
        cfg: WireCodecConfig,
    ) -> Result<Option<WireFrame>, ()> {
        let fut = async {
            match self {
                Self::Local(r) => read_local_frame(r, assembler, cfg).await,
                Self::Ws(ws) => read_ws_frame(ws, assembler, cfg).await,
            }
        };
        tokio::time::timeout(CLIENT_READ_TIMEOUT, fut)
            .await
            .map_err(|_| ())?
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> ClientWriter<S> {
    pub(crate) fn ws(sink: SplitSink<WebSocketStream<S>, Message>) -> Self {
        Self::Ws {
            sink,
            part_scratch: String::new(),
        }
    }

    pub(crate) async fn write_frame(
        &mut self,
        frame: &WireFrame,
        cfg: WireCodecConfig,
    ) -> Result<WireFrameBytes, WriteFrameError> {
        let compressible = is_compressible_frame(frame);
        let text = encode_frame(frame).map_err(|error| match error {
            CodecError::FrameTooLarge { .. } => WriteFrameError::FrameTooLarge,
            _ => WriteFrameError::Transport,
        })?;
        self.write_outbound(OutboundFrame::Json { text, compressible }, cfg)
            .await
    }

    pub(crate) async fn write_outbound(
        &mut self,
        frame: OutboundFrame,
        cfg: WireCodecConfig,
    ) -> Result<WireFrameBytes, WriteFrameError> {
        let fut = async {
            match (self, frame) {
                (Self::Local(w), OutboundFrame::Json { text, .. }) => {
                    write_encoded_measured(w, &text, cfg.allow_48k_parts)
                        .await
                        .map_err(|_| WriteFrameError::Transport)
                }
                (Self::Local(w), OutboundFrame::Binary(bytes)) => write_local_binary(w, &bytes)
                    .await
                    .map_err(|_| WriteFrameError::Transport),
                (Self::Ws { sink, part_scratch }, OutboundFrame::Json { text, compressible }) => {
                    write_ws_json(sink, part_scratch, text, compressible, cfg)
                        .await
                        .map_err(|_| WriteFrameError::Transport)
                }
                (Self::Ws { sink, .. }, OutboundFrame::Binary(bytes)) => {
                    write_ws_binary(sink, bytes)
                        .await
                        .map_err(|_| WriteFrameError::Transport)
                }
            }
        };
        tokio::time::timeout(CLIENT_WRITE_TIMEOUT, fut)
            .await
            .map_err(|_| WriteFrameError::Transport)?
    }
}

async fn read_local_frame(
    r: &mut ReadHalf<LocalStream>,
    assembler: &mut FramePartAssembler,
    cfg: WireCodecConfig,
) -> Result<Option<WireFrame>, ()> {
    loop {
        let packet = match read_raw_packet(r, MAX_UPLOAD_FRAME_BYTES).await {
            Ok(Some(packet)) => packet,
            Ok(None) => {
                return if assembler.is_in_progress() {
                    assembler.reset();
                    Err(())
                } else {
                    Ok(None)
                };
            }
            Err(_) => {
                assembler.reset();
                return Err(());
            }
        };
        if let Some((frame, _)) = push_stream_packet(assembler, &packet, 4, cfg).map_err(|_| ())? {
            return Ok(Some(frame));
        }
    }
}

async fn read_ws_frame<
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
>(
    ws: &mut S,
    assembler: &mut FramePartAssembler,
    cfg: WireCodecConfig,
) -> Result<Option<WireFrame>, ()> {
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(text))) => {
                if let Some((frame, _)) =
                    push_ws_text_frame(assembler, text.as_str()).map_err(|_| ())?
                {
                    return Ok(Some(frame));
                }
            }
            Some(Ok(Message::Binary(bytes))) => {
                if let Some((frame, _)) =
                    push_ws_binary_frame(assembler, bytes.as_ref(), cfg).map_err(|_| ())?
                {
                    return Ok(Some(frame));
                }
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Close(_))) | None => {
                return if assembler.is_in_progress() {
                    assembler.reset();
                    Err(())
                } else {
                    Ok(None)
                };
            }
            Some(Ok(Message::Frame(_))) | Some(Err(_)) => {
                assembler.reset();
                return Err(());
            }
        }
    }
}

async fn write_local_binary(
    w: &mut WriteHalf<LocalStream>,
    bytes: &[u8],
) -> Result<WireFrameBytes, ()> {
    write_raw_packet(w, bytes).await.map_err(|_| ())?;
    w.flush().await.map_err(|_| ())?;
    Ok(WireFrameBytes {
        logical: bytes.len().saturating_sub(BINARY_STREAM_HEADER_BYTES) as u64,
        framed: 4 + bytes.len() as u64,
        parts: 1,
    })
}

async fn write_ws_binary<S: futures_util::Sink<Message> + Unpin>(
    ws: &mut S,
    bytes: Vec<u8>,
) -> Result<WireFrameBytes, ()> {
    let framed = bytes.len() as u64;
    let logical = bytes.len().saturating_sub(BINARY_STREAM_HEADER_BYTES) as u64;
    ws.send(Message::Binary(bytes.into()))
        .await
        .map_err(|_| ())?;
    Ok(WireFrameBytes {
        logical,
        framed,
        parts: 1,
    })
}

async fn write_ws_json<S: futures_util::Sink<Message> + Unpin>(
    ws: &mut S,
    scratch: &mut String,
    json: String,
    compressible: bool,
    cfg: WireCodecConfig,
) -> Result<WireFrameBytes, ()> {
    if let Some(deflated) = try_compress_json_for_wire(&json, compressible, cfg).map_err(|_| ())? {
        let stats = deflated.measure_wire_bytes(json.len(), 0);
        match deflated {
            DeflatedWireFrame::Single(raw) => {
                ws.send(Message::Binary(raw.into())).await.map_err(|_| ())?;
            }
            DeflatedWireFrame::Multipart { .. } => {
                for part in deflated.iter_parts() {
                    let mut buf = Vec::with_capacity(part.wire_len());
                    if let Some(tag) = part.prefix {
                        buf.push(tag);
                    }
                    buf.extend_from_slice(part.payload);
                    ws.send(Message::Binary(buf.into())).await.map_err(|_| ())?;
                }
            }
        }
        return Ok(stats);
    }
    if cfg.allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
        let mut stats = WireFrameBytes::default();
        for part in iter_socket_frame_parts(&json).map_err(|_| ())? {
            scratch.clear();
            if let Some([p0, p1]) = part.prefix {
                scratch.push(char::from(p0));
                scratch.push(char::from(p1));
            }
            scratch.push_str(part.payload);
            ws.send(Message::Text(scratch.as_str().into()))
                .await
                .map_err(|_| ())?;
            stats.logical = stats.logical.saturating_add(part.payload.len() as u64);
            stats.framed = stats.framed.saturating_add(part.wire_len() as u64);
            stats.parts = stats.parts.saturating_add(1);
        }
        if scratch.capacity() > SOCKET_FRAME_PART_BYTES {
            *scratch = String::new();
        } else {
            scratch.clear();
        }
        return Ok(stats);
    }
    let len = json.len() as u64;
    ws.send(Message::Text(json.into())).await.map_err(|_| ())?;
    Ok(WireFrameBytes {
        logical: len,
        framed: len,
        parts: 1,
    })
}
