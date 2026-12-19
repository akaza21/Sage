use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::mcp::{AgentsMcpServer, AgentsOrchestrationPort};
use super::supervisor_wait::WaitCancelToken;
use super::{AGENTS_MCP_ADDR_ENV, AGENTS_MCP_BRIDGE_ARG, AGENTS_MCP_TOKEN_ENV};

const MAX_AUTH_LINE_BYTES: usize = 256;
const MAX_LINE_BYTES: usize = 131_072 + 1024;
const MAX_CONCURRENT_CONNECTIONS: usize = 8;
const MAX_QUEUED_FRAMES: usize = 32;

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

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut String,
    limit: usize,
) -> std::io::Result<Option<usize>> {
    buf.clear();
    let mut limited = reader.take(limit as u64 + 1);
    let read = limited.read_line(buf)?;
    if read == 0 {
        return Ok(Some(0));
    }
    if buf.len() > limit {
        return Ok(None);
    }
    Ok(Some(read))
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
    let Ok(mut writer) = stream.try_clone() else {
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
    let mut pending_frames: VecDeque<String> = VecDeque::new();
    let mut peer_closed = false;
    let mut line = String::new();
    while !stop.load(Ordering::Acquire) {
        let frame = if let Some(queued) = pending_frames.pop_front() {
            queued
        } else if peer_closed {
            break;
        } else {
            match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES) {
                Ok(Some(0)) | Ok(None) => break,
                Ok(Some(_)) => line.trim_end_matches(['\r', '\n']).to_owned(),
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
        };
        if frame.is_empty() {
            continue;
        }
        let reply = if let Some(req_id) = parse_wait_subthread_request_id(&frame) {
            let (reply, reader_back, closed) = handle_wait_frame(
                reader,
                &mut pending_frames,
                &server,
                &frame,
                req_id,
                &stop,
                peer_closed,
            );
            reader = reader_back;
            peer_closed = closed;
            reply
        } else {
            server.handle_with_disconnect(frame.as_bytes(), Arc::clone(&disconnect))
        };
        if let Some(reply) = reply
            && (writer.write_all(&reply).is_err()
                || writer.write_all(b"\n").is_err()
                || writer.flush().is_err())
        {
            break;
        }
    }
}

fn parse_wait_subthread_request_id(trimmed: &str) -> Option<Value> {
    let val = serde_json::from_str::<Value>(trimmed).ok()?;
    if val.get("method").and_then(|m| m.as_str()) == Some("tools/call")
        && val
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(|n| n.as_str())
            == Some("sage_wait_subthread")
    {
        return val.get("id").cloned();
    }
    None
}

fn is_matching_cancel_notification(trimmed: &str, wait_request_id: &Value) -> bool {
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return false;
    };
    if val.get("method").and_then(|m| m.as_str()) != Some("notifications/cancelled") {
        return false;
    }
    match val.get("params").and_then(|p| p.get("requestId")) {
        None | Some(Value::Null) => true,
        Some(id) => id == wait_request_id,
    }
}

fn handle_wait_frame<P: AgentsOrchestrationPort>(
    mut reader: BufReader<TcpStream>,
    pending_frames: &mut VecDeque<String>,
    server: &AgentsMcpServer<P>,
    trimmed: &str,
    wait_request_id: Value,
    stop: &Arc<AtomicBool>,
    mut peer_closed: bool,
) -> (Option<Vec<u8>>, BufReader<TcpStream>, bool) {
    let conn_disconnect = Arc::new(WaitCancelToken::new());
    if let Some(pos) = pending_frames
        .iter()
        .position(|f| is_matching_cancel_notification(f, &wait_request_id))
    {
        pending_frames.remove(pos);
        conn_disconnect.cancel();
    } else if peer_closed {
        conn_disconnect.cancel();
    }

    let done = Arc::new(AtomicBool::new(false));
    let done_watch = Arc::clone(&done);
    let stop_watch = Arc::clone(stop);
    let disconnect_watch = Arc::clone(&conn_disconnect);
    let mut queued = std::mem::take(pending_frames);
    let watcher = std::thread::Builder::new()
        .name("sage-agents-mcp-watch".into())
        .spawn(move || {
            let _ = reader
                .get_ref()
                .set_read_timeout(Some(Duration::from_millis(25)));
            let mut buf = String::new();
            while !done_watch.load(Ordering::Acquire) && !disconnect_watch.is_cancelled() {
                if stop_watch.load(Ordering::Acquire) {
                    disconnect_watch.cancel();
                    break;
                }
                match read_bounded_line(&mut reader, &mut buf, MAX_LINE_BYTES) {
                    Ok(Some(0)) | Ok(None) => {
                        peer_closed = true;
                        disconnect_watch.cancel();
                        break;
                    }
                    Ok(Some(_)) => {
                        let frame = buf.trim_end_matches(['\r', '\n']);
                        if frame.is_empty() {
                            continue;
                        }
                        if is_matching_cancel_notification(frame, &wait_request_id) {
                            disconnect_watch.cancel();
                            break;
                        }
                        if queued.len() < MAX_QUEUED_FRAMES {
                            queued.push_back(frame.to_owned());
                        }
                    }
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                                | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => {
                        peer_closed = true;
                        disconnect_watch.cancel();
                        break;
                    }
                }
            }
            let _ = reader
                .get_ref()
                .set_read_timeout(Some(Duration::from_secs(35)));
            (reader, queued, peer_closed)
        });

    match watcher {
        Ok(handle) => {
            let reply = server.handle_with_disconnect(trimmed.as_bytes(), conn_disconnect);
            done.store(true, Ordering::Release);
            let (reader_back, queued_back, closed) = handle
                .join()
                .expect("sage-agents-mcp-watch thread panicked");
            *pending_frames = queued_back;
            (reply, reader_back, closed)
        }
        Err(_) => unreachable!("failed to spawn wait watcher"),
    }
}

pub fn run_agents_mcp_bridge_if_requested() {
    if !std::env::args().any(|arg| arg == AGENTS_MCP_BRIDGE_ARG) {
        return;
    }
    let code = run_bridge_inner().map_or(1, |_| 0);
    std::process::exit(code);
}

fn run_bridge_inner() -> std::io::Result<()> {
    let addr = std::env::var(AGENTS_MCP_ADDR_ENV)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing addr"))?;
    let token = std::env::var(AGENTS_MCP_TOKEN_ENV)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing token"))?;
    let mut tcp_write = TcpStream::connect(addr)?;
    tcp_write.write_all(token.as_bytes())?;
    tcp_write.write_all(b"\n")?;
    tcp_write.flush()?;
    let tcp_read = tcp_write.try_clone()?;

    let reader_thread = std::thread::spawn(move || {
        let mut reader = BufReader::new(tcp_read);
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        let mut line = String::new();
        while matches!(read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES), Ok(Some(n)) if n > 0)
        {
            if out.write_all(line.as_bytes()).is_err() || out.flush().is_err() {
                break;
            }
        }
    });

    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut line = String::new();
    while matches!(read_bounded_line(&mut input, &mut line, MAX_LINE_BYTES)?, Some(n) if n > 0) {
        tcp_write.write_all(line.as_bytes())?;
        tcp_write.flush()?;
    }
    let _ = tcp_write.shutdown(std::net::Shutdown::Write);
    let _ = reader_thread.join();
    Ok(())
}
