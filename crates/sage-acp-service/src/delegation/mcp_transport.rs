use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc::{self, RecvTimeoutError, TrySendError},
};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

#[path = "mcp_bridge.rs"]
mod mcp_bridge;
pub use mcp_bridge::run_agents_mcp_bridge_if_requested;
use mcp_bridge::{
    is_cancel_notification, is_matching_cancel_notification, jsonrpc_error_frame, parse_request_id,
    parse_wait_subthread_request_id,
};

use super::mcp::{AgentsMcpServer, AgentsOrchestrationPort};
use super::supervisor_wait::WaitCancelToken;
use super::{AGENTS_MCP_ADDR_ENV, AGENTS_MCP_TOKEN_ENV};

const MAX_AUTH_LINE_BYTES: usize = 256;
pub(super) const MAX_LINE_BYTES: usize = 131_072 + 1024;
const MAX_CONCURRENT_CONNECTIONS: usize = 8;
const MAX_QUEUED_FRAMES: usize = 32;
const MAX_QUEUED_WAITS: usize = 4;

#[derive(Clone)]
pub struct AgentsMcpStopHandle {
    addr: String,
    stop: Arc<AtomicBool>,
    disconnect: Arc<WaitCancelToken>,
}

impl AgentsMcpStopHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.disconnect.cancel();
        let _ = TcpStream::connect(&self.addr);
    }
}

struct ActiveConnectionGuard {
    active: Arc<AtomicUsize>,
}

impl ActiveConnectionGuard {
    fn try_acquire(active: &Arc<AtomicUsize>) -> Option<Self> {
        let mut current = active.load(Ordering::Acquire);
        loop {
            if current >= MAX_CONCURRENT_CONNECTIONS {
                return None;
            }
            match active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Self {
                        active: Arc::clone(active),
                    });
                }
                Err(next) => current = next,
            }
        }
    }
}

impl Drop for ActiveConnectionGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

pub struct AgentsMcpTcpHost {
    listener: TcpListener,
    addr: String,
    token: String,
    token_digest: [u8; 32],
}

impl AgentsMcpTcpHost {
    pub fn bind() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?.to_string();
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let token_digest = Sha256::digest(token.as_bytes()).into();
        Ok(Self {
            listener,
            addr,
            token,
            token_digest,
        })
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn stop_handle(&self, stop: Arc<AtomicBool>) -> AgentsMcpStopHandle {
        AgentsMcpStopHandle {
            addr: self.addr.clone(),
            stop,
            disconnect: Arc::new(WaitCancelToken::new()),
        }
    }

    pub fn child_env(&self) -> Vec<(String, String)> {
        vec![
            (AGENTS_MCP_ADDR_ENV.to_owned(), self.addr.clone()),
            (AGENTS_MCP_TOKEN_ENV.to_owned(), self.token.clone()),
        ]
    }

    pub fn serve_with_handle<P: AgentsOrchestrationPort>(
        self,
        server: Arc<AgentsMcpServer<P>>,
        stop_handle: AgentsMcpStopHandle,
        is_alive: impl Fn() -> bool + Send + 'static,
    ) {
        let stop = stop_handle.stop;
        let disconnect = stop_handle.disconnect;
        let active = Arc::new(AtomicUsize::new(0));
        while !stop.load(Ordering::Acquire) && is_alive() {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if stop.load(Ordering::Acquire) || !is_alive() {
                        drop(stream);
                        break;
                    }
                    let Some(guard) = ActiveConnectionGuard::try_acquire(&active) else {
                        drop(stream);
                        continue;
                    };
                    let srv = Arc::clone(&server);
                    let digest = self.token_digest;
                    let stop_conn = Arc::clone(&stop);
                    let disconnect_conn = Arc::clone(&disconnect);
                    if std::thread::Builder::new()
                        .name("sage-agents-mcp-conn".into())
                        .spawn(move || {
                            let _guard = guard;
                            handle_tcp_connection(stream, srv, digest, stop_conn, disconnect_conn);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        disconnect.cancel();
    }
}

pub(super) fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut String,
    limit: usize,
) -> std::io::Result<Option<usize>> {
    buf.clear();
    let mut total = 0usize;
    loop {
        let remaining = (limit + 1).saturating_sub(total);
        if remaining == 0 {
            return Ok(None);
        }
        let mut limited = reader.take(remaining as u64);
        match limited.read_line(buf) {
            Ok(0) => return Ok(Some(total)),
            Ok(n) => {
                total += n;
                if total > limit {
                    return Ok(None);
                }
                if buf.ends_with('\n') {
                    return Ok(Some(total));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

fn write_reply(writer: &Arc<Mutex<TcpStream>>, reply: &[u8]) -> bool {
    let mut g = writer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    g.write_all(reply).is_ok() && g.write_all(b"\n").is_ok() && g.flush().is_ok()
}

enum ReaderEvent {
    Frame(String),
    WaitFinished,
    Eof,
}

struct ActiveWait {
    request_id: Value,
    token: Arc<WaitCancelToken>,
    done: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

fn spawn_wait_worker<P: AgentsOrchestrationPort>(
    server: &Arc<AgentsMcpServer<P>>,
    writer: &Arc<Mutex<TcpStream>>,
    tx: &mpsc::SyncSender<ReaderEvent>,
    req_id: Value,
    frame: String,
) -> Option<ActiveWait> {
    let wait_token = Arc::new(WaitCancelToken::new());
    let done = Arc::new(AtomicBool::new(false));
    let (srv, out, tok, done_flag, notify_tx) = (
        Arc::clone(server),
        Arc::clone(writer),
        Arc::clone(&wait_token),
        Arc::clone(&done),
        tx.clone(),
    );
    match std::thread::Builder::new()
        .name("sage-agents-mcp-wait".into())
        .spawn(move || {
            if let Some(reply) = srv.handle_with_disconnect(frame.as_bytes(), tok) {
                let _ = write_reply(&out, &reply);
            }
            done_flag.store(true, Ordering::Release);
            let _ = notify_tx.try_send(ReaderEvent::WaitFinished);
        }) {
        Ok(handle) => Some(ActiveWait {
            request_id: req_id,
            token: wait_token,
            done,
            handle,
        }),
        Err(_) => {
            let err = jsonrpc_error_frame(&req_id, -32000, "Wait worker unavailable");
            let _ = write_reply(writer, &err);
            None
        }
    }
}

fn reap_and_advance_wait<P: AgentsOrchestrationPort>(
    active_wait: &mut Option<ActiveWait>,
    pending_waits: &mut VecDeque<(Value, String)>,
    server: &Arc<AgentsMcpServer<P>>,
    writer: &Arc<Mutex<TcpStream>>,
    tx: &mpsc::SyncSender<ReaderEvent>,
) {
    if active_wait
        .as_ref()
        .is_some_and(|wait| wait.done.load(Ordering::Acquire))
        && let Some(wait) = active_wait.take()
    {
        let _ = wait.handle.join();
    }
    while active_wait.is_none() {
        let Some((next_id, next_frame)) = pending_waits.pop_front() else {
            break;
        };
        *active_wait = spawn_wait_worker(server, writer, tx, next_id, next_frame);
    }
}

fn handle_tcp_connection<P: AgentsOrchestrationPort>(
    stream: TcpStream,
    server: Arc<AgentsMcpServer<P>>,
    expected_digest: [u8; 32],
    stop: Arc<AtomicBool>,
    disconnect: Arc<WaitCancelToken>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(35)));
    let Ok(writer_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    let mut auth_line = String::new();
    match read_bounded_line(&mut reader, &mut auth_line, MAX_AUTH_LINE_BYTES) {
        Ok(Some(n)) if n > 0 => {}
        _ => return,
    }
    let got: [u8; 32] = Sha256::digest(auth_line.trim_end_matches(['\r', '\n']).as_bytes()).into();
    if got != expected_digest {
        return;
    }
    // Clear SO_RCVTIMEO after auth so the blocking reader thread never hits partial-read
    // timeouts or Winsock timeout hazards (S1).
    let _ = reader.get_ref().set_read_timeout(None);
    let writer = Arc::new(Mutex::new(writer_stream));
    let (tx, rx) = mpsc::sync_channel::<ReaderEvent>(MAX_QUEUED_FRAMES);
    let reader_tx = tx.clone();
    let reader_writer = Arc::clone(&writer);
    let Ok(reader_handle) = std::thread::Builder::new()
        .name("sage-agents-mcp-read".into())
        .spawn(move || {
            let mut line = String::new();
            loop {
                match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES) {
                    Ok(Some(0)) | Err(_) => {
                        let _ = reader_tx.send(ReaderEvent::Eof);
                        break;
                    }
                    Ok(None) => {
                        let err = jsonrpc_error_frame(&Value::Null, -32600, "Frame exceeds limit");
                        let _ = write_reply(&reader_writer, &err);
                        let _ = reader_tx.send(ReaderEvent::Eof);
                        break;
                    }
                    Ok(Some(_)) => {
                        let frame = line.trim_end_matches(['\r', '\n']).to_owned();
                        if frame.is_empty() {
                            continue;
                        }
                        match reader_tx.try_send(ReaderEvent::Frame(frame)) {
                            Ok(()) => {}
                            Err(TrySendError::Full(ReaderEvent::Frame(dropped))) => {
                                if let Some(id) = parse_request_id(&dropped) {
                                    let err = jsonrpc_error_frame(
                                        &id,
                                        -32000,
                                        "Server busy: request queue full",
                                    );
                                    if !write_reply(&reader_writer, &err) {
                                        break;
                                    }
                                }
                            }
                            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                                break;
                            }
                        }
                    }
                }
            }
        })
    else {
        return;
    };

    let mut active_wait: Option<ActiveWait> = None;
    let mut pending_waits: VecDeque<(Value, String)> = VecDeque::new();
    while !stop.load(Ordering::Acquire) {
        reap_and_advance_wait(&mut active_wait, &mut pending_waits, &server, &writer, &tx);
        let frame = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(ReaderEvent::Frame(frame)) => frame,
            Ok(ReaderEvent::WaitFinished) | Err(RecvTimeoutError::Timeout) => continue,
            Ok(ReaderEvent::Eof) | Err(RecvTimeoutError::Disconnected) => break,
        };
        if stop.load(Ordering::Acquire) {
            break;
        }
        reap_and_advance_wait(&mut active_wait, &mut pending_waits, &server, &writer, &tx);

        if is_cancel_notification(&frame) {
            if let Some(wait) = &active_wait
                && is_matching_cancel_notification(&frame, &wait.request_id)
            {
                wait.token.cancel();
            }
            pending_waits.retain(|(id, _)| !is_matching_cancel_notification(&frame, id));
            continue;
        }

        if let Some(req_id) = parse_wait_subthread_request_id(&frame) {
            if active_wait.is_some() {
                if pending_waits.len() >= MAX_QUEUED_WAITS {
                    let err = jsonrpc_error_frame(
                        &req_id,
                        -32000,
                        "Too many concurrent sage_wait_subthread calls queued on this connection",
                    );
                    if !write_reply(&writer, &err) {
                        break;
                    }
                } else {
                    pending_waits.push_back((req_id, frame));
                }
                continue;
            }
            active_wait = spawn_wait_worker(&server, &writer, &tx, req_id, frame);
            continue;
        }

        // Answer non-wait frames immediately while any wait is in flight (S2).
        if let Some(reply) =
            server.handle_with_disconnect(frame.as_bytes(), Arc::clone(&disconnect))
            && !write_reply(&writer, &reply)
        {
            break;
        }
    }

    if let Some(wait) = active_wait.take() {
        wait.token.cancel();
        let _ = wait.handle.join();
    }
    let _ = writer
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .shutdown(Shutdown::Both);
    drop(rx);
    let _ = reader_handle.join();
}
