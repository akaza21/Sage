use std::io::{BufReader, Write};
use std::net::{Shutdown, TcpStream};

use serde_json::{Value, json};

use super::{MAX_LINE_BYTES, read_bounded_line};
use crate::delegation::{AGENTS_MCP_ADDR_ENV, AGENTS_MCP_BRIDGE_ARG, AGENTS_MCP_TOKEN_ENV};

pub(super) fn jsonrpc_error_frame(id: &Value, code: i32, message: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    }))
    .unwrap_or_default()
}

pub(super) fn parse_request_id(trimmed: &str) -> Option<Value> {
    let val = serde_json::from_str::<Value>(trimmed).ok()?;
    let id = val.get("id")?;
    (id.is_string() || id.is_number()).then(|| id.clone())
}

pub(super) fn parse_wait_subthread_request_id(trimmed: &str) -> Option<Value> {
    let val = serde_json::from_str::<Value>(trimmed).ok()?;
    if val.get("method").and_then(Value::as_str) == Some("tools/call")
        && val
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            == Some("sage_wait_subthread")
    {
        return val.get("id").cloned();
    }
    None
}

pub(super) fn is_cancel_notification(trimmed: &str) -> bool {
    serde_json::from_str::<Value>(trimmed)
        .ok()
        .is_some_and(|v| v.get("method").and_then(Value::as_str) == Some("notifications/cancelled"))
}

pub(super) fn is_matching_cancel_notification(trimmed: &str, wait_request_id: &Value) -> bool {
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return false;
    };
    if val.get("method").and_then(Value::as_str) != Some("notifications/cancelled") {
        return false;
    }
    match val.get("params").and_then(|p| p.get("requestId")) {
        None | Some(Value::Null) => true,
        Some(id) => id == wait_request_id,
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
    let _ = tcp_write.shutdown(Shutdown::Write);
    let _ = reader_thread.join();
    Ok(())
}
