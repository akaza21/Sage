//! Loopback-only (`127.0.0.1`) HTTP + WebSocket listener for Tailscale Serve V2.
//!
//! Security invariants:
//! - Binds strictly to `127.0.0.1:<port>` (refuses `0.0.0.0` or non-loopback).
//! - Requires constant-time SHA-256 paired-token or single-use ticket auth on
//!   every protected endpoint; NEVER trusts `Tailscale-User-Login` + loopback.

use std::collections::HashMap;
use std::io::{Cursor, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use sage_host_protocol::frame::MAX_UPLOAD_FRAME_BYTES;
use sage_host_protocol::rpc::{HostRequest, HostResponse};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use url::Url;
use uuid::Uuid;

use crate::daemon_client::handle_ws_client;
use crate::daemon_queue::{DaemonState, HandshakeGuard};
use crate::device_access::{
    TicketStore, WS_TICKET_TTL, end_terminals_of_forgotten, resolve_attachment_owner, until_cut_off,
};
use crate::pair::{approve_pairing_code, sha256_hex, verify_paired_token};

const MAX_HTTP_HEAD_BYTES: usize = 16_384;
const MAX_PAIR_BODY_BYTES: usize = 4_096;
const HTTP_READ_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct PrefixedStream {
    prefix: Cursor<Vec<u8>>,
    inner: TcpStream,
}

impl AsyncRead for PrefixedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let pos = self.prefix.position() as usize;
        let avail = &self.prefix.get_ref()[pos..];
        if !avail.is_empty() {
            let take = avail.len().min(buf.remaining());
            buf.put_slice(&avail[..take]);
            self.prefix.set_position((pos + take) as u64);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for PrefixedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

pub(crate) struct TailscaleLoopbackListener {
    listener: TcpListener,
    local_addr: SocketAddr,
    tickets: Arc<Mutex<TicketStore>>,
}

impl TailscaleLoopbackListener {
    pub(crate) async fn bind(addr: SocketAddr) -> std::io::Result<Self> {
        if addr.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) {
            return Err(std::io::Error::new(
                ErrorKind::PermissionDenied,
                "tailscale-loopback must bind strictly to 127.0.0.1",
            ));
        }
        let listener = TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;
        Ok(Self {
            listener,
            local_addr,
            tickets: Arc::new(Mutex::new(TicketStore::default())),
        })
    }

    pub(crate) fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub(crate) async fn accept(&self) -> std::io::Result<TcpStream> {
        Ok(self.listener.accept().await?.0)
    }

    pub(crate) fn serve(
        &self,
        stream: TcpStream,
        state: Arc<DaemonState>,
        guard: HandshakeGuard,
    ) -> impl Future<Output = ()> + Send + use<> {
        handle_http_or_ws(stream, state, Arc::clone(&self.tickets), guard)
    }
}

struct ParsedRequestHead {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    raw_head_and_extra: Vec<u8>,
    body_offset: usize,
}

impl ParsedRequestHead {
    fn param(&self, h: &str, q: &str) -> Option<String> {
        self.headers.get(h).or_else(|| self.query.get(q)).cloned()
    }

    fn bearer_token(&self) -> Option<&str> {
        let (scheme, token) = self.headers.get("authorization")?.split_once(' ')?;
        (scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty()).then_some(token.trim())
    }
}

async fn handle_http_or_ws(
    mut stream: TcpStream,
    state: Arc<DaemonState>,
    tickets: Arc<Mutex<TicketStore>>,
    guard: HandshakeGuard,
) {
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    let upgrading = tokio::select! {
        _ = shutdown_rx.wait_for(|is_ending| *is_ending) => None,
        upgrading = answer_http(&mut stream, &state, &tickets) => upgrading,
    };
    if let Some(head) = upgrading {
        handle_ws_upgrade(stream, state, tickets, head, guard).await;
    }
}

/// Answers one request. Returns the head of a request that asks for a WebSocket instead.
async fn answer_http(
    stream: &mut TcpStream,
    state: &DaemonState,
    tickets: &Arc<Mutex<TicketStore>>,
) -> Option<ParsedRequestHead> {
    let head = tokio::time::timeout(HTTP_READ_TIMEOUT, read_http_head(stream)).await;
    let head = head.ok()?.ok()?;
    match (head.method.as_str(), head.path.as_str()) {
        ("POST", "/sage/v1/pair") => handle_pair(stream, state, &head).await,
        ("POST", "/sage/v1/ws-ticket") => handle_ws_ticket(stream, state, tickets, &head).await,
        ("POST", "/sage/v1/attachments") => handle_attachment(stream, state, tickets, &head).await,
        ("GET", "/sage/v1/ws") => return Some(head),
        _ => drop(write_err(stream, 404, "not found").await),
    }
    None
}

async fn read_http_head(stream: &mut TcpStream) -> std::io::Result<ParsedRequestHead> {
    let bad = |msg: &str| std::io::Error::new(ErrorKind::InvalidData, msg);
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0_u8; 2048];
    let head_end = loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(std::io::Error::new(ErrorKind::UnexpectedEof, "eof"));
        }
        if buf.len() + n > MAX_HTTP_HEAD_BYTES {
            return Err(bad("head too large"));
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head_text = std::str::from_utf8(&buf[..head_end - 4]).map_err(|_| bad("non-utf8"))?;
    let mut lines = head_text.split("\r\n");
    let mut parts = lines
        .next()
        .ok_or_else(|| bad("missing req line"))?
        .split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| bad("missing method"))?
        .to_ascii_uppercase();
    let raw_target = parts.next().ok_or_else(|| bad("missing target"))?;
    let parsed_url =
        Url::parse(&format!("http://localhost{raw_target}")).map_err(|_| bad("bad target"))?;
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), val.trim().to_owned());
        }
    }
    Ok(ParsedRequestHead {
        method,
        path: parsed_url.path().to_owned(),
        query: parsed_url.query_pairs().into_owned().collect(),
        headers,
        raw_head_and_extra: buf,
        body_offset: head_end,
    })
}

async fn read_exact_body(
    stream: &mut TcpStream,
    head: &ParsedRequestHead,
    max_bytes: usize,
) -> Result<Vec<u8>, (u16, &'static str)> {
    let content_len = head
        .headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .ok_or((411, "Content-Length required"))?;
    if content_len > max_bytes {
        return Err((413, "Payload Too Large"));
    }
    let already = &head.raw_head_and_extra[head.body_offset..];
    if already.len() > content_len {
        return Err((400, "Body exceeded Content-Length"));
    }
    let mut body = Vec::with_capacity(content_len);
    body.extend_from_slice(already);
    let remaining = content_len - body.len();
    if remaining > 0 {
        let mut rest = vec![0_u8; remaining];
        match tokio::time::timeout(HTTP_READ_TIMEOUT, stream.read_exact(&mut rest)).await {
            Ok(Ok(_)) => body.extend_from_slice(&rest),
            _ => return Err((400, "Incomplete request body")),
        }
    }
    Ok(body)
}

async fn handle_pair(stream: &mut TcpStream, state: &DaemonState, head: &ParsedRequestHead) {
    let body = match read_exact_body(stream, head, MAX_PAIR_BODY_BYTES).await {
        Ok(b) => b,
        Err((code, msg)) => return drop(write_err(stream, code, msg).await),
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&body) else {
        return drop(write_err(stream, 400, "invalid pairing request").await);
    };
    let Some(code) = val.get("code").and_then(serde_json::Value::as_str) else {
        return drop(write_err(stream, 400, "missing code").await);
    };
    let label = val
        .get("label")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("sage-desktop");
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    match approve_pairing_code(state.engine.profile_dir(), code, label, &token) {
        Ok(true) => {
            state.pairings_changed.send_replace(());
            let payload = serde_json::json!({
                "token": token,
                "hostId": state.engine.host_instance_id(),
                "hostName": state.engine.host_name(),
                "os": sage_host_runtime::current_os_kind(),
                "arch": sage_host_runtime::current_arch(),
            });
            let _ = write_json(stream, 200, &payload).await;
        }
        Ok(false) => drop(write_err(stream, 401, "invalid or expired pairing code").await),
        Err(_) => drop(write_err(stream, 500, "pairing storage failure").await),
    }
}

async fn handle_ws_ticket(
    stream: &mut TcpStream,
    state: &DaemonState,
    tickets: &Arc<Mutex<TicketStore>>,
    head: &ParsedRequestHead,
) {
    let Some(device) = paired_device_of(state, head) else {
        return drop(write_err(stream, 401, "Unauthorized").await);
    };
    let ticket = tickets
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .mint(device);
    let payload = serde_json::json!({ "ticket": ticket, "expiresInSecs": WS_TICKET_TTL.as_secs() });
    let _ = write_json(stream, 200, &payload).await;
}

async fn handle_attachment(
    stream: &mut TcpStream,
    state: &DaemonState,
    tickets: &Arc<Mutex<TicketStore>>,
    head: &ParsedRequestHead,
) {
    let device = paired_device_of(state, head).or_else(|| {
        let tok = head.bearer_token()?;
        tickets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .device_for(tok)
    });
    let Some(device) = device else {
        return drop(write_err(stream, 401, "Unauthorized").await);
    };
    let owner = match resolve_attachment_owner(
        state,
        &device,
        head.param("x-sage-client-id", "clientId"),
    ) {
        Ok(owner) => owner,
        Err((code, msg)) => return drop(write_err(stream, code, msg).await),
    };
    let body = match read_exact_body(stream, head, MAX_UPLOAD_FRAME_BYTES).await {
        Ok(b) => b,
        Err((code, msg)) => return drop(write_err(stream, code, msg).await),
    };
    let req = HostRequest::StagePromptAttachment {
        upload_id: head
            .param("x-sage-upload-id", "uploadId")
            .unwrap_or_default(),
        chunk_index: head
            .param("x-sage-chunk-index", "chunkIndex")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        total_chunks: head
            .param("x-sage-total-chunks", "totalChunks")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1),
        media_type: head
            .param("x-sage-media-type", "mediaType")
            .or_else(|| head.headers.get("content-type").cloned())
            .unwrap_or_default(),
        data: body,
    };
    match state.engine.dispatch(&owner, req).await {
        Ok(HostResponse::AttachmentStaged {
            upload_id,
            complete,
        }) => {
            let body = serde_json::json!({ "uploadId": upload_id, "complete": complete });
            let _ = write_json(stream, 200, &body).await;
        }
        Ok(_) => drop(write_err(stream, 500, "unexpected staging response").await),
        Err(err) => drop(write_err(stream, 400, &err.to_string()).await),
    }
}

async fn handle_ws_upgrade(
    mut stream: TcpStream,
    state: Arc<DaemonState>,
    tickets: Arc<Mutex<TicketStore>>,
    head: ParsedRequestHead,
    guard: HandshakeGuard,
) {
    if !head
        .headers
        .get("upgrade")
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
    {
        return drop(write_err(&mut stream, 400, "websocket upgrade required").await);
    }
    let withdrawn = state.address_withdrawn.subscribe();
    let by_ticket = head.query.get("ticket").and_then(|ticket| {
        tickets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .redeem(ticket)
    });
    let Some(device) = by_ticket.or_else(|| paired_device_of(&state, &head)) else {
        return drop(write_err(&mut stream, 401, "Unauthorized").await);
    };
    let prefixed = PrefixedStream {
        prefix: Cursor::new(head.raw_head_and_extra),
        inner: stream,
    };
    let mut ws_config = WebSocketConfig::default();
    ws_config.max_message_size = Some(MAX_UPLOAD_FRAME_BYTES + 64 * 1024);
    ws_config.max_frame_size = Some(MAX_UPLOAD_FRAME_BYTES + 64 * 1024);
    let accepting = tokio_tungstenite::accept_async_with_config(prefixed, Some(ws_config));
    if let Ok(Ok(ws)) = tokio::time::timeout(HTTP_READ_TIMEOUT, accepting).await {
        let forgotten = until_cut_off(&state, &device, withdrawn);
        handle_ws_client(Arc::clone(&state), ws, guard, forgotten, device.clone()).await;
        end_terminals_of_forgotten(&state);
    }
}

fn paired_device_of(state: &DaemonState, head: &ParsedRequestHead) -> Option<String> {
    let token = head.bearer_token()?;
    verify_paired_token(state.engine.profile_dir(), token).then(|| sha256_hex(token.as_bytes()))
}

async fn write_err(stream: &mut TcpStream, status: u16, msg: &str) -> std::io::Result<()> {
    write_json(stream, status, &serde_json::json!({ "error": msg })).await
}

async fn write_json(
    stream: &mut TcpStream,
    status: u16,
    payload: &serde_json::Value,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        411 => "Length Required",
        413 => "Payload Too Large",
        _ => "Internal Server Error",
    };
    let body = serde_json::to_vec(payload).unwrap_or_default();
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(&body).await?;
    stream.flush().await
}
