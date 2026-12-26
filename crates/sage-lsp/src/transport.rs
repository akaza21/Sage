use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::mpsc;

use crate::error::{LspError, Result};

pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_HEADER_LINES: usize = 64;
pub const OUTBOUND_CHANNEL_CAPACITY: usize = 128;
pub const INBOUND_CHANNEL_CAPACITY: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    Number(i64),
    Text(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcErrorPayload {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone)]
pub enum IncomingMessage {
    Response {
        id: RpcId,
        result: Option<Value>,
        error: Option<RpcErrorPayload>,
    },
    Notification {
        method: String,
        params: Option<Value>,
    },
    ServerRequest {
        id: RpcId,
        method: String,
        params: Option<Value>,
    },
}

pub fn encode_request(id: &RpcId, method: &str, params: Option<&Value>) -> Result<Vec<u8>> {
    let payload = match params {
        Some(p) => serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": p,
        }),
        None => serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
        }),
    };
    Ok(serde_json::to_vec(&payload)?)
}

pub fn encode_notification(method: &str, params: Option<&Value>) -> Result<Vec<u8>> {
    let payload = match params {
        Some(p) => serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": p,
        }),
        None => serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
        }),
    };
    Ok(serde_json::to_vec(&payload)?)
}

pub fn encode_response(
    id: &RpcId,
    result: Option<&Value>,
    error: Option<&RpcErrorPayload>,
) -> Result<Vec<u8>> {
    let payload = if let Some(err) = error {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": err,
        })
    } else {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result.cloned().unwrap_or(Value::Null),
        })
    };
    Ok(serde_json::to_vec(&payload)?)
}

pub async fn write_lsp_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    json_bytes: &[u8],
) -> Result<()> {
    if json_bytes.len() > MAX_FRAME_BYTES {
        return Err(LspError::FrameTooLarge {
            bytes: json_bytes.len(),
            limit: MAX_FRAME_BYTES,
        });
    }
    let header = format!("Content-Length: {}\r\n\r\n", json_bytes.len());
    writer.write_all(header.as_bytes()).await?;
    writer.write_all(json_bytes).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_lsp_frame<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Option<Vec<u8>>> {
    let mut content_length: Option<usize> = None;
    let mut total_header_bytes = 0usize;

    for line_idx in 0..MAX_HEADER_LINES {
        let line = read_bounded_header_line(reader, &mut total_header_bytes).await?;
        let Some(line) = line else {
            if line_idx == 0 && total_header_bytes == 0 {
                return Ok(None);
            }
            return Err(LspError::TransportClosed);
        };
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            let Some(len) = content_length else {
                return Err(LspError::MalformedHeader(
                    "missing Content-Length header".to_owned(),
                ));
            };
            if len > MAX_FRAME_BYTES {
                return Err(LspError::FrameTooLarge {
                    bytes: len,
                    limit: MAX_FRAME_BYTES,
                });
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).await.map_err(|err| {
                if err.kind() == std::io::ErrorKind::UnexpectedEof {
                    LspError::TransportClosed
                } else {
                    LspError::Io(err)
                }
            })?;
            return Ok(Some(body));
        }
        if let Some((name, val)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            let parsed = val
                .trim()
                .parse::<usize>()
                .map_err(|_| LspError::MalformedHeader(format!("invalid Content-Length: {val}")))?;
            content_length = Some(parsed);
        }
    }

    Err(LspError::MalformedHeader(
        "too many header lines in LSP frame".to_owned(),
    ))
}

async fn read_bounded_header_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    total_bytes: &mut usize,
) -> Result<Option<String>> {
    let mut line = Vec::with_capacity(64);
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            return if line.is_empty() {
                Ok(None)
            } else {
                Err(LspError::TransportClosed)
            };
        }
        let nl = buf.iter().position(|&b| b == b'\n');
        let take = nl.map_or(buf.len(), |idx| idx + 1);
        *total_bytes = total_bytes.saturating_add(take);
        if *total_bytes > MAX_HEADER_BYTES {
            return Err(LspError::MalformedHeader(
                "LSP header block exceeded 8 KiB limit".to_owned(),
            ));
        }
        line.extend_from_slice(&buf[..take]);
        reader.consume(take);
        if nl.is_some() {
            let text = String::from_utf8(line)
                .map_err(|_| LspError::MalformedHeader("non-UTF8 LSP header".to_owned()))?;
            return Ok(Some(text));
        }
    }
}

pub fn parse_incoming_message(bytes: &[u8]) -> Result<IncomingMessage> {
    let value: Value = serde_json::from_slice(bytes)?;
    let obj = value
        .as_object()
        .ok_or_else(|| LspError::MalformedHeader("JSON-RPC frame must be an object".to_owned()))?;
    let id = obj
        .get("id")
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value::<RpcId>(v.clone()))
        .transpose()?;
    let method = obj.get("method").and_then(Value::as_str).map(str::to_owned);
    let params = obj.get("params").cloned();

    match (id, method) {
        (Some(id), Some(method)) => Ok(IncomingMessage::ServerRequest { id, method, params }),
        (None, Some(method)) => Ok(IncomingMessage::Notification { method, params }),
        (Some(id), None) => {
            let result = obj.get("result").cloned();
            let error = obj
                .get("error")
                .filter(|v| !v.is_null())
                .map(|v| serde_json::from_value::<RpcErrorPayload>(v.clone()))
                .transpose()?;
            Ok(IncomingMessage::Response { id, result, error })
        }
        (None, None) => Err(LspError::MalformedHeader(
            "JSON-RPC message has neither id nor method".to_owned(),
        )),
    }
}

pub(crate) struct StdioTransport {
    pub outbound_tx: mpsc::Sender<Vec<u8>>,
    pub inbound_rx: mpsc::Receiver<IncomingMessage>,
    writer_task: tokio::task::JoinHandle<()>,
    reader_task: tokio::task::JoinHandle<()>,
}

impl StdioTransport {
    pub(crate) fn start(mut stdin: ChildStdin, stdout: ChildStdout) -> Self {
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<Vec<u8>>(OUTBOUND_CHANNEL_CAPACITY);
        let (inbound_tx, inbound_rx) = mpsc::channel::<IncomingMessage>(INBOUND_CHANNEL_CAPACITY);

        let writer_task = tokio::spawn(async move {
            while let Some(frame) = outbound_rx.recv().await {
                if write_lsp_frame(&mut stdin, &frame).await.is_err() {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        });

        let reader_task = tokio::spawn(async move {
            let mut buffered = BufReader::with_capacity(64 * 1024, stdout);
            while let Ok(Some(bytes)) = read_lsp_frame(&mut buffered).await {
                match parse_incoming_message(&bytes) {
                    Ok(msg) => {
                        if inbound_tx.send(msg).await.is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        tracing::debug!(error = %err, "dropping malformed LSP frame");
                    }
                }
            }
        });

        Self {
            outbound_tx,
            inbound_rx,
            writer_task,
            reader_task,
        }
    }

    pub(crate) fn abort_tasks(&self) {
        self.writer_task.abort();
        self.reader_task.abort();
    }
}
