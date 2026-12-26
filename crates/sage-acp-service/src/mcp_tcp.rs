use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use sage_acp_core::{McpEnv, McpServerDescriptor};
use sha2::{Digest, Sha256};

use crate::artifacts_mcp::ARTIFACTS_MCP_BRIDGE;
use crate::delegation::mcp_transport::AGENTS_MCP_BRIDGE;

const MAX_AUTH_LINE_BYTES: usize = 256;
const AUTH_READ_TIMEOUT: Duration = Duration::from_secs(2);

fn ct_eq_digest(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&lhs, &rhs) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(lhs ^ rhs);
    }
    std::hint::black_box(diff) == 0
}

/// How an agent process reaches one of Sage's local tool servers.
pub struct McpBridge {
    pub(crate) name: &'static str,
    pub(crate) argument: &'static str,
    pub(crate) addr_env: &'static str,
    pub(crate) token_env: &'static str,
    pub(crate) max_line_bytes: usize,
    pub(crate) max_connections: usize,
    /// Set for a listener that ends with its session instead of with its stop handle.
    pub(crate) idle_timeout: Option<Duration>,
}

pub struct LoopbackMcpListener {
    listener: TcpListener,
    bridge: &'static McpBridge,
    addr: String,
    token: String,
    stop: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct McpStopHandle {
    addr: String,
    stop: Arc<AtomicBool>,
}

impl McpStopHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.addr);
    }
}

impl LoopbackMcpListener {
    pub fn bind(bridge: &'static McpBridge) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(bridge.idle_timeout.is_some())?;
        Ok(Self {
            addr: listener.local_addr()?.to_string(),
            token: format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            ),
            stop: Arc::default(),
            listener,
            bridge,
        })
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn stop_handle(&self) -> McpStopHandle {
        McpStopHandle {
            addr: self.addr.clone(),
            stop: Arc::clone(&self.stop),
        }
    }

    pub fn descriptor(&self, command: String) -> McpServerDescriptor {
        McpServerDescriptor::Stdio {
            name: self.bridge.name.to_owned(),
            command,
            args: vec![self.bridge.argument.to_owned()],
            env: vec![
                McpEnv::new(self.bridge.addr_env.to_owned(), self.addr.clone()),
                McpEnv::new(self.bridge.token_env.to_owned(), self.token.clone()),
            ],
        }
    }

    /// Runs each admitted connection on its own thread until it is stopped or `is_alive` says so.
    pub(crate) fn serve(
        self,
        is_alive: impl Fn() -> bool,
        connection: impl Fn(BufReader<TcpStream>, TcpStream, &AtomicBool) + Send + Sync + 'static,
    ) {
        let digest: [u8; 32] = Sha256::digest(self.token.as_bytes()).into();
        let idle_timeout = self.bridge.idle_timeout;
        let connection = Arc::new(connection);
        let goes_on = || !self.stop.load(Ordering::Acquire) && is_alive();
        while goes_on() {
            let stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                Err(_) => break,
            };
            if !goes_on() {
                break;
            }
            if Arc::strong_count(&connection) > self.bridge.max_connections {
                continue;
            }
            let (connection, stop) = (Arc::clone(&connection), Arc::clone(&self.stop));
            let _ = std::thread::Builder::new()
                .name(format!("{}-mcp-conn", self.bridge.name))
                .spawn(move || {
                    if let Some((reader, writer)) =
                        authenticate_connection(stream, digest, idle_timeout)
                    {
                        connection(reader, writer, &stop);
                    }
                });
        }
    }
}

pub(crate) fn write_line(writer: &mut TcpStream, line: &[u8]) -> io::Result<()> {
    writer.write_all(line)?;
    writer.write_all(b"\n")?;
    writer.flush()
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
fn authenticate_connection(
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

/// Turns this process into the bridge an agent started, if its arguments ask for one.
pub fn run_mcp_bridge_if_requested() {
    let bridges = [&AGENTS_MCP_BRIDGE, &ARTIFACTS_MCP_BRIDGE];
    if let Some(bridge) = bridges
        .into_iter()
        .find(|bridge| std::env::args().any(|arg| arg == bridge.argument))
    {
        std::process::exit(run_stdio_tcp_bridge(bridge).map_or(1, |()| 0));
    }
}

fn run_stdio_tcp_bridge(bridge: &'static McpBridge) -> io::Result<()> {
    let env = |name| std::env::var(name).map_err(io::Error::other);
    let (addr, token) = (env(bridge.addr_env)?, env(bridge.token_env)?);
    let mut tcp_write = TcpStream::connect(addr)?;
    write_line(&mut tcp_write, token.as_bytes())?;
    let mut tcp_read = BufReader::new(tcp_write.try_clone()?);
    let max_line_bytes = bridge.max_line_bytes;
    let reader_thread = std::thread::spawn(move || {
        copy_lines(&mut tcp_read, &mut io::stdout().lock(), max_line_bytes)
    });
    copy_lines(&mut io::stdin().lock(), &mut tcp_write, max_line_bytes)?;
    let _ = tcp_write.shutdown(Shutdown::Write);
    let _ = reader_thread.join();
    Ok(())
}

fn copy_lines(from: &mut impl BufRead, to: &mut impl Write, limit: usize) -> io::Result<()> {
    let mut line = String::new();
    while read_bounded_line(from, &mut line, limit)?.is_some_and(|length| length > 0) {
        to.write_all(line.as_bytes())?;
        to.flush()?;
    }
    Ok(())
}
