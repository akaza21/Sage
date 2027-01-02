use std::io::Write;
use std::net::TcpStream;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use sage_acp_core::ARTIFACT_MCP_FRAME_BYTES;

use super::mcp::{ArtifactsMcpPort, ArtifactsMcpServer};
use super::{ARTIFACTS_MCP_ADDR_ENV, ARTIFACTS_MCP_BRIDGE_ARG, ARTIFACTS_MCP_TOKEN_ENV};
use crate::mcp_tcp::{
    LoopbackMcpListener, LoopbackMcpStopHandle, authenticate_connection, read_bounded_line,
    run_stdio_tcp_bridge_if_requested,
};

const MAX_CONCURRENT_CONNECTIONS: usize = 16;
const MAX_LINE_BYTES: usize = ARTIFACT_MCP_FRAME_BYTES + 1024;
const LEGACY_IDLE_READ_TIMEOUT: Duration = Duration::from_secs(35);

#[derive(Clone)]
pub struct ArtifactsMcpStopHandle {
    inner: LoopbackMcpStopHandle,
}

impl ArtifactsMcpStopHandle {
    pub fn stop(&self) {
        self.inner.stop();
    }

    pub fn wait_stopped(&self, timeout: Duration) -> bool {
        self.inner.wait_stopped(timeout)
    }

    pub(crate) fn mark_spawned(&self) {
        self.inner.mark_spawned();
    }
}

pub struct ArtifactsMcpTcpHost {
    listener: LoopbackMcpListener,
}

impl ArtifactsMcpTcpHost {
    pub fn bind() -> std::io::Result<Self> {
        Ok(Self {
            listener: LoopbackMcpListener::bind(false)?,
        })
    }

    pub fn addr(&self) -> &str {
        &self.listener.addr
    }

    pub fn token(&self) -> &str {
        &self.listener.token
    }

    pub fn stop_handle(&self, stop: Arc<AtomicBool>) -> ArtifactsMcpStopHandle {
        ArtifactsMcpStopHandle {
            inner: self.listener.stop_handle(stop, None),
        }
    }

    pub fn child_env(&self) -> Vec<(String, String)> {
        self.listener
            .child_env(ARTIFACTS_MCP_ADDR_ENV, ARTIFACTS_MCP_TOKEN_ENV)
    }

    pub fn serve_with_handle<P: ArtifactsMcpPort>(
        self,
        server: Arc<ArtifactsMcpServer<P>>,
        stop_handle: ArtifactsMcpStopHandle,
        is_alive: impl Fn() -> bool + Send + 'static,
    ) {
        let stop = Arc::clone(stop_handle.inner.stop_flag());
        let digest = self.listener.token_digest;
        self.listener.serve_with_handle(
            "sage-artifacts-mcp-conn",
            MAX_CONCURRENT_CONNECTIONS,
            stop_handle.inner,
            is_alive,
            |stream| {
                let server = Arc::clone(&server);
                let stop = Arc::clone(&stop);
                move || handle_tcp_connection(stream, server, digest, stop, None)
            },
        );
    }

    pub fn serve<P: ArtifactsMcpPort>(
        self,
        server: Arc<ArtifactsMcpServer<P>>,
        stop: Arc<AtomicBool>,
        is_alive: impl Fn() -> bool + Send + 'static,
    ) {
        let digest = self.listener.token_digest;
        let stop_conn = Arc::clone(&stop);
        self.listener.serve(
            "sage-artifacts-mcp-conn",
            MAX_CONCURRENT_CONNECTIONS,
            stop,
            is_alive,
            |stream| {
                let server = Arc::clone(&server);
                let stop = Arc::clone(&stop_conn);
                move || {
                    handle_tcp_connection(
                        stream,
                        server,
                        digest,
                        stop,
                        Some(LEGACY_IDLE_READ_TIMEOUT),
                    )
                }
            },
        );
    }
}

fn handle_tcp_connection<P: ArtifactsMcpPort>(
    stream: TcpStream,
    server: Arc<ArtifactsMcpServer<P>>,
    expected_digest: [u8; 32],
    stop: Arc<AtomicBool>,
    post_auth_timeout: Option<Duration>,
) {
    let Some((mut reader, mut writer)) =
        authenticate_connection(stream, expected_digest, post_auth_timeout)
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
