//! Length-prefixed SSH wire framing (`48 KiB` multipart) and `PortForwardLease`
//! tracking (`<= 8` active forwards, refusing non-loopback targets).

use std::collections::HashSet;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sage_host_protocol::codec::{
    CodecError, FramePartAssembler, decode_frame_bytes, decode_length_prefixed_header,
    split_frame_parts, validate_frame_len,
};
use sage_host_protocol::frame::{MAX_UPLOAD_FRAME_BYTES, SOCKET_FRAME_PART_BYTES, WireFrame};
use sage_host_protocol::route::HostConnectError;
use sage_process::process_tree::ProcessTree;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout};

use crate::TransportError;

pub const MAX_PORT_FORWARDS: usize = 8;

#[derive(Debug, Default)]
pub struct PortForwardRegistry {
    active: Mutex<HashSet<u16>>,
}

impl PortForwardRegistry {
    pub fn try_reserve(&self, local_port: u16) -> Result<(), TransportError> {
        if local_port == 0 {
            return Err(TransportError::Connect(HostConnectError::LoopbackRefused));
        }
        let mut guard = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.len() >= MAX_PORT_FORWARDS {
            return Err(TransportError::CapacityExceeded {
                max: MAX_PORT_FORWARDS,
            });
        }
        guard.insert(local_port);
        Ok(())
    }

    pub fn release(&self, local_port: u16) {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&local_port);
    }

    pub fn active_count(&self) -> usize {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

pub struct PortForwardLease {
    local_port: u16,
    remote_port: u16,
    registry: Arc<PortForwardRegistry>,
    cancel_fn: Option<Box<dyn FnOnce(u16, u16) + Send>>,
}

impl PortForwardLease {
    pub fn new(
        local_port: u16,
        remote_port: u16,
        registry: Arc<PortForwardRegistry>,
        cancel_fn: Option<Box<dyn FnOnce(u16, u16) + Send>>,
    ) -> Result<Self, TransportError> {
        if remote_port == 0 {
            return Err(TransportError::Connect(HostConnectError::LoopbackRefused));
        }
        registry.try_reserve(local_port)?;
        Ok(Self {
            local_port,
            remote_port,
            registry,
            cancel_fn,
        })
    }

    pub const fn local_port(&self) -> u16 {
        self.local_port
    }

    pub const fn remote_port(&self) -> u16 {
        self.remote_port
    }

    pub fn local_addr(&self) -> std::net::SocketAddr {
        std::net::SocketAddr::from(([127, 0, 0, 1], self.local_port))
    }
}

impl Drop for PortForwardLease {
    fn drop(&mut self) {
        self.registry.release(self.local_port);
        if let Some(cancel) = self.cancel_fn.take() {
            cancel(self.local_port, self.remote_port);
        }
    }
}

pub async fn read_ssh_wire_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut FramePartAssembler,
) -> Result<Option<WireFrame>, TransportError> {
    loop {
        let mut header = [0_u8; 4];
        match reader.read_exact(&mut header).await {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                if assembler.is_in_progress() {
                    return Err(CodecError::Truncated.into());
                }
                return Ok(None);
            }
            Err(err) => return Err(err.into()),
        }
        let len = decode_length_prefixed_header(header, MAX_UPLOAD_FRAME_BYTES)?;
        let mut payload = vec![0_u8; len];
        reader.read_exact(&mut payload).await?;
        let Some(completed) = assembler.push_part(&payload)? else {
            continue;
        };
        let frame = decode_frame_bytes(&completed, MAX_UPLOAD_FRAME_BYTES)?;
        validate_frame_len(
            u32::try_from(completed.len()).unwrap_or(u32::MAX),
            frame.max_frame_bytes(),
        )?;
        return Ok(Some(frame));
    }
}

pub async fn write_ssh_wire_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    allow_48k_parts: bool,
) -> Result<(), TransportError> {
    let json = serde_json::to_string(frame).map_err(|err| CodecError::Serialization {
        message: err.to_string(),
    })?;
    let max_bytes = frame.max_frame_bytes();
    if json.len() > max_bytes {
        return Err(CodecError::FrameTooLarge {
            len: json.len(),
            max_bytes,
        }
        .into());
    }
    if allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
        for part in split_frame_parts(&json)? {
            write_raw_packet(writer, &part).await?;
        }
    } else {
        write_raw_packet(writer, json.as_bytes()).await?;
    }
    writer.flush().await?;
    Ok(())
}

async fn write_raw_packet<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> Result<(), TransportError> {
    let len = u32::try_from(payload.len()).map_err(|_| CodecError::FrameTooLarge {
        len: payload.len(),
        max_bytes: MAX_UPLOAD_FRAME_BYTES,
    })?;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(payload).await?;
    Ok(())
}

pub(crate) async fn read_async_capped<R: AsyncRead + Unpin>(
    pipe: Option<R>,
    limit: usize,
) -> Result<Vec<u8>, TransportError> {
    let Some(mut reader) = pipe else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut buf = [0_u8; 4096];
    while out.len() < limit {
        let take = (limit - out.len()).min(buf.len());
        let n = reader.read(&mut buf[..take]).await?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

const MAX_STDERR_CAPTURE_BYTES: usize = 16 * 1024;
const MAX_CONCISE_STDERR_CHARS: usize = 240;

pub fn parse_tailscale_login_url(stderr: &str) -> Option<String> {
    const PREFIX: &str = "https://login.tailscale.com/";
    let idx = stderr.find(PREFIX)?;
    let url: String = stderr[idx..]
        .chars()
        .take_while(|c| !c.is_whitespace() && !c.is_control())
        .take(2048)
        .collect();
    (url.len() > PREFIX.len() && !url.contains('@')).then_some(url)
}

pub fn classify_ssh_stderr(stderr: &str) -> Option<HostConnectError> {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("permission denied")
        || lower.contains("authentication failed")
        || lower.contains("too many authentication failures")
        || lower.contains("enter verification code")
        || lower.contains("no more authentication methods")
    {
        return Some(HostConnectError::AuthFailed);
    }
    None
}

pub(crate) fn concise_ssh_stderr(stderr: &str, status: ExitStatus) -> String {
    let condensed: String = stderr
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_CONCISE_STDERR_CHARS)
        .collect();
    if condensed.is_empty() {
        format!("ssh exited with {status}")
    } else {
        condensed
    }
}

pub(crate) struct StderrCapture {
    buf: Arc<Mutex<String>>,
    task: tokio::task::JoinHandle<()>,
}

impl StderrCapture {
    pub(crate) fn spawn(
        mut stderr: tokio::process::ChildStderr,
        notice_tx: Option<tokio::sync::mpsc::Sender<String>>,
    ) -> Self {
        let buf = Arc::new(Mutex::new(String::new()));
        let buf_c = Arc::clone(&buf);
        let task = tokio::spawn(async move {
            let mut chunk = vec![0_u8; 4096];
            while let Ok(n) = stderr.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&chunk[..n]);
                if let Some(url) = parse_tailscale_login_url(&text)
                    && let Some(tx) = &notice_tx
                {
                    let _ = tx.try_send(url);
                }
                let mut guard = buf_c.lock().unwrap_or_else(PoisonError::into_inner);
                if guard.len() < MAX_STDERR_CAPTURE_BYTES {
                    let mut end = (MAX_STDERR_CAPTURE_BYTES - guard.len()).min(text.len());
                    while end > 0 && !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    guard.push_str(&text[..end]);
                }
            }
        });
        Self { buf, task }
    }

    pub(crate) async fn finish(self, drain_budget: Duration) -> String {
        let mut task = self.task;
        if tokio::time::timeout(drain_budget, &mut task).await.is_err() {
            task.abort();
        }
        self.buf
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

const STDERR_DRAIN_BUDGET: Duration = Duration::from_millis(250);

pub struct SshStdioStream {
    pub(crate) child: Child,
    pub(crate) tree: ProcessTree,
    pub(crate) stdin: ChildStdin,
    pub(crate) stdout: ChildStdout,
}

impl SshStdioStream {
    pub fn split(self) -> (ChildStdout, ChildStdin, SshStdioGuard) {
        (
            self.stdout,
            self.stdin,
            SshStdioGuard {
                child: self.child,
                tree: self.tree,
            },
        )
    }
}

pub struct SshStdioGuard {
    child: Child,
    tree: ProcessTree,
}

impl Drop for SshStdioGuard {
    fn drop(&mut self) {
        let _ = self.tree.terminate();
        let _ = self.child.start_kill();
    }
}

pub(crate) struct ForwardChildGuard {
    pub(crate) child: Option<Child>,
    pub(crate) tree: Option<ProcessTree>,
}

impl ForwardChildGuard {
    pub(crate) fn shutdown(&mut self) {
        if let Some(tree) = self.tree.take() {
            let _ = tree.terminate();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
    }
}

impl Drop for ForwardChildGuard {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(crate) async fn wait_for_connect_ready(
    child: &mut Child,
    tree: &ProcessTree,
    capture: Option<StderrCapture>,
    control_path: &Path,
    use_control_master: bool,
    wait_deadline: Duration,
) -> Result<bool, TransportError> {
    let start = tokio::time::Instant::now();
    while start.elapsed() < wait_deadline {
        if let Ok(Some(status)) = child.try_wait() {
            if !status.success() {
                let stderr = match capture {
                    Some(cap) => cap.finish(STDERR_DRAIN_BUDGET).await,
                    None => String::new(),
                };
                let err = classify_ssh_stderr(&stderr).unwrap_or_else(|| {
                    HostConnectError::Transport(concise_ssh_stderr(&stderr, status))
                });
                return Err(TransportError::Connect(err));
            }
            tree.mark_root_reaped();
            return Ok(true);
        }
        if use_control_master && control_path.exists() {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = tree.terminate();
    let _ = child.start_kill();
    Err(TransportError::Timeout)
}

pub(crate) async fn wait_for_direct_forward(
    mut child: Child,
    tree: ProcessTree,
    capture: Option<StderrCapture>,
    local_port: u16,
) -> Result<ForwardChildGuard, TransportError> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            tree.mark_root_reaped();
            let stderr = match capture {
                Some(cap) => cap.finish(STDERR_DRAIN_BUDGET).await,
                None => String::new(),
            };
            if let Some(auth_err) = classify_ssh_stderr(&stderr) {
                return Err(TransportError::Connect(auth_err));
            }
            return Err(TransportError::Ssh {
                stage: "port_forward",
                detail: concise_ssh_stderr(&stderr, status),
            });
        }
        match TcpListener::bind(("127.0.0.1", local_port)) {
            Err(err) if err.kind() == ErrorKind::AddrInUse => {
                if let Ok(Some(status)) = child.try_wait() {
                    tree.mark_root_reaped();
                    let stderr = match capture {
                        Some(cap) => cap.finish(STDERR_DRAIN_BUDGET).await,
                        None => String::new(),
                    };
                    return Err(TransportError::Ssh {
                        stage: "port_forward",
                        detail: concise_ssh_stderr(&stderr, status),
                    });
                }
                return Ok(ForwardChildGuard {
                    child: Some(child),
                    tree: Some(tree),
                });
            }
            Ok(probe) => drop(probe),
            Err(err) => {
                let _ = tree.terminate();
                let _ = child.start_kill();
                return Err(err.into());
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _ = tree.terminate();
    let _ = child.start_kill();
    Err(TransportError::Timeout)
}
