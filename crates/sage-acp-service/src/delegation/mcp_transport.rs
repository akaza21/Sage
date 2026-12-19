use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::sync::Notify;

use super::mcp::{AgentsMcpServer, AgentsOrchestrationPort};
use super::{AGENTS_MCP_ADDR_ENV, AGENTS_MCP_BRIDGE_ARG, AGENTS_MCP_TOKEN_ENV};

const MAX_AUTH_LINE_BYTES: usize = 256;
const MAX_LINE_BYTES: usize = 131_072 + 1024;
const MAX_CONCURRENT_CONNECTIONS: usize = 8;

#[derive(Clone)]
pub struct AgentsMcpStopHandle {
    addr: String,
    stop: Arc<AtomicBool>,
    disconnect: Arc<Notify>,
}

impl AgentsMcpStopHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.disconnect.notify_waiters();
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
            disconnect: Arc::new(Notify::new()),
        }
    }

    pub fn child_env(&self) -> Vec<(String, String)> {
        vec![
            (AGENTS_MCP_ADDR_ENV.to_owned(), self.addr.clone()),
            (AGENTS_MCP_TOKEN_ENV.to_owned(), self.token.clone()),
        ]
    }

    pub fn serve<P: AgentsOrchestrationPort>(
        self,
        server: Arc<AgentsMcpServer<P>>,
        stop: Arc<AtomicBool>,
        is_alive: impl Fn() -> bool + Send + 'static,
    ) {
        let disconnect = Arc::new(Notify::new());
        self.serve_with_disconnect(server, stop, disconnect, is_alive);
    }

    pub fn serve_with_handle<P: AgentsOrchestrationPort>(
        self,
        server: Arc<AgentsMcpServer<P>>,
        stop_handle: AgentsMcpStopHandle,
        is_alive: impl Fn() -> bool + Send + 'static,
    ) {
        self.serve_with_disconnect(server, stop_handle.stop, stop_handle.disconnect, is_alive);
    }

    pub fn serve_with_disconnect<P: AgentsOrchestrationPort>(
        self,
        server: Arc<AgentsMcpServer<P>>,
        stop: Arc<AtomicBool>,
        disconnect: Arc<Notify>,
        is_alive: impl Fn() -> bool + Send + 'static,
    ) {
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
        disconnect.notify_waiters();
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
    disconnect: Arc<Notify>,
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
    let mut line = String::new();
    while !stop.load(Ordering::Acquire) {
        match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES) {
            Ok(Some(0)) | Ok(None) => break,
            Ok(Some(_)) => {
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(reply) = handle_frame_with_peer_watch(
                    reader.get_ref(),
                    &server,
                    trimmed,
                    &stop,
                    &disconnect,
                ) && (writer.write_all(&reply).is_err()
                    || writer.write_all(b"\n").is_err()
                    || writer.flush().is_err())
                {
                    break;
                }
            }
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
    }
}

fn handle_frame_with_peer_watch<P: AgentsOrchestrationPort>(
    stream: &TcpStream,
    server: &AgentsMcpServer<P>,
    trimmed: &str,
    stop: &Arc<AtomicBool>,
    host_disconnect: &Arc<Notify>,
) -> Option<Vec<u8>> {
    if !trimmed.contains("sage_wait_subthread") {
        return server.handle_with_disconnect(trimmed.as_bytes(), Arc::clone(host_disconnect));
    }
    let Ok(peer_watch) = stream.try_clone() else {
        return server.handle_with_disconnect(trimmed.as_bytes(), Arc::clone(host_disconnect));
    };
    let _ = peer_watch.set_read_timeout(Some(Duration::from_millis(25)));
    let conn_disconnect = Arc::new(Notify::new());
    let done = Arc::new(AtomicBool::new(false));
    let done_watch = Arc::clone(&done);
    let stop_watch = Arc::clone(stop);
    let disconnect_watch = Arc::clone(&conn_disconnect);
    let watcher = std::thread::Builder::new()
        .name("sage-agents-mcp-watch".into())
        .spawn(move || {
            let mut byte = [0u8; 1];
            while !done_watch.load(Ordering::Acquire) {
                if stop_watch.load(Ordering::Acquire) {
                    disconnect_watch.notify_waiters();
                    break;
                }
                match peer_watch.peek(&mut byte) {
                    Ok(0) => {
                        disconnect_watch.notify_waiters();
                        break;
                    }
                    Ok(_) => std::thread::sleep(Duration::from_millis(10)),
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                                | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => {
                        disconnect_watch.notify_waiters();
                        break;
                    }
                }
            }
        })
        .ok();
    let reply = server.handle_with_disconnect(trimmed.as_bytes(), conn_disconnect);
    done.store(true, Ordering::Release);
    if let Some(handle) = watcher {
        let _ = handle.join();
    }
    let _ = stream.set_read_timeout(Some(Duration::from_secs(35)));
    reply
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
