use super::*;
use crate::mcp::MAX_SESSION_CONNECTIONS;
use sage_core::limits::BROWSER_LIMITS;

const MAX_AUTH_FAILURES: u8 = 4;
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

struct Listener {
    pipe: Pipe,
    connected_since: Option<Instant>,
}

struct ConnectionBudget {
    accepted: u8,
    failed_auth: u8,
}

pub(super) fn serve<P: BrowserCapability>(
    host: BrowserMcpPipeHost,
    server: &mut BrowserMcpServer<P>,
    session_id: &str,
    session_state: impl Fn() -> BrowserMcpSessionState,
) -> Result<(), BrowserMcpError> {
    let started = Instant::now();
    let ended = |phase, status: &dyn std::fmt::Debug| {
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if session_state() == BrowserMcpSessionState::Ended {
            tracing::debug!(phase, elapsed_ms, ?status, "Sage browser MCP pipe ended");
        } else {
            tracing::warn!(phase, elapsed_ms, ?status, "Sage browser MCP pipe ended");
        }
    };
    accept(&host.pipe, &session_state).inspect_err(|error| ended("never_connected", error))?;
    let result = serve_connected(host, server, session_id, &session_state);
    ended("connected", &result.as_ref().err());
    result
}

fn serve_connected<P: BrowserCapability>(
    host: BrowserMcpPipeHost,
    server: &mut BrowserMcpServer<P>,
    session_id: &str,
    session_state: &impl Fn() -> BrowserMcpSessionState,
) -> Result<(), BrowserMcpError> {
    let mut first = host.pipe;
    let first_hello_deadline = Instant::now() + HELLO_TIMEOUT;
    let hello = loop {
        ensure_live(session_state)?;
        if Instant::now() >= first_hello_deadline {
            return Err(BrowserMcpError::Unavailable);
        }
        if let Some(hello) = first.read(handshake_limit())? {
            break hello;
        }
    };
    authenticate(server, session_id, &hello, false, session_state)?;
    first.write(b"OK")?;
    let mut active = Some(first);
    let mut budget = ConnectionBudget {
        accepted: 1,
        failed_auth: 0,
    };
    let mut listener = server
        .supports_reconnect()
        .then(|| new_listener(&host.name))
        .flatten();
    let mut reconnect_idle = Idle(PIPE_IDLE_MIN_MS);
    loop {
        ensure_live(session_state)?;
        poll_replacement(
            &host.name,
            &mut active,
            &mut listener,
            server,
            session_id,
            session_state,
            &mut budget,
        )?;
        let Some(pipe) = active.as_mut() else {
            if listener.is_none() {
                return Err(BrowserMcpError::Unavailable);
            }
            reconnect_idle.wait();
            continue;
        };
        reconnect_idle.reset();
        let frame = match pipe.read(server.max_request_bytes()) {
            Ok(Some(frame)) => frame,
            Ok(None) => continue,
            Err(BrowserMcpError::Unavailable) => {
                if listener.is_none() {
                    return Ok(());
                }
                active = None;
                continue;
            }
            Err(error) => return Err(error),
        };
        ensure_live(session_state)?;
        let response = server.handle(&frame)?;
        ensure_live(session_state)?;
        let replaced = poll_replacement(
            &host.name,
            &mut active,
            &mut listener,
            server,
            session_id,
            session_state,
            &mut budget,
        )?;
        if replaced || active.is_none() {
            continue;
        }
        let pipe = active.as_mut().ok_or(BrowserMcpError::Unavailable)?;
        if pipe
            .write(if response.is_empty() {
                super::super::NO_REPLY
            } else {
                &response
            })
            .is_err()
        {
            active = None;
        }
    }
}

fn poll_replacement<P: BrowserCapability>(
    name: &str,
    active: &mut Option<Pipe>,
    listener: &mut Option<Listener>,
    server: &mut BrowserMcpServer<P>,
    session_id: &str,
    session_state: &impl Fn() -> BrowserMcpSessionState,
    budget: &mut ConnectionBudget,
) -> Result<bool, BrowserMcpError> {
    let Some(candidate) = listener.as_mut() else {
        return Ok(false);
    };
    if candidate.connected_since.is_none() {
        if !candidate.pipe.connected()? {
            return Ok(false);
        }
        candidate.connected_since = Some(Instant::now());
    }
    let hello = match candidate.pipe.read(handshake_limit()) {
        Ok(Some(hello)) => hello,
        Ok(None)
            if candidate
                .connected_since
                .is_some_and(|since| since.elapsed() < HELLO_TIMEOUT) =>
        {
            return Ok(false);
        }
        Ok(None) | Err(_) => {
            refuse(name, listener, budget);
            return Ok(false);
        }
    };
    ensure_live(session_state)?;
    if authenticate(server, session_id, &hello, true, session_state).is_err() {
        refuse(name, listener, budget);
        return Ok(false);
    }
    let replacement = listener.take().ok_or(BrowserMcpError::Unavailable)?.pipe;
    *active = Some(replacement);
    budget.accepted += 1;
    ensure_live(session_state)?;
    if active
        .as_mut()
        .ok_or(BrowserMcpError::Unavailable)?
        .write(b"OK")
        .is_err()
    {
        *active = None;
    }
    if budget.accepted < MAX_SESSION_CONNECTIONS {
        *listener = new_listener(name);
    }
    Ok(true)
}

fn refuse(name: &str, listener: &mut Option<Listener>, budget: &mut ConnectionBudget) {
    *listener = None;
    budget.failed_auth += 1;
    if budget.failed_auth < MAX_AUTH_FAILURES {
        *listener = new_listener(name);
    }
}

fn new_listener(name: &str) -> Option<Listener> {
    let Ok(pipe) = create_pipe(name, 0) else {
        tracing::warn!(
            reason = %"ListenerUnavailable",
            "Sage browser MCP reconnect disabled"
        );
        return None;
    };
    Some(Listener {
        pipe,
        connected_since: None,
    })
}

fn authenticate<P: BrowserCapability>(
    server: &mut BrowserMcpServer<P>,
    session_id: &str,
    bytes: &[u8],
    reconnect: bool,
    session_state: &impl Fn() -> BrowserMcpSessionState,
) -> Result<(), BrowserMcpError> {
    let hello: super::super::Handshake =
        serde_json::from_slice(bytes).map_err(|_| BrowserMcpError::Unauthorized)?;
    if hello.session_id != session_id {
        return Err(BrowserMcpError::Unauthorized);
    }
    ensure_live(session_state)?;
    let token = BrowserMcpToken::from_env_value(hello.token)?;
    if reconnect {
        server.reconnect(&token, &hello.session_id)?;
    } else {
        server.connect(&token, &hello.session_id, super::super::now_ms()?)?;
    }
    Ok(())
}

fn handshake_limit() -> usize {
    64 + BROWSER_LIMITS.session_id_bytes + 128
}
