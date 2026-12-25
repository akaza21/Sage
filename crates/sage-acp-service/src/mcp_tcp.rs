use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

const MAX_AUTH_LINE_BYTES: usize = 256;
const AUTH_READ_TIMEOUT: Duration = Duration::from_secs(2);

struct ActiveConnectionGuard {
    active: Arc<AtomicUsize>,
}

impl ActiveConnectionGuard {
    fn try_acquire(active: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        let mut cur = active.load(Ordering::Acquire);
        loop {
            if cur >= max {
                return None;
            }
            match active.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    return Some(Self {
                        active: Arc::clone(active),
                    });
                }
                Err(next) => cur = next,
            }
        }
    }
}

impl Drop for ActiveConnectionGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

fn ct_eq_digest(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&lhs, &rhs) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(lhs ^ rhs);
    }
    std::hint::black_box(diff) == 0
}

pub(crate) struct LoopbackMcpListener {
    listener: TcpListener,
    pub(crate) addr: String,
    pub(crate) token: String,
    pub(crate) token_digest: [u8; 32],
}

impl LoopbackMcpListener {
    pub(crate) fn bind(nonblocking: bool) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        if nonblocking {
            listener.set_nonblocking(true)?;
        }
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

    /// Runs each connection on its own thread until `is_alive` says stop.
    pub(crate) fn serve<Connection: FnOnce() + Send + 'static>(
        self,
        thread_name: &str,
        max_connections: usize,
        is_alive: impl Fn() -> bool,
        connection: impl Fn(TcpStream) -> Connection,
    ) {
        let active = Arc::new(AtomicUsize::new(0));
        while is_alive() {
            let stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                Err(_) => break,
            };
            if !is_alive() {
                break;
            }
            let Some(guard) = ActiveConnectionGuard::try_acquire(&active, max_connections) else {
                continue;
            };
            let run = connection(stream);
            let _ = std::thread::Builder::new()
                .name(thread_name.to_owned())
                .spawn(move || {
                    let _guard = guard;
                    run();
                });
        }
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
