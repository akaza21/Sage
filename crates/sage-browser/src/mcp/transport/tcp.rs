use super::{
    BrowserMcpError, BrowserMcpServer, BrowserMcpSessionState, BrowserMcpToken, Handshake,
    MessagePipe, NO_REPLY, now_ms, relay_stdio,
};
use crate::BrowserCapability;
use crate::mcp::MAX_SESSION_CONNECTIONS;
use sage_core::limits::BROWSER_LIMITS;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

pub(super) const ENV_ADDR: &str = "SAGE_BROWSER_MCP_ADDR";
const ENV_PID: &str = "SAGE_BROWSER_MCP_HOST_PID";
const ENV_SESSION: &str = "SAGE_BROWSER_MCP_SESSION";
const ENV_TOKEN: &str = "SAGE_BROWSER_MCP_TOKEN";

const MAX_AUTH_FAILURES: u8 = 4;
const HELLO_TIMEOUT: Duration = Duration::from_secs(2);
const PENDING_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_READ_TIMEOUT: Duration = Duration::from_millis(50);
const IDLE_MIN_MS: u64 = 10;
const IDLE_MAX_MS: u64 = 200;

pub struct BrowserMcpTcpHost {
    listener: TcpListener,
    addr: String,
}

impl BrowserMcpTcpHost {
    pub fn bind() -> Result<Self, BrowserMcpError> {
        let listener =
            TcpListener::bind("127.0.0.1:0").map_err(|_| BrowserMcpError::Unavailable)?;
        listener
            .set_nonblocking(true)
            .map_err(|_| BrowserMcpError::Unavailable)?;
        let addr = listener
            .local_addr()
            .map_err(|_| BrowserMcpError::Unavailable)?
            .to_string();
        Ok(Self { listener, addr })
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    pub fn child_environment(
        &self,
        session_id: &str,
        token: BrowserMcpToken,
    ) -> [(String, String); 4] {
        [
            (ENV_ADDR.into(), self.addr.clone()),
            (ENV_PID.into(), std::process::id().to_string()),
            (ENV_SESSION.into(), session_id.into()),
            (ENV_TOKEN.into(), token.into_env_value()),
        ]
    }

    pub fn serve<P: BrowserCapability>(
        self,
        server: &mut BrowserMcpServer<P>,
        session_id: &str,
        session_state: impl Fn() -> BrowserMcpSessionState,
    ) -> Result<(), BrowserMcpError> {
        let mut failed_auth = 0_u8;
        let first = loop {
            let stream = accept_when_live(&self.listener, &session_state)?;
            let mut pipe = TcpPipe::from_stream(stream, Some(POLL_READ_TIMEOUT))?;
            match read_and_authenticate(&mut pipe, server, session_id, false, &session_state) {
                Ok(()) => {
                    pipe.write(b"OK")?;
                    break pipe;
                }
                Err(BrowserMcpError::Unauthorized) => {
                    failed_auth += 1;
                    if failed_auth >= MAX_AUTH_FAILURES {
                        return Err(BrowserMcpError::Unauthorized);
                    }
                }
                Err(err) => return Err(err),
            }
        };

        let mut active = Some(first);
        let mut accepted = 1_u8;
        let mut idle_ms = IDLE_MIN_MS;
        loop {
            ensure_live(&session_state)?;
            if server.supports_reconnect()
                && accepted < MAX_SESSION_CONNECTIONS
                && failed_auth < MAX_AUTH_FAILURES
            {
                match self.listener.accept() {
                    Ok((stream, _)) => {
                        if let Ok(mut candidate) =
                            TcpPipe::from_stream(stream, Some(POLL_READ_TIMEOUT))
                        {
                            if read_and_authenticate(
                                &mut candidate,
                                server,
                                session_id,
                                true,
                                &session_state,
                            )
                            .is_ok()
                                && candidate.write(b"OK").is_ok()
                            {
                                active = Some(candidate);
                                accepted += 1;
                                idle_ms = IDLE_MIN_MS;
                            } else {
                                failed_auth += 1;
                            }
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                    Err(_) => {}
                }
            }

            let Some(pipe) = active.as_mut() else {
                if !server.supports_reconnect() {
                    return Err(BrowserMcpError::Unavailable);
                }
                std::thread::sleep(Duration::from_millis(idle_ms));
                idle_ms = next_backoff(idle_ms);
                continue;
            };
            idle_ms = IDLE_MIN_MS;
            let frame = match pipe.read_once(server.max_request_bytes()) {
                Ok(Some(frame)) => frame,
                Ok(None) => continue,
                Err(BrowserMcpError::Unavailable) => {
                    if !server.supports_reconnect() {
                        return Ok(());
                    }
                    active = None;
                    continue;
                }
                Err(err) => return Err(err),
            };
            ensure_live(&session_state)?;
            let response = server.handle(&frame)?;
            ensure_live(&session_state)?;
            let payload = if response.is_empty() {
                NO_REPLY
            } else {
                &response
            };
            if pipe.write(payload).is_err() {
                if !server.supports_reconnect() {
                    return Ok(());
                }
                active = None;
            }
        }
    }
}

pub(super) fn run_stdio_helper() -> Result<(), BrowserMcpError> {
    let addr = std::env::var(ENV_ADDR).map_err(|_| BrowserMcpError::Unauthorized)?;
    let pid = std::env::var(ENV_PID)
        .map_err(|_| BrowserMcpError::Unauthorized)?
        .parse::<u32>()
        .map_err(|_| BrowserMcpError::Unauthorized)?;
    let session = std::env::var(ENV_SESSION).map_err(|_| BrowserMcpError::Unauthorized)?;
    let token = BrowserMcpToken::from_env_value(
        std::env::var(ENV_TOKEN).map_err(|_| BrowserMcpError::Unauthorized)?,
    )?;
    let stream = TcpStream::connect(&addr).map_err(|_| BrowserMcpError::Unavailable)?;
    let mut pipe = TcpPipe::from_stream(stream, None)?;
    spawn_parent_watch(pid);
    relay_stdio(
        &mut pipe,
        &mut BufReader::new(io::stdin().lock()),
        &mut BufWriter::new(io::stdout().lock()),
        &session,
        token,
    )
}

fn spawn_parent_watch(pid: u32) {
    let _ = std::thread::Builder::new()
        .name("sage-browser-mcp-watch".into())
        .spawn(move || {
            #[cfg(windows)]
            {
                use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
                use windows_sys::Win32::System::Threading::{
                    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
                };
                // SAFETY: `OpenProcess` with `PROCESS_SYNCHRONIZE` returns null or a valid waitable handle.
                let parent = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
                if !parent.is_null() {
                    // SAFETY: `parent` is a valid synchronization handle owned by this thread.
                    while unsafe { WaitForSingleObject(parent, 500) } != WAIT_OBJECT_0 {}
                    // SAFETY: `parent` is closed once before process exit.
                    unsafe { CloseHandle(parent) };
                    std::process::exit(1);
                }
            }
            #[cfg(unix)]
            {
                if let Ok(raw_pid) = libc::pid_t::try_from(pid)
                    && raw_pid > 0
                {
                    loop {
                        std::thread::sleep(Duration::from_millis(500));
                        // SAFETY: `kill(pid, 0)` checks process existence without sending a signal.
                        let alive = unsafe { libc::kill(raw_pid, 0) } == 0
                            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                        if !alive {
                            std::process::exit(1);
                        }
                    }
                }
            }
            #[cfg(not(any(windows, unix)))]
            let _ = pid;
        });
}

fn accept_when_live(
    listener: &TcpListener,
    session_state: &impl Fn() -> BrowserMcpSessionState,
) -> Result<TcpStream, BrowserMcpError> {
    let pending_deadline = Instant::now() + PENDING_TIMEOUT;
    let mut idle_ms = IDLE_MIN_MS;
    loop {
        match session_state() {
            BrowserMcpSessionState::Pending if Instant::now() < pending_deadline => {
                std::thread::sleep(Duration::from_millis(idle_ms));
                idle_ms = next_backoff(idle_ms);
                continue;
            }
            BrowserMcpSessionState::Pending | BrowserMcpSessionState::Ended => {
                return Err(BrowserMcpError::Unavailable);
            }
            BrowserMcpSessionState::Live => {}
        }
        match listener.accept() {
            Ok((stream, _)) => {
                ensure_live(session_state)?;
                return Ok(stream);
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(idle_ms));
                idle_ms = next_backoff(idle_ms);
            }
            Err(_) => return Err(BrowserMcpError::Unavailable),
        }
    }
}

fn read_and_authenticate<P: BrowserCapability>(
    pipe: &mut TcpPipe,
    server: &mut BrowserMcpServer<P>,
    session_id: &str,
    reconnect: bool,
    session_state: &impl Fn() -> BrowserMcpSessionState,
) -> Result<(), BrowserMcpError> {
    let deadline = Instant::now() + HELLO_TIMEOUT;
    let limit = handshake_limit();
    let bytes = loop {
        ensure_live(session_state)?;
        if Instant::now() >= deadline {
            return Err(BrowserMcpError::Unauthorized);
        }
        if let Some(frame) = pipe.read_once(limit)? {
            break frame;
        }
    };
    let hello: Handshake =
        serde_json::from_slice(&bytes).map_err(|_| BrowserMcpError::Unauthorized)?;
    if hello.session_id != session_id {
        return Err(BrowserMcpError::Unauthorized);
    }
    ensure_live(session_state)?;
    let token = BrowserMcpToken::from_env_value(hello.token)?;
    if reconnect {
        server.reconnect(&token, &hello.session_id)
    } else {
        server.connect(&token, &hello.session_id, now_ms()?)
    }
}

fn ensure_live(session_state: &impl Fn() -> BrowserMcpSessionState) -> Result<(), BrowserMcpError> {
    (session_state() == BrowserMcpSessionState::Live)
        .then_some(())
        .ok_or(BrowserMcpError::Unavailable)
}

fn handshake_limit() -> usize {
    64 + BROWSER_LIMITS.session_id_bytes + 128
}

fn next_backoff(current_ms: u64) -> u64 {
    (current_ms.saturating_mul(2)).clamp(IDLE_MIN_MS, IDLE_MAX_MS)
}

struct TcpPipe {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl TcpPipe {
    fn from_stream(
        stream: TcpStream,
        read_timeout: Option<Duration>,
    ) -> Result<Self, BrowserMcpError> {
        stream
            .set_nonblocking(false)
            .map_err(|_| BrowserMcpError::Unavailable)?;
        stream
            .set_read_timeout(read_timeout)
            .map_err(|_| BrowserMcpError::Unavailable)?;
        let _ = stream.set_nodelay(true);
        Ok(Self {
            stream,
            buf: Vec::new(),
        })
    }

    fn read_once(&mut self, maximum: usize) -> Result<Option<Vec<u8>>, BrowserMcpError> {
        if let Some(line) = take_complete_line(&mut self.buf, maximum)? {
            return Ok(Some(line));
        }
        let mut chunk = [0_u8; 4096];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    if self.buf.is_empty() {
                        return Err(BrowserMcpError::Unavailable);
                    }
                    if self.buf.len() > maximum {
                        return Err(BrowserMcpError::Capacity);
                    }
                    let mut line = std::mem::take(&mut self.buf);
                    if line.ends_with(b"\r") {
                        line.pop();
                    }
                    return Ok(Some(line));
                }
                Ok(n) => {
                    let allowed = maximum.saturating_add(1);
                    if let Some(pos) = chunk[..n].iter().position(|&b| b == b'\n') {
                        if self.buf.len().saturating_add(pos) > maximum {
                            return Err(BrowserMcpError::Capacity);
                        }
                        self.buf.extend_from_slice(&chunk[..n]);
                        return take_complete_line(&mut self.buf, maximum);
                    }
                    if self.buf.len().saturating_add(n) > allowed {
                        return Err(BrowserMcpError::Capacity);
                    }
                    self.buf.extend_from_slice(&chunk[..n]);
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(BrowserMcpError::Unavailable),
            }
        }
    }
}

impl MessagePipe for TcpPipe {
    fn read(&mut self, maximum: usize) -> Result<Option<Vec<u8>>, BrowserMcpError> {
        self.read_once(maximum)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), BrowserMcpError> {
        let trimmed = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
        if bytes.is_empty() || trimmed.contains(&b'\n') {
            return Err(BrowserMcpError::Capacity);
        }
        self.stream
            .write_all(trimmed)
            .and_then(|_| self.stream.write_all(b"\n"))
            .and_then(|_| self.stream.flush())
            .map_err(|_| BrowserMcpError::Unavailable)
    }
}

fn take_complete_line(
    buf: &mut Vec<u8>,
    maximum: usize,
) -> Result<Option<Vec<u8>>, BrowserMcpError> {
    let Some(pos) = buf.iter().position(|&b| b == b'\n') else {
        if buf.len() > maximum {
            return Err(BrowserMcpError::Capacity);
        }
        return Ok(None);
    };
    let mut line: Vec<u8> = buf.drain(..=pos).collect();
    line.pop();
    if line.ends_with(b"\r") {
        line.pop();
    }
    if line.len() > maximum {
        return Err(BrowserMcpError::Capacity);
    }
    Ok(Some(line))
}
