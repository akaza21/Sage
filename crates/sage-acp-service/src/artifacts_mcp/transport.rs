use std::io::Write;
use std::net::TcpStream;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use sage_acp_core::ARTIFACT_MCP_FRAME_BYTES;

use super::mcp::{ArtifactsMcpPort, ArtifactsMcpServer};
use super::{ARTIFACTS_MCP_ADDR_ENV, ARTIFACTS_MCP_BRIDGE_ARG, ARTIFACTS_MCP_TOKEN_ENV};
use crate::mcp_tcp::{
    ActiveConnectionGuard, LoopbackMcpListener, authenticate_connection, read_bounded_line,
    run_stdio_tcp_bridge_if_requested,
};

const MAX_CONCURRENT_CONNECTIONS: usize = 16;
const MAX_LINE_BYTES: usize = ARTIFACT_MCP_FRAME_BYTES + 1024;
const IDLE_READ_TIMEOUT: Duration = Duration::from_secs(35);

pub struct ArtifactsMcpTcpHost {
    listener: LoopbackMcpListener,
}

impl ArtifactsMcpTcpHost {
    pub fn bind() -> std::io::Result<Self> {
        Ok(Self {
            listener: LoopbackMcpListener::bind(true)?,
        })
    }

    pub fn addr(&self) -> &str {
        &self.listener.addr
    }

    pub fn token(&self) -> &str {
        &self.listener.token
    }

    pub fn child_env(&self) -> Vec<(String, String)> {
        self.listener
            .child_env(ARTIFACTS_MCP_ADDR_ENV, ARTIFACTS_MCP_TOKEN_ENV)
    }

    pub fn serve<P: ArtifactsMcpPort>(
        self,
        server: Arc<ArtifactsMcpServer<P>>,
        stop: Arc<AtomicBool>,
        is_alive: impl Fn() -> bool + Send + 'static,
    ) {
        let active = Arc::new(AtomicUsize::new(0));
        while !stop.load(Ordering::Acquire) && is_alive() {
            match self.listener.listener.accept() {
                Ok((stream, _)) => {
                    if stop.load(Ordering::Acquire) || !is_alive() {
                        drop(stream);
                        break;
                    }
                    let Some(guard) =
                        ActiveConnectionGuard::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS)
                    else {
                        drop(stream);
                        continue;
                    };
                    let srv = Arc::clone(&server);
                    let digest = self.listener.token_digest;
                    let stop_conn = Arc::clone(&stop);
                    let _ = std::thread::Builder::new()
                        .name("sage-artifacts-mcp-conn".into())
                        .spawn(move || {
                            let _guard = guard;
                            handle_tcp_connection(stream, srv, digest, stop_conn);
                        });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(250));
                }
                Err(_) => break,
            }
        }
    }
}

fn handle_tcp_connection<P: ArtifactsMcpPort>(
    stream: TcpStream,
    server: Arc<ArtifactsMcpServer<P>>,
    expected_digest: [u8; 32],
    stop: Arc<AtomicBool>,
) {
    let Some((mut reader, mut writer)) =
        authenticate_connection(stream, expected_digest, Some(IDLE_READ_TIMEOUT))
    else {
        return;
    };
    let mut line = String::new();
    while !stop.load(Ordering::Acquire) {
        match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES) {
            Ok(Some(0)) | Ok(None) => break,
            Ok(Some(_)) => {
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(reply) = server.handle(trimmed.as_bytes())
                    && (writer.write_all(&reply).is_err()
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

pub fn run_artifacts_mcp_bridge_if_requested() {
    run_stdio_tcp_bridge_if_requested(
        ARTIFACTS_MCP_BRIDGE_ARG,
        ARTIFACTS_MCP_ADDR_ENV,
        ARTIFACTS_MCP_TOKEN_ENV,
        MAX_LINE_BYTES,
    );
}
