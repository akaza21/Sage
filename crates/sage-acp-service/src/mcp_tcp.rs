use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use sage_core::sync::lock;
use sha2::{Digest, Sha256};

mod stop;
pub(crate) use stop::LoopbackMcpStopHandle;
use stop::{ActiveConnectionGuard, ActiveListenerGuard, ServeExitGuard, take_finished_threads};
pub use stop::{McpTransportStats, mcp_transport_stats};

const MAX_AUTH_LINE_BYTES: usize = 256;
const AUTH_READ_TIMEOUT: Duration = Duration::from_secs(2);
const LEGACY_POLL_INTERVAL: Duration = Duration::from_millis(50);

fn ct_eq_digest(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&lhs, &rhs) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(lhs ^ rhs);
    }
    std::hint::black_box(diff) == 0
}

pub(crate) struct LoopbackMcpListener {
    listener: TcpListener,
    sock_addr: SocketAddr,
    pub(crate) addr: String,
    pub(crate) token: String,
    pub(crate) token_digest: [u8; 32],
    _active_guard: ActiveListenerGuard,
}

impl LoopbackMcpListener {
    pub(crate) fn bind(nonblocking: bool) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        if nonblocking {
            listener.set_nonblocking(true)?;
        }
        let sock_addr = listener.local_addr()?;
        let addr = sock_addr.to_string();
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let token_digest = Sha256::digest(token.as_bytes()).into();
        Ok(Self {
            listener,
            sock_addr,
            addr,
            token,
            token_digest,
            _active_guard: ActiveListenerGuard::acquire(),
        })
    }

    pub(crate) fn stop_handle(
        &self,
        stop: Arc<AtomicBool>,
        on_stop: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> LoopbackMcpStopHandle {
        LoopbackMcpStopHandle::new(self.sock_addr, stop, on_stop)
    }

    /// Runs each connection on its own tracked thread until `stop_handle` or `is_alive` says stop.
    /// Drops the listening socket, shuts down all active sockets, and joins connection threads
    /// before returning.
    pub(crate) fn serve_with_handle<Connection: FnOnce() + Send + 'static>(
        self,
        thread_name: &str,
        max_connections: usize,
        stop_handle: LoopbackMcpStopHandle,
        is_alive: impl Fn() -> bool,
        connection: impl Fn(TcpStream) -> Connection,
    ) {
        stop_handle.mark_spawned();
        let _exit_guard = ServeExitGuard {
            handle: stop_handle.clone(),
        };
        let LoopbackMcpListener {
            listener,
            _active_guard,
            ..
        } = self;
        let active = Arc::new(AtomicUsize::new(0));
        let next_conn_id = AtomicU64::new(1);
        while !stop_handle.is_stopped() && is_alive() {
            let stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(LEGACY_POLL_INTERVAL);
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if stop_handle.is_stopped() || !is_alive() {
                let _ = stream.shutdown(Shutdown::Both);
                break;
            }
            let conn_id = next_conn_id.fetch_add(1, Ordering::Relaxed);
            let Some(guard) = ActiveConnectionGuard::try_acquire(
                &active,
                max_connections,
                conn_id,
                Arc::clone(&stop_handle.state),
            ) else {
                let _ = stream.shutdown(Shutdown::Both);
                continue;
            };
            let Ok(tracked_clone) = stream.try_clone() else {
                let _ = stream.shutdown(Shutdown::Both);
                continue;
            };
            let finished = {
                let mut state = lock(&stop_handle.state);
                if state.stopped {
                    let _ = stream.shutdown(Shutdown::Both);
                    break;
                }
                state.streams.insert(conn_id, tracked_clone);
                take_finished_threads(&mut state.threads)
            };
            for handle in finished {
                let _ = handle.join();
            }
            let run = connection(stream);
            if let Ok(handle) = std::thread::Builder::new()
                .name(thread_name.to_owned())
                .spawn(move || {
                    let _guard = guard;
                    run();
                })
            {
                lock(&stop_handle.state).threads.push(handle);
            }
        }
        drop(listener);
        drop(_active_guard);
    }

    /// Backwards-compatible non-blocking serve path for callers without a stop handle.
    pub(crate) fn serve<Connection: FnOnce() + Send + 'static>(
        self,
        thread_name: &str,
        max_connections: usize,
        stop: Arc<AtomicBool>,
        is_alive: impl Fn() -> bool,
        connection: impl Fn(TcpStream) -> Connection,
    ) {
        let _ = self.listener.set_nonblocking(true);
        let handle = self.stop_handle(stop, None);
        self.serve_with_handle(thread_name, max_connections, handle, is_alive, connection);
    }

    pub(crate) fn child_env(&self, addr_env: &str, token_env: &str) -> Vec<(String, String)> {
        vec![
            (addr_env.to_owned(), self.addr.clone()),
            (token_env.to_owned(), self.token.clone()),
        ]
    }
}

pub(crate) fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut String,
    limit: usize,
) -> io::Result<Option<usize>> {
    buf.clear();
    let mut total = 0usize;
    loop {
        let remaining = (limit + 1).saturating_sub(total);
        if remaining == 0 {
            return Ok(None);
        }
        match reader.take(remaining as u64).read_line(buf) {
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
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

fn read_auth_line_with_deadline(
    reader: &mut BufReader<TcpStream>,
    limit: usize,
    deadline: Instant,
) -> io::Result<Option<String>> {
    let mut bytes = Vec::with_capacity(limit.min(128));
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining < Duration::from_millis(1) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "auth deadline"));
        }
        reader.get_ref().set_read_timeout(Some(remaining))?;
        let avail = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if avail.is_empty() {
            return Ok((!bytes.is_empty())
                .then(|| String::from_utf8(bytes).ok())
                .flatten());
        }
        let (used, done) = avail
            .iter()
            .position(|&b| b == b'\n')
            .map_or((avail.len(), false), |i| (i + 1, true));
        if bytes.len() + used > limit {
            reader.consume(used);
            return Ok(None);
        }
        bytes.extend_from_slice(&avail[..used]);
        reader.consume(used);
        if done {
            return Ok(String::from_utf8(bytes).ok());
        }
    }
}

/// Switches `stream` to blocking mode, enforces a total `AUTH_READ_TIMEOUT` (2 s) handshake
/// deadline while reading the bounded bearer token line (`MAX_AUTH_LINE_BYTES`), verifies
/// SHA-256 in constant time, sets `post_auth_timeout`, and returns `(reader, writer)`.
pub(crate) fn authenticate_connection(
    stream: TcpStream,
    expected_digest: [u8; 32],
    post_auth_timeout: Option<Duration>,
) -> Option<(BufReader<TcpStream>, TcpStream)> {
    stream.set_nonblocking(false).ok()?;
    let writer = stream.try_clone().ok()?;
    let mut reader = BufReader::new(stream);
    let deadline = Instant::now() + AUTH_READ_TIMEOUT;
    let auth_line =
        read_auth_line_with_deadline(&mut reader, MAX_AUTH_LINE_BYTES, deadline).ok()??;
    let got: [u8; 32] = Sha256::digest(auth_line.trim_end_matches(['\r', '\n']).as_bytes()).into();
    if !ct_eq_digest(&got, &expected_digest) {
        return None;
    }
    reader.get_ref().set_read_timeout(post_auth_timeout).ok()?;
    Some((reader, writer))
}

pub(crate) fn run_stdio_tcp_bridge_if_requested(
    bridge_arg: &str,
    addr_env: &str,
    token_env: &str,
    max_line_bytes: usize,
) {
    if !std::env::args().any(|arg| arg == bridge_arg) {
        return;
    }
    let code = run_stdio_tcp_bridge(addr_env, token_env, max_line_bytes).map_or(1, |_| 0);
    std::process::exit(code);
}

fn run_stdio_tcp_bridge(addr_env: &str, token_env: &str, max_line_bytes: usize) -> io::Result<()> {
    let addr = std::env::var(addr_env)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "missing addr"))?;
    let token = std::env::var(token_env)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "missing token"))?;
    let mut tcp_write = TcpStream::connect(addr)?;
    tcp_write.write_all(token.as_bytes())?;
    tcp_write.write_all(b"\n")?;
    tcp_write.flush()?;
    let tcp_read = tcp_write.try_clone()?;

    let reader_thread = std::thread::spawn(move || {
        let mut reader = BufReader::new(tcp_read);
        let stdout = io::stdout();
        let mut out = stdout.lock();
        let mut line = String::new();
        while matches!(read_bounded_line(&mut reader, &mut line, max_line_bytes), Ok(Some(n)) if n > 0)
        {
            if out.write_all(line.as_bytes()).is_err() || out.flush().is_err() {
                break;
            }
        }
    });

    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut line = String::new();
    while matches!(read_bounded_line(&mut input, &mut line, max_line_bytes)?, Some(n) if n > 0) {
        tcp_write.write_all(line.as_bytes())?;
        tcp_write.flush()?;
    }
    let _ = tcp_write.shutdown(Shutdown::Write);
    let _ = reader_thread.join();
    Ok(())
}
