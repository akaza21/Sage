//! Local IPC listener/client (0600 Unix socket or Windows current-user named pipe)
//! and length-prefixed `WireFrame` framing with 48 KiB multipart support.

use std::io::IoSlice;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};

use sage_host_protocol::codec::CodecError;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("wire codec error: {0}")]
    Codec(#[from] CodecError),
    #[error("security setup error: {0}")]
    Security(String),
}

pub enum LocalStream {
    #[cfg(unix)]
    Unix(tokio::net::UnixStream),
    #[cfg(windows)]
    PipeClient(tokio::net::windows::named_pipe::NamedPipeClient),
    #[cfg(windows)]
    PipeServer(tokio::net::windows::named_pipe::NamedPipeServer),
}

impl AsyncRead for LocalStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_read(cx, buf),
            #[cfg(windows)]
            Self::PipeClient(s) => Pin::new(s).poll_read(cx, buf),
            #[cfg(windows)]
            Self::PipeServer(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for LocalStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_write(cx, buf),
            #[cfg(windows)]
            Self::PipeClient(s) => Pin::new(s).poll_write(cx, buf),
            #[cfg(windows)]
            Self::PipeServer(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_write_vectored(cx, bufs),
            #[cfg(windows)]
            Self::PipeClient(s) => Pin::new(s).poll_write_vectored(cx, bufs),
            #[cfg(windows)]
            Self::PipeServer(s) => Pin::new(s).poll_write_vectored(cx, bufs),
        }
    }

    fn is_write_vectored(&self) -> bool {
        match self {
            #[cfg(unix)]
            Self::Unix(s) => s.is_write_vectored(),
            #[cfg(windows)]
            Self::PipeClient(s) => s.is_write_vectored(),
            #[cfg(windows)]
            Self::PipeServer(s) => s.is_write_vectored(),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_flush(cx),
            #[cfg(windows)]
            Self::PipeClient(s) => Pin::new(s).poll_flush(cx),
            #[cfg(windows)]
            Self::PipeServer(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_shutdown(cx),
            #[cfg(windows)]
            Self::PipeClient(s) => Pin::new(s).poll_shutdown(cx),
            #[cfg(windows)]
            Self::PipeServer(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

pub fn unix_socket_path(profile_dir: &Path) -> PathBuf {
    profile_dir.join("run").join("host.sock")
}

pub fn windows_pipe_name(profile_dir: &Path) -> String {
    let raw = profile_dir.to_string_lossy();
    let normalized = raw
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in normalized.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!(r"\\.\pipe\sage-host-{hash:016x}")
}

pub fn cleanup_listener_endpoint(profile_dir: &Path) {
    #[cfg(unix)]
    {
        let sock = unix_socket_path(profile_dir);
        let _ = std::fs::remove_file(sock);
    }
    #[cfg(not(unix))]
    {
        let _ = profile_dir;
    }
}

pub struct LocalListener {
    #[cfg(unix)]
    unix: tokio::net::UnixListener,
    #[cfg(unix)]
    sock_path: PathBuf,
    #[cfg(windows)]
    pipe_name: String,
    #[cfg(windows)]
    next_server: tokio::net::windows::named_pipe::NamedPipeServer,
    #[cfg(windows)]
    user_sid: Vec<u8>,
}

impl LocalListener {
    pub fn bind(profile_dir: &Path) -> Result<Self, IpcError> {
        crate::lock::create_private_dir(&profile_dir.join("run"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let sock_path = unix_socket_path(profile_dir);
            if sock_path.exists() {
                std::fs::remove_file(&sock_path)?;
            }
            let unix = tokio::net::UnixListener::bind(&sock_path)?;
            std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600))?;
            Ok(Self { unix, sock_path })
        }
        #[cfg(windows)]
        {
            let pipe_name = windows_pipe_name(profile_dir);
            let user_sid = windows_sec::current_user_sid()?;
            let next_server = create_pipe_server(&pipe_name, true, &user_sid)?;
            Ok(Self {
                pipe_name,
                next_server,
                user_sid,
            })
        }
    }

    pub async fn accept(&mut self) -> Result<LocalStream, IpcError> {
        #[cfg(unix)]
        {
            let (stream, _) = self.unix.accept().await?;
            Ok(LocalStream::Unix(stream))
        }
        #[cfg(windows)]
        {
            self.next_server.connect().await?;
            let replacement = create_pipe_server(&self.pipe_name, false, &self.user_sid)?;
            let connected = std::mem::replace(&mut self.next_server, replacement);
            Ok(LocalStream::PipeServer(connected))
        }
    }
}

impl Drop for LocalListener {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&self.sock_path);
        }
    }
}

#[cfg(windows)]
fn create_pipe_server(
    pipe_name: &str,
    first: bool,
    user_sid: &[u8],
) -> Result<tokio::net::windows::named_pipe::NamedPipeServer, IpcError> {
    use tokio::net::windows::named_pipe::ServerOptions;
    let security = windows_sec::PipeSecurity::new(user_sid)?;
    let mut opts = ServerOptions::new();
    opts.first_pipe_instance(first)
        .reject_remote_clients(true)
        .in_buffer_size(65_536)
        .out_buffer_size(65_536);
    // SAFETY: `security.attributes` points to valid `SECURITY_DESCRIPTOR` and ACL buffers owned by `security`
    // for the synchronous duration of `create_with_security_attributes_raw`.
    unsafe {
        opts.create_with_security_attributes_raw(
            pipe_name,
            std::ptr::from_ref(&security.attributes).cast_mut().cast(),
        )
    }
    .map_err(IpcError::Io)
}

pub async fn connect_local(profile_dir: &Path) -> Result<LocalStream, IpcError> {
    #[cfg(unix)]
    {
        let stream = tokio::net::UnixStream::connect(unix_socket_path(profile_dir)).await?;
        Ok(LocalStream::Unix(stream))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle as _;
        use tokio::net::windows::named_pipe::ClientOptions;
        let pipe_name = windows_pipe_name(profile_dir);
        let client = ClientOptions::new().open(&pipe_name)?;
        windows_sec::verify_pipe_server_current_user(client.as_raw_handle().cast())?;
        Ok(LocalStream::PipeClient(client))
    }
}

#[path = "ipc_wire.rs"]
mod wire;

pub(crate) use wire::write_encoded_measured;
pub use wire::{
    read_raw_packet, read_wire_frame, read_wire_frame_measured, write_raw_packet, write_wire_frame,
    write_wire_frame_measured,
};

#[cfg(windows)]
#[path = "ipc_windows.rs"]
mod windows_sec;
