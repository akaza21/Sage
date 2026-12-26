use std::io::{BufReader, ErrorKind};
use std::net::TcpStream;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use sage_acp_core::ARTIFACT_MCP_FRAME_BYTES;

use super::mcp::ArtifactsMcpServer;
use super::{ARTIFACTS_MCP_BRIDGE_ARG, ARTIFACTS_MCP_SERVER_NAME};
use crate::mcp_tcp::{LoopbackMcpListener, McpBridge, read_bounded_line, write_line};

const MAX_LINE_BYTES: usize = ARTIFACT_MCP_FRAME_BYTES + 1024;

pub static ARTIFACTS_MCP_BRIDGE: McpBridge = McpBridge {
    name: ARTIFACTS_MCP_SERVER_NAME,
    argument: ARTIFACTS_MCP_BRIDGE_ARG,
    addr_env: "SAGE_ARTIFACTS_MCP_ADDR",
    token_env: "SAGE_ARTIFACTS_MCP_TOKEN",
    max_line_bytes: MAX_LINE_BYTES,
    max_connections: 16,
    idle_timeout: Some(Duration::from_secs(35)),
};

impl ArtifactsMcpServer {
    pub fn serve(
        self: Arc<Self>,
        listener: LoopbackMcpListener,
        is_alive: impl Fn() -> bool + Send + 'static,
    ) {
        listener.serve(is_alive, move |reader, writer, stop| {
            self.answer_lines(reader, writer, stop);
        });
    }

    fn answer_lines(
        &self,
        mut reader: BufReader<TcpStream>,
        mut writer: TcpStream,
        stop: &AtomicBool,
    ) {
        let mut line = String::new();
        while !stop.load(Ordering::Acquire) {
            match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES) {
                Ok(Some(0) | None) => break,
                Ok(Some(_)) => {
                    let frame = line.trim_end_matches(['\r', '\n']);
                    if !frame.is_empty()
                        && let Some(reply) = self.handle(frame.as_bytes())
                        && write_line(&mut writer, &reply).is_err()
                    {
                        break;
                    }
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
    }
}
