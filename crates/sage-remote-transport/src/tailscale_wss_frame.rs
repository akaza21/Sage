//! Zero-copy WSS frame reader and writer (`#1412`) with reusable multipart scratch buffer.

use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use sage_host_protocol::codec::{
    ASSEMBLER_RETAIN_CAPACITY_BYTES, CodecError, FramePartAssembler, WireFrameBytes, encode_frame,
    iter_socket_frame_parts,
};
use sage_host_protocol::frame::{SOCKET_FRAME_PART_BYTES, WireFrame};
use sage_host_protocol::route::HostConnectError;
use sage_host_protocol::wire_turbo::{
    DeflatedWireFrame, WireCodecConfig, as_binary_stream_frame, encode_binary_stream_frame,
    is_compressible_frame, push_ws_binary_frame, push_ws_text_frame, try_compress_json_for_wire,
};
use tokio::net::TcpStream as TokioTcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::TransportError;
use crate::session_wire::{BoxFuture, FrameReader, FrameWriter};

pub struct TailscaleWssReader(
    pub(crate) SplitStream<WebSocketStream<MaybeTlsStream<TokioTcpStream>>>,
);

pub struct TailscaleWssWriter {
    pub(crate) sink: SplitSink<WebSocketStream<MaybeTlsStream<TokioTcpStream>>, Message>,
    pub(crate) scratch: String,
}

impl TailscaleWssReader {
    pub async fn read_frame(
        &mut self,
        assembler: &mut FramePartAssembler,
    ) -> Result<Option<WireFrame>, TransportError> {
        self.read_frame_measured(assembler)
            .await
            .map(|opt| opt.map(|(frame, _)| frame))
    }

    pub async fn read_frame_measured(
        &mut self,
        assembler: &mut FramePartAssembler,
    ) -> Result<Option<(WireFrame, WireFrameBytes)>, TransportError> {
        self.read_frame_configured(assembler, WireCodecConfig::handshake(true))
            .await
    }

    pub async fn read_frame_configured(
        &mut self,
        assembler: &mut FramePartAssembler,
        cfg: WireCodecConfig,
    ) -> Result<Option<(WireFrame, WireFrameBytes)>, TransportError> {
        loop {
            match self.0.next().await {
                Some(Ok(Message::Text(text))) => {
                    if let Some(decoded) = push_ws_text_frame(assembler, text.as_str())? {
                        return Ok(Some(decoded));
                    }
                }
                Some(Ok(Message::Binary(bytes))) => {
                    if let Some(decoded) = push_ws_binary_frame(assembler, bytes.as_ref(), cfg)? {
                        return Ok(Some(decoded));
                    }
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) | None => {
                    return if assembler.is_in_progress() {
                        assembler.reset();
                        Err(CodecError::Truncated.into())
                    } else {
                        Ok(None)
                    };
                }
                Some(Ok(Message::Frame(_))) => {
                    assembler.reset();
                    return Err(CodecError::InvalidFramePart.into());
                }
                Some(Err(err)) => {
                    assembler.reset();
                    return Err(map_ws_err(err));
                }
            }
        }
    }
}

impl TailscaleWssWriter {
    pub async fn write_frame(
        &mut self,
        frame: &WireFrame,
        allow_48k_parts: bool,
    ) -> Result<usize, TransportError> {
        let stats = self.write_frame_measured(frame, allow_48k_parts).await?;
        Ok(usize::try_from(stats.framed).unwrap_or(usize::MAX))
    }

    pub async fn write_frame_measured(
        &mut self,
        frame: &WireFrame,
        allow_48k_parts: bool,
    ) -> Result<WireFrameBytes, TransportError> {
        self.write_frame_configured(frame, WireCodecConfig::handshake(allow_48k_parts))
            .await
    }

    pub async fn write_frame_configured(
        &mut self,
        frame: &WireFrame,
        cfg: WireCodecConfig,
    ) -> Result<WireFrameBytes, TransportError> {
        if cfg.allow_binary_streams
            && let Some((tag, id, stream_seq, chunk)) = as_binary_stream_frame(frame)
        {
            let encoded = encode_binary_stream_frame(tag, id, stream_seq, chunk)?;
            let framed = encoded.len() as u64;
            self.sink
                .send(Message::Binary(encoded.into()))
                .await
                .map_err(map_ws_err)?;
            return Ok(WireFrameBytes {
                logical: chunk.len() as u64,
                framed,
                parts: 1,
            });
        }
        let json = encode_frame(frame)?;
        if let Some(deflated) =
            try_compress_json_for_wire(&json, is_compressible_frame(frame), cfg)?
        {
            return self.send_deflated_ws(deflated, json.len()).await;
        }
        if cfg.allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
            let mut stats = WireFrameBytes::default();
            for part in iter_socket_frame_parts(&json)? {
                self.scratch.clear();
                if let Some([p0, p1]) = part.prefix {
                    self.scratch.push(char::from(p0));
                    self.scratch.push(char::from(p1));
                }
                self.scratch.push_str(part.payload);
                self.sink
                    .send(Message::Text(self.scratch.as_str().into()))
                    .await
                    .map_err(map_ws_err)?;
                stats += WireFrameBytes {
                    logical: part.payload.len() as u64,
                    framed: part.wire_len() as u64,
                    parts: 1,
                };
            }
            if self.scratch.capacity() > ASSEMBLER_RETAIN_CAPACITY_BYTES {
                self.scratch = String::new();
            } else {
                self.scratch.clear();
            }
            Ok(stats)
        } else {
            let len = json.len() as u64;
            self.sink
                .send(Message::Text(json.into()))
                .await
                .map_err(map_ws_err)?;
            Ok(WireFrameBytes {
                logical: len,
                framed: len,
                parts: 1,
            })
        }
    }

    async fn send_deflated_ws(
        &mut self,
        deflated: DeflatedWireFrame,
        logical_len: usize,
    ) -> Result<WireFrameBytes, TransportError> {
        let stats = deflated.measure_wire_bytes(logical_len, 0);
        match deflated {
            DeflatedWireFrame::Single(raw) => {
                self.sink
                    .send(Message::Binary(raw.into()))
                    .await
                    .map_err(map_ws_err)?;
            }
            DeflatedWireFrame::Multipart { .. } => {
                for part in deflated.iter_parts() {
                    let mut buf = Vec::with_capacity(part.wire_len());
                    if let Some(tag) = part.prefix {
                        buf.push(tag);
                    }
                    buf.extend_from_slice(part.payload);
                    self.sink
                        .send(Message::Binary(buf.into()))
                        .await
                        .map_err(map_ws_err)?;
                }
            }
        }
        Ok(stats)
    }
}

impl FrameReader for TailscaleWssReader {
    fn read_frame<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
    ) -> BoxFuture<'a, Result<Option<WireFrame>, TransportError>> {
        Box::pin(TailscaleWssReader::read_frame(self, assembler))
    }

    fn read_frame_measured<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
    ) -> BoxFuture<'a, Result<Option<(WireFrame, WireFrameBytes)>, TransportError>> {
        Box::pin(TailscaleWssReader::read_frame_measured(self, assembler))
    }

    fn read_frame_configured<'a>(
        &'a mut self,
        assembler: &'a mut FramePartAssembler,
        cfg: WireCodecConfig,
    ) -> BoxFuture<'a, Result<Option<(WireFrame, WireFrameBytes)>, TransportError>> {
        Box::pin(TailscaleWssReader::read_frame_configured(
            self, assembler, cfg,
        ))
    }
}

impl FrameWriter for TailscaleWssWriter {
    fn write_frame<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<usize, TransportError>> {
        Box::pin(TailscaleWssWriter::write_frame(
            self,
            frame,
            allow_48k_parts,
        ))
    }

    fn write_frame_measured<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        allow_48k_parts: bool,
    ) -> BoxFuture<'a, Result<WireFrameBytes, TransportError>> {
        Box::pin(TailscaleWssWriter::write_frame_measured(
            self,
            frame,
            allow_48k_parts,
        ))
    }

    fn write_frame_configured<'a>(
        &'a mut self,
        frame: &'a WireFrame,
        cfg: WireCodecConfig,
    ) -> BoxFuture<'a, Result<WireFrameBytes, TransportError>> {
        Box::pin(TailscaleWssWriter::write_frame_configured(self, frame, cfg))
    }
}

pub(crate) fn map_ws_err(err: tokio_tungstenite::tungstenite::Error) -> TransportError {
    if let tokio_tungstenite::tungstenite::Error::Http(resp) = &err
        && resp.status().as_u16() == 401
    {
        return TransportError::Connect(HostConnectError::AuthExpired);
    }
    TransportError::Tls {
        detail: err.to_string(),
    }
}
