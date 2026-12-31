//! Zero-copy WSS frame reader and writer (`#1412`) with reusable multipart scratch buffer.

use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use sage_host_protocol::codec::{
    ASSEMBLER_RETAIN_CAPACITY_BYTES, CodecError, FramePartAssembler, WireFrameBytes,
    decode_frame_bytes, encode_frame, iter_socket_frame_parts, validate_frame_len,
};
use sage_host_protocol::frame::{MAX_UPLOAD_FRAME_BYTES, SOCKET_FRAME_PART_BYTES, WireFrame};
use sage_host_protocol::route::HostConnectError;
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
        loop {
            match self.0.next().await {
                Some(Ok(Message::Text(text))) => {
                    let Some((completed, stats)) =
                        assembler.push_part_measured(text.as_bytes(), 0)?
                    else {
                        continue;
                    };
                    let frame = decode_frame_bytes(&completed, MAX_UPLOAD_FRAME_BYTES)?;
                    validate_frame_len(
                        u32::try_from(completed.len()).unwrap_or(u32::MAX),
                        frame.max_frame_bytes(),
                    )?;
                    return Ok(Some((frame, stats)));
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
                Some(Ok(Message::Binary(_) | Message::Frame(_))) => {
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
        let json = encode_frame(frame)?;
        if allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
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
