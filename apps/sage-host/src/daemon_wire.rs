//! Local IPC and Tailscale WebSocket frame reader/writer wrappers for `sage-host`.

use std::time::Duration;

use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use sage_host_protocol::codec::{
    FramePartAssembler, decode_frame_bytes, split_frame_parts, validate_frame_len,
};
use sage_host_protocol::frame::{
    MAX_UPLOAD_FRAME_BYTES, PING_TIMEOUT_MS, SOCKET_FRAME_PART_BYTES, WireFrame,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadHalf, WriteHalf};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use crate::ipc::{LocalStream, read_wire_frame, write_wire_frame};

const CLIENT_READ_TIMEOUT: Duration = Duration::from_millis(PING_TIMEOUT_MS * 2);
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) enum ClientReader<S> {
    Local(ReadHalf<LocalStream>),
    Ws(SplitStream<WebSocketStream<S>>),
}

pub(crate) enum ClientWriter<S> {
    Local(WriteHalf<LocalStream>),
    Ws(SplitSink<WebSocketStream<S>, Message>),
}

pub(crate) enum WriteFrameError {
    FrameTooLarge { len: usize, max_bytes: usize },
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
    pub(crate) async fn write_frame(
        &mut self,
        frame: &WireFrame,
        allow_48k: bool,
    ) -> Result<(), WriteFrameError> {
        let serialized_len = serde_json::to_vec(frame)
            .map_err(|_| WriteFrameError::Transport)?
            .len();
        let max_bytes = frame.max_frame_bytes();
        if serialized_len > max_bytes {
            return Err(WriteFrameError::FrameTooLarge {
                len: serialized_len,
                max_bytes,
            });
        }
        let fut = async {
            match self {
                Self::Local(w) => write_wire_frame(w, frame, allow_48k)
                    .await
                    .map_err(|_| WriteFrameError::Transport),
                Self::Ws(ws) => write_ws_frame(ws, frame, allow_48k)
                    .await
                    .map_err(|_| WriteFrameError::Transport),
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
                let Some(completed) = assembler.push_part(text.as_bytes()).map_err(|_| ())? else {
                    continue;
                };
                let frame =
                    decode_frame_bytes(&completed, MAX_UPLOAD_FRAME_BYTES).map_err(|_| ())?;
                validate_frame_len(
                    u32::try_from(completed.len()).unwrap_or(u32::MAX),
                    frame.max_frame_bytes(),
                )
                .map_err(|_| ())?;
                return Ok(Some(frame));
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Close(_))) | None => {
                return if assembler.is_in_progress() {
                    Err(())
                } else {
                    Ok(None)
                };
            }
            Some(Ok(Message::Binary(_) | Message::Frame(_))) | Some(Err(_)) => return Err(()),
        }
    }
}

async fn write_ws_frame<S: futures_util::Sink<Message> + Unpin>(
    ws: &mut S,
    frame: &WireFrame,
    allow_48k_parts: bool,
) -> Result<(), ()> {
    let json = serde_json::to_string(frame).map_err(|_| ())?;
    if json.len() > frame.max_frame_bytes() {
        return Err(());
    }
    if allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
        let parts = split_frame_parts(&json).map_err(|_| ())?;
        for part in parts {
            let text = String::from_utf8(part).map_err(|_| ())?;
            ws.send(Message::Text(text.into())).await.map_err(|_| ())?;
        }
        return Ok(());
    }
    ws.send(Message::Text(json.into())).await.map_err(|_| ())
}
