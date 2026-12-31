//! Local IPC and Tailscale WebSocket frame reader/writer wrappers for `sage-host`.

use std::time::Duration;

use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use sage_host_protocol::codec::{
    CodecError, FramePartAssembler, WireFrameBytes, decode_frame_bytes, encode_frame,
    iter_socket_frame_parts, validate_frame_len,
};
use sage_host_protocol::frame::{
    MAX_UPLOAD_FRAME_BYTES, PING_TIMEOUT_MS, SOCKET_FRAME_PART_BYTES, WireFrame,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadHalf, WriteHalf};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use crate::ipc::{LocalStream, read_wire_frame, write_encoded_measured};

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
    pub(crate) async fn read_frame(
        &mut self,
        assembler: &mut FramePartAssembler,
    ) -> Result<Option<WireFrame>, ()> {
        let fut = async {
            match self {
                Self::Local(r) => read_wire_frame(r, assembler).await.map_err(|_| ()),
                Self::Ws(ws) => read_ws_frame(ws, assembler).await,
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
        allow_48k: bool,
    ) -> Result<WireFrameBytes, WriteFrameError> {
        let json = encode_frame(frame).map_err(|error| match error {
            CodecError::FrameTooLarge { .. } => WriteFrameError::FrameTooLarge,
            _ => WriteFrameError::Transport,
        })?;
        self.write_encoded_json(json, allow_48k).await
    }

    pub(crate) async fn write_encoded_json(
        &mut self,
        json: String,
        allow_48k: bool,
    ) -> Result<WireFrameBytes, WriteFrameError> {
        let fut = async {
            match self {
                Self::Local(w) => write_encoded_measured(w, &json, allow_48k)
                    .await
                    .map_err(|_| WriteFrameError::Transport),
                Self::Ws { sink, part_scratch } => {
                    write_ws_frame(sink, part_scratch, json, allow_48k)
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

async fn read_ws_frame<
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
>(
    ws: &mut S,
    assembler: &mut FramePartAssembler,
) -> Result<Option<WireFrame>, ()> {
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(text))) => {
                let Some((completed, _)) = assembler
                    .push_part_measured(text.as_bytes(), 0)
                    .map_err(|_| ())?
                else {
                    continue;
                };
                let frame = match decode_frame_bytes(&completed, MAX_UPLOAD_FRAME_BYTES) {
                    Ok(frame) => frame,
                    Err(_) => {
                        assembler.reset();
                        return Err(());
                    }
                };
                if validate_frame_len(
                    u32::try_from(completed.len()).unwrap_or(u32::MAX),
                    frame.max_frame_bytes(),
                )
                .is_err()
                {
                    assembler.reset();
                    return Err(());
                }
                return Ok(Some(frame));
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
            Some(Ok(Message::Binary(_) | Message::Frame(_))) | Some(Err(_)) => {
                assembler.reset();
                return Err(());
            }
        }
    }
}

async fn write_ws_frame<S: futures_util::Sink<Message> + Unpin>(
    ws: &mut S,
    scratch: &mut String,
    json: String,
    allow_48k_parts: bool,
) -> Result<WireFrameBytes, ()> {
    if allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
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
