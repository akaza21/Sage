use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use sage_acp_core::McpAdmission;
use sage_browser::{
    BrowserCapability, BrowserFailure, BrowserMcpError, BrowserMcpServer, BrowserMcpSessionState,
    BrowserMcpTcpHost, BrowserRequest, BrowserResult,
};
use serde_json::{Value, json};

struct EchoBrowser;
impl BrowserCapability for EchoBrowser {
    fn perform(&mut self, _: &BrowserRequest) -> Result<BrowserResult, BrowserFailure> {
        Ok(BrowserResult::OpenTab { tab_id: 1 })
    }
}

#[test]
fn browser_mcp_tcp_handshake_and_security_rejection_contracts() {
    let host = BrowserMcpTcpHost::bind().expect("bind tcp host");
    let session_id = "sess-tcp-1";
    let (mut server, token) =
        BrowserMcpServer::issue_for_session(EchoBrowser, session_id.into(), 1000);
    let env = host.child_environment(session_id, token);
    assert_eq!(env[0].0, "SAGE_BROWSER_MCP_ADDR");
    assert_eq!(env[1].0, "SAGE_BROWSER_MCP_HOST_PID");
    assert_eq!(env[2].0, "SAGE_BROWSER_MCP_SESSION");
    assert_eq!(env[3].0, "SAGE_BROWSER_MCP_TOKEN");
    assert_eq!(env[3].1.len(), 64);

    let admission = McpAdmission::browser_stdio("/usr/bin/sage-host".into(), env.clone())
        .expect("browser_stdio admission");
    assert_eq!(admission.wire()[0]["name"], "sage-browser");

    let addr = env[0].1.clone();
    let valid_token = env[3].1.clone();
    let live = Arc::new(AtomicBool::new(true));
    let live_srv = Arc::clone(&live);
    let handle = std::thread::spawn(move || {
        host.serve(&mut server, session_id, move || {
            if live_srv.load(Ordering::Acquire) {
                BrowserMcpSessionState::Live
            } else {
                BrowserMcpSessionState::Ended
            }
        })
    });

    // Spurious connect+EOF probes before auth must not terminate serve or exhaust auth failures.
    for _ in 0..6 {
        let probe = TcpStream::connect(&addr).expect("connect spurious probe");
        drop(probe);
    }

    // Wrong token and wrong session must be rejected without receiving OK.
    for (label, hello) in [
        (
            "wrong_token",
            json!({"session_id": session_id, "token": "0".repeat(64)}),
        ),
        (
            "wrong_session",
            json!({"session_id": "other-session", "token": valid_token}),
        ),
    ] {
        let mut bad = TcpStream::connect(&addr).expect("connect bad client");
        bad.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        writeln!(bad, "{hello}").unwrap();
        bad.flush().unwrap();
        let mut line = String::new();
        let n = BufReader::new(bad).read_line(&mut line).unwrap_or(0);
        assert_ne!(
            line.trim(),
            "OK",
            "{label} must not succeed (read {n} bytes)"
        );
    }

    // Valid token authenticates and serves initialize + tools/call.
    let mut client = TcpStream::connect(&addr).expect("connect valid client");
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    writeln!(
        client,
        "{}",
        json!({"session_id": session_id, "token": valid_token})
    )
    .unwrap();
    client.flush().unwrap();
    let mut reader = BufReader::new(client.try_clone().unwrap());
    let mut ack = String::new();
    reader.read_line(&mut ack).unwrap();
    assert_eq!(ack.trim(), "OK");

    writeln!(
        client,
        "{}",
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25"}})
    )
    .unwrap();
    client.flush().unwrap();
    let mut init_line = String::new();
    reader.read_line(&mut init_line).unwrap();
    let init: Value = serde_json::from_str(&init_line).unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "sage-browser");

    // Oversized frame (> BROWSER_LIMITS.request_bytes) is rejected with Capacity.
    let oversized = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\",\"pad\":\"{}\"}}\n",
        "x".repeat(sage_core::limits::BROWSER_LIMITS.request_bytes + 64)
    );
    let _ = client.write_all(oversized.as_bytes());
    let _ = client.flush();
    let res = handle.join().expect("server thread");
    assert_eq!(res, Err(BrowserMcpError::Capacity));
}
