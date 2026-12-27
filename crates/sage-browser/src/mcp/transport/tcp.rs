use super::tcp_pipe::{TcpPipe, spawn_parent_watch};
use super::{
    BrowserMcpError, BrowserMcpServer, BrowserMcpSessionState, BrowserMcpToken, Handshake,
    MessagePipe, NO_REPLY, now_ms, peer_owner, relay_stdio,
};
use crate::BrowserCapability;
use crate::mcp::MAX_SESSION_CONNECTIONS;
use sage_core::limits::BROWSER_LIMITS;
use std::io::{self, BufReader, BufWriter};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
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

enum HandshakeOutcome {
    Authenticated,
    Unauthorized,
    TransientPeer,
    Fatal(BrowserMcpError),
}

pub struct BrowserMcpTcpHost {
    listener: TcpListener,
    addr: String,
    local_port: u16,
}

impl BrowserMcpTcpHost {
    pub fn bind() -> Result<Self, BrowserMcpError> {
        let listener =
            TcpListener::bind("127.0.0.1:0").map_err(|_| BrowserMcpError::Unavailable)?;
        listener
            .set_nonblocking(true)
            .map_err(|_| BrowserMcpError::Unavailable)?;
        let local_addr = listener
            .local_addr()
            .map_err(|_| BrowserMcpError::Unavailable)?;
        Ok(Self {
            listener,
            addr: local_addr.to_string(),
            local_port: local_addr.port(),
        })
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
            let (stream, peer_addr) = accept_when_live(&self.listener, &session_state)?;
            if !is_verified_local_peer(peer_addr, self.local_port) {
                drop(stream);
                continue;
            }
            let Ok(mut pipe) = TcpPipe::from_stream(stream, Some(POLL_READ_TIMEOUT)) else {
                continue;
            };
            match read_and_authenticate(&mut pipe, server, session_id, false, &session_state) {
                HandshakeOutcome::Authenticated => {
                    pipe.write(b"OK")?;
                    break pipe;
                }
                HandshakeOutcome::Unauthorized => {
                    failed_auth += 1;
                    if failed_auth >= MAX_AUTH_FAILURES {
                        return Err(BrowserMcpError::Unauthorized);
                    }
                }
                HandshakeOutcome::TransientPeer => continue,
                HandshakeOutcome::Fatal(err) => return Err(err),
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
                    Ok((stream, peer_addr)) => {
                        if is_verified_local_peer(peer_addr, self.local_port)
                            && let Ok(mut candidate) =
                                TcpPipe::from_stream(stream, Some(POLL_READ_TIMEOUT))
                        {
                            match read_and_authenticate(
                                &mut candidate,
                                server,
                                session_id,
                                true,
                                &session_state,
                            ) {
                                HandshakeOutcome::Authenticated
                                    if candidate.write(b"OK").is_ok() =>
                                {
                                    active = Some(candidate);
                                    accepted += 1;
                                    idle_ms = IDLE_MIN_MS;
                                }
                                HandshakeOutcome::Unauthorized => failed_auth += 1,
                                _ => {}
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

fn is_verified_local_peer(peer_addr: SocketAddr, local_port: u16) -> bool {
    peer_addr.ip() == IpAddr::V4(Ipv4Addr::LOCALHOST)
        && peer_owner::verify_local_socket_owner(peer_addr.port(), local_port)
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

fn accept_when_live(
    listener: &TcpListener,
    session_state: &impl Fn() -> BrowserMcpSessionState,
) -> Result<(TcpStream, SocketAddr), BrowserMcpError> {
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
            Ok((stream, peer_addr)) => {
                ensure_live(session_state)?;
                return Ok((stream, peer_addr));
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
) -> HandshakeOutcome {
    let deadline = Instant::now() + HELLO_TIMEOUT;
    let limit = handshake_limit();
    let bytes = loop {
        if ensure_live(session_state).is_err() {
            return HandshakeOutcome::Fatal(BrowserMcpError::Unavailable);
        }
        if Instant::now() >= deadline {
            return HandshakeOutcome::TransientPeer;
        }
        match pipe.read_once(limit) {
            Ok(Some(frame)) => break frame,
            Ok(None) => continue,
            Err(BrowserMcpError::Unavailable | BrowserMcpError::Capacity) => {
                return HandshakeOutcome::TransientPeer;
            }
            Err(err) => return HandshakeOutcome::Fatal(err),
        }
    };
    let Ok(hello) = serde_json::from_slice::<Handshake>(&bytes) else {
        return HandshakeOutcome::Unauthorized;
    };
    if hello.session_id != session_id {
        return HandshakeOutcome::Unauthorized;
    }
    if ensure_live(session_state).is_err() {
        return HandshakeOutcome::Fatal(BrowserMcpError::Unavailable);
    }
    let Ok(token) = BrowserMcpToken::from_env_value(hello.token) else {
        return HandshakeOutcome::Unauthorized;
    };
    let res = if reconnect {
        server.reconnect(&token, &hello.session_id)
    } else {
        match now_ms() {
            Ok(ts) => server.connect(&token, &hello.session_id, ts),
            Err(err) => Err(err),
        }
    };
    match res {
        Ok(()) => HandshakeOutcome::Authenticated,
        Err(BrowserMcpError::Unauthorized) => HandshakeOutcome::Unauthorized,
        Err(err) => HandshakeOutcome::Fatal(err),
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
