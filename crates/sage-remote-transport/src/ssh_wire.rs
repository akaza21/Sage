//! Length-prefixed SSH wire framing (`48 KiB` multipart), stderr classification,
//! and `StdioProxyStream` lifecycle guards.

use std::path::Path;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use std::io::IoSlice;

use sage_core::sync::lock;
use sage_host_protocol::codec::{
    CodecError, FramePartAssembler, FramePartSlice, WireFrameBytes, decode_frame_bytes,
    decode_length_prefixed_header, encode_frame, iter_socket_frame_parts, validate_frame_len,
};
use sage_host_protocol::frame::{MAX_UPLOAD_FRAME_BYTES, SOCKET_FRAME_PART_BYTES, WireFrame};
use sage_host_protocol::route::HostConnectError;
use sage_process::process_tree::ProcessTree;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::mpsc::Sender;

use crate::TransportError;
use crate::askpass::AskpassBroker;
use crate::sign_in::SignInPrompts;

pub async fn read_ssh_wire_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut FramePartAssembler,
) -> Result<Option<WireFrame>, TransportError> {
    read_ssh_wire_frame_measured(reader, assembler)
        .await
        .map(|opt| opt.map(|(frame, _)| frame))
}

pub async fn read_ssh_wire_frame_measured<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut FramePartAssembler,
) -> Result<Option<(WireFrame, WireFrameBytes)>, TransportError> {
    loop {
        let mut header = [0_u8; 4];
        match reader.read_exact(&mut header).await {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                if assembler.is_in_progress() {
                    assembler.reset();
                    return Err(CodecError::Truncated.into());
                }
                return Ok(None);
            }
            Err(err) => {
                assembler.reset();
                return Err(err.into());
            }
        }
        let len = match decode_length_prefixed_header(header, MAX_UPLOAD_FRAME_BYTES) {
            Ok(len) => len,
            Err(err) => {
                assembler.reset();
                return Err(err.into());
            }
        };
        let mut payload = vec![0_u8; len];
        if let Err(err) = reader.read_exact(&mut payload).await {
            assembler.reset();
            return Err(err.into());
        }
        let Some((completed, stats)) = assembler.push_part_measured(&payload, 4)? else {
            continue;
        };
        let frame = decode_frame_bytes(&completed, MAX_UPLOAD_FRAME_BYTES)?;
        validate_frame_len(
            u32::try_from(completed.len()).unwrap_or(u32::MAX),
            frame.max_frame_bytes(),
        )?;
        return Ok(Some((frame, stats)));
    }
}

pub async fn write_ssh_wire_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    allow_48k_parts: bool,
) -> Result<usize, TransportError> {
    let stats = write_ssh_wire_frame_measured(writer, frame, allow_48k_parts).await?;
    let payload_without_len_prefix = stats.framed.saturating_sub(4 * u64::from(stats.parts));
    Ok(usize::try_from(payload_without_len_prefix).unwrap_or(usize::MAX))
}

pub async fn write_ssh_wire_frame_measured<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    allow_48k_parts: bool,
) -> Result<WireFrameBytes, TransportError> {
    let json = encode_frame(frame)?;
    let mut stats = WireFrameBytes::default();
    if allow_48k_parts && json.len() > SOCKET_FRAME_PART_BYTES {
        for part in iter_socket_frame_parts(&json)? {
            write_frame_part_vectored(writer, part).await?;
            stats += WireFrameBytes {
                logical: part.payload.len() as u64,
                framed: 4 + part.wire_len() as u64,
                parts: 1,
            };
        }
    } else {
        let part = FramePartSlice {
            prefix: None,
            payload: &json,
        };
        write_frame_part_vectored(writer, part).await?;
        stats = WireFrameBytes {
            logical: json.len() as u64,
            framed: 4 + json.len() as u64,
            parts: 1,
        };
    }
    writer.flush().await?;
    Ok(stats)
}

async fn write_frame_part_vectored<W: AsyncWrite + Unpin>(
    writer: &mut W,
    part: FramePartSlice<'_>,
) -> Result<(), TransportError> {
    let (header, header_len) = part.length_prefixed_header()?;
    write_vectored_pair(writer, &header[..header_len], part.payload.as_bytes()).await
}

async fn write_vectored_pair<W: AsyncWrite + Unpin>(
    writer: &mut W,
    head: &[u8],
    body: &[u8],
) -> Result<(), TransportError> {
    let mut head_off = 0_usize;
    let mut body_off = 0_usize;
    while head_off < head.len() || body_off < body.len() {
        let n = std::future::poll_fn(|cx| {
            let mut slices = [IoSlice::new(&[]), IoSlice::new(&[])];
            let mut count = 0_usize;
            if head_off < head.len() {
                slices[count] = IoSlice::new(&head[head_off..]);
                count += 1;
            }
            if body_off < body.len() {
                slices[count] = IoSlice::new(&body[body_off..]);
                count += 1;
            }
            std::pin::Pin::new(&mut *writer).poll_write_vectored(cx, &slices[..count])
        })
        .await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "short vectored write returned 0 bytes",
            )
            .into());
        }
        let head_rem = head.len().saturating_sub(head_off);
        if n <= head_rem {
            head_off += n;
        } else {
            head_off = head.len();
            body_off += n - head_rem;
        }
    }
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

/// Classifies OpenSSH authentication failures only when `ssh` itself exits `255`
/// and stderr matches OpenSSH's own authentication rejection patterns (never
/// remote shell command errors such as `mkdir: ... Permission denied`).
pub fn classify_ssh_stderr(exit_code: Option<i32>, stderr: &str) -> Option<HostConnectError> {
    if exit_code != Some(255) {
        return None;
    }
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("permission denied (publickey")
        || lower.contains("permission denied (password")
        || lower.contains("permission denied (keyboard-interactive")
        || lower.contains("permission denied (gssapi")
        || lower.contains("authentication failed")
        || lower.contains("too many authentication failures")
        || lower.contains("no more authentication methods")
    {
        return Some(
            missing_key_file(stderr).map_or(HostConnectError::AuthFailed, |file| {
                HostConnectError::KeyFileUnreadable { file: file.into() }
            }),
        );
    }
    if lower.contains("host key verification failed") {
        return Some(HostConnectError::HostKeyChanged {
            known_as: changed_host_key_name(stderr).unwrap_or_default(),
        });
    }
    None
}

fn missing_key_file(stderr: &str) -> Option<&str> {
    let (_, rest) = stderr.split_once("Identity file ")?;
    let (file, _) = rest.split_once(" not accessible")?;
    Some(file)
}

fn changed_host_key_name(stderr: &str) -> Option<String> {
    let (_, rest) = stderr.split_once("Host key for ")?;
    let (name, _) = rest.split_once(" has changed")?;
    Some(name.to_owned())
}

pub(crate) fn refused_connection(status: ExitStatus, stderr: &str) -> HostConnectError {
    classify_ssh_stderr(status.code(), stderr)
        .unwrap_or_else(|| HostConnectError::Transport(concise_ssh_stderr(stderr, status)))
}

fn concise_ssh_stderr(stderr: &str, status: ExitStatus) -> String {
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
    notice_tx: Arc<Mutex<Option<Sender<String>>>>,
    task: tokio::task::JoinHandle<()>,
}

impl StderrCapture {
    pub(crate) fn spawn(
        mut stderr: tokio::process::ChildStderr,
        notice_tx: Option<Sender<String>>,
    ) -> Self {
        let buf = Arc::new(Mutex::new(String::new()));
        let buf_c = Arc::clone(&buf);
        let notice_tx = Arc::new(Mutex::new(notice_tx));
        let pre_auth_notice_tx = Arc::clone(&notice_tx);
        let task = tokio::spawn(async move {
            let mut chunk = vec![0_u8; 4096];
            while let Ok(n) = stderr.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&chunk[..n]);
                if let Some(tx) = &*lock(&pre_auth_notice_tx)
                    && let Some(url) = parse_tailscale_login_url(&text)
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
        Self {
            buf,
            notice_tx,
            task,
        }
    }

    pub(crate) fn stop_notices(&self) {
        lock(&self.notice_tx).take();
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

pub(crate) const STDERR_DRAIN_BUDGET: Duration = Duration::from_millis(250);

pub type StdioProxyStream = SshStdioStream;

pub struct SshStdioStream {
    pub(crate) child: Child,
    pub(crate) tree: ProcessTree,
    pub(crate) stdin: ChildStdin,
    pub(crate) stdout: ChildStdout,
    pub(crate) askpass: Option<AskpassBroker>,
}

impl SshStdioStream {
    pub fn split(self) -> (ChildStdout, ChildStdin, SshStdioGuard) {
        (
            self.stdout,
            self.stdin,
            SshStdioGuard {
                child: self.child,
                tree: self.tree,
                _askpass: self.askpass,
            },
        )
    }
}

pub struct SshStdioGuard {
    child: Child,
    tree: ProcessTree,
    _askpass: Option<AskpassBroker>,
}

impl Drop for SshStdioGuard {
    fn drop(&mut self) {
        let _ = self.tree.terminate();
        let _ = self.child.start_kill();
    }
}

pub(crate) async fn wait_for_connect_ready(
    child: &mut Child,
    tree: &ProcessTree,
    capture: Option<StderrCapture>,
    control_path: &Path,
    wait_deadline: Duration,
    prompts: Option<&Arc<SignInPrompts>>,
) -> Result<bool, TransportError> {
    let mut start = tokio::time::Instant::now();
    while start.elapsed() < wait_deadline {
        if prompts.is_some_and(|prompts| prompts.person_took_time()) {
            start = tokio::time::Instant::now();
        }
        if let Ok(Some(status)) = child.try_wait() {
            if !status.success() {
                let stderr = match capture {
                    Some(cap) => cap.finish(STDERR_DRAIN_BUDGET).await,
                    None => String::new(),
                };
                return Err(refused_connection(status, &stderr).into());
            }
            tree.mark_root_reaped();
            return Ok(true);
        }
        if control_path.exists() {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = tree.terminate();
    let _ = child.start_kill();
    Err(TransportError::Timeout)
}
