use sage_core::sync::lock;
use std::io::BufReader;
use std::net::{Shutdown, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, RecvTimeoutError, SyncSender, TrySendError},
};
use std::thread::{Builder, ScopedJoinHandle, scope};
use std::time::Duration;

use serde_json::Value;

use super::mcp::AgentsMcpServer;
use super::supervisor_wait::WaitCancelToken;
use crate::mcp_rpc::rpc_error;
use crate::mcp_tcp::{LoopbackMcpListener, McpBridge, read_bounded_line, write_line};

const MAX_LINE_BYTES: usize = 131_072 + 1024;
const MAX_QUEUED_FRAMES: usize = 32;
const MAX_OPEN_WAITS: usize = 5;

pub static AGENTS_MCP_BRIDGE: McpBridge = McpBridge {
    name: sage_acp_core::AGENTS_MCP_SERVER_NAME,
    argument: "--agents-mcp-bridge",
    addr_env: "SAGE_AGENTS_MCP_ADDR",
    token_env: "SAGE_AGENTS_MCP_TOKEN",
    max_line_bytes: MAX_LINE_BYTES,
    max_connections: 8,
    idle_timeout: None,
};

struct Connection<'a> {
    server: &'a AgentsMcpServer,
    writer: Mutex<TcpStream>,
    waits: Mutex<Vec<Arc<Wait>>>,
}

struct Wait {
    request_id: Value,
    frame: String,
    cancel: WaitCancelToken,
}

impl AgentsMcpServer {
    pub fn serve(
        self: Arc<Self>,
        listener: LoopbackMcpListener,
        is_alive: impl Fn() -> bool + Send + 'static,
    ) {
        listener.serve(is_alive, move |reader, writer, stop| {
            let connection = Connection {
                server: &self,
                writer: Mutex::new(writer),
                waits: Mutex::default(),
            };
            let _ = connection.run(reader, stop);
        });
    }
}

impl Connection<'_> {
    fn reply(&self, reply: &[u8]) -> bool {
        write_line(&mut lock(&self.writer), reply).is_ok()
    }

    fn refuse(&self, id: &Value, message: &str) -> bool {
        self.reply(&rpc_error(id, -32000, message))
    }

    fn run(&self, reader: BufReader<TcpStream>, stop: &AtomicBool) -> std::io::Result<()> {
        let (frames, received) = mpsc::sync_channel(MAX_QUEUED_FRAMES);
        let (wake, woken) = mpsc::sync_channel(1);
        scope(|scope| {
            let waiter: ScopedJoinHandle<()> =
                Builder::new()
                    .name("sage-agents-mcp-wait".into())
                    .spawn_scoped(scope, move || self.answer_waits(&woken))?;
            let reading = Builder::new()
                .name("sage-agents-mcp-read".into())
                .spawn_scoped(scope, move || self.read_frames(reader, &frames));
            while reading.is_ok() && !stop.load(Ordering::Acquire) {
                match received.recv_timeout(Duration::from_millis(200)) {
                    Ok(frame) => {
                        if stop.load(Ordering::Acquire) || !self.answer(frame, &wake) {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            self.cancel_waits(&Value::Null);
            drop(wake);
            let _ = waiter.join();
            lock(&self.writer).shutdown(Shutdown::Both)
        })
    }

    fn read_frames(&self, mut reader: BufReader<TcpStream>, frames: &SyncSender<String>) {
        let mut line = String::new();
        loop {
            match read_bounded_line(&mut reader, &mut line, MAX_LINE_BYTES) {
                Ok(Some(0)) | Err(_) => return,
                Ok(None) => {
                    self.reply(&rpc_error(&Value::Null, -32600, "Frame exceeds limit"));
                    return;
                }
                Ok(Some(_)) => {}
            }
            let frame = line.trim_end_matches(['\r', '\n']);
            if frame.is_empty() {
                continue;
            }
            match frames.try_send(frame.to_owned()) {
                Ok(()) => {}
                Err(TrySendError::Disconnected(_)) => return,
                Err(TrySendError::Full(dropped)) => {
                    let id =
                        serde_json::from_str::<Value>(&dropped).unwrap_or_default()["id"].take();
                    if (id.is_string() || id.is_number())
                        && !self.refuse(&id, "Server busy: request queue full")
                    {
                        return;
                    }
                }
            }
        }
    }

    /// Answers every other frame at once while a wait is open (S2).
    fn answer(&self, frame: String, wake: &SyncSender<()>) -> bool {
        let mut request = serde_json::from_str::<Value>(&frame).unwrap_or_default();
        let method = request["method"].as_str();
        if method == Some("notifications/cancelled") {
            self.cancel_waits(&request["params"]["requestId"]);
            return true;
        }
        let waits_for_child =
            method == Some("tools/call") && request["params"]["name"] == "sage_wait_subthread";
        if !waits_for_child || request.get("id").is_none() {
            let reply = self.server.handle(frame.as_bytes());
            return reply.is_none_or(|reply| self.reply(&reply));
        }
        let mut open = lock(&self.waits);
        if open.len() >= MAX_OPEN_WAITS {
            let message = "Too many concurrent sage_wait_subthread calls queued on this connection";
            return self.refuse(&request["id"], message);
        }
        open.push(Arc::new(Wait {
            request_id: request["id"].take(),
            frame,
            cancel: WaitCancelToken::default(),
        }));
        !matches!(wake.try_send(()), Err(TrySendError::Disconnected(())))
    }

    fn answer_waits(&self, woken: &mpsc::Receiver<()>) {
        let next = || lock(&self.waits).first().cloned();
        for () in woken {
            while let Some(wait) = next() {
                if let Some(reply) = self
                    .server
                    .handle_with_disconnect(wait.frame.as_bytes(), &wait.cancel)
                {
                    self.reply(&reply);
                }
                lock(&self.waits).retain(|open| !Arc::ptr_eq(open, &wait));
            }
        }
    }

    fn cancel_waits(&self, request_id: &Value) {
        lock(&self.waits).retain(|wait| {
            let cancelled = request_id.is_null() || *request_id == wait.request_id;
            if cancelled {
                wait.cancel.cancel();
            }
            !cancelled
        });
    }
}
