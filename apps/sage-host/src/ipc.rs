//! Local IPC listener/client (0600 Unix socket or Windows current-user named pipe)
//! and length-prefixed `WireFrame` framing with 48 KiB multipart support.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};

use sage_host_protocol::codec::{
    CodecError, FramePartAssembler, decode_frame_bytes, decode_length_prefixed_header,
    split_frame_parts, validate_frame_len,
};
use sage_host_protocol::frame::{MAX_UPLOAD_FRAME_BYTES, SOCKET_FRAME_PART_BYTES, WireFrame};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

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
    security: windows_sec::PipeSecurity,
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
            let sid = windows_sec::current_user_sid()?;
            let security = windows_sec::PipeSecurity::new(&sid)?;
            let next_server = create_pipe_server(&pipe_name, true, &security)?;
            Ok(Self {
                pipe_name,
                next_server,
                security,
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
            let replacement = create_pipe_server(&self.pipe_name, false, &self.security)?;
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
    security: &windows_sec::PipeSecurity,
) -> Result<tokio::net::windows::named_pipe::NamedPipeServer, IpcError> {
    use tokio::net::windows::named_pipe::ServerOptions;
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
        use tokio::net::windows::named_pipe::ClientOptions;
        let pipe_name = windows_pipe_name(profile_dir);
        let client = ClientOptions::new().open(&pipe_name)?;
        Ok(LocalStream::PipeClient(client))
    }
}

pub async fn read_wire_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    assembler: &mut FramePartAssembler,
) -> Result<Option<WireFrame>, IpcError> {
    loop {
        let mut header = [0_u8; 4];
        match reader.read_exact(&mut header).await {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                if assembler.is_in_progress() {
                    return Err(IpcError::Codec(CodecError::Truncated));
                }
                return Ok(None);
            }
            Err(err) => return Err(IpcError::Io(err)),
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

pub async fn write_wire_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &WireFrame,
    allow_48k_parts: bool,
) -> Result<(), IpcError> {
    let json = serde_json::to_string(frame).map_err(|err| {
        IpcError::Codec(CodecError::Serialization {
            message: err.to_string(),
        })
    })?;
    let max_bytes = frame.max_frame_bytes();
    if json.len() > max_bytes {
        return Err(IpcError::Codec(CodecError::FrameTooLarge {
            len: json.len(),
            max_bytes,
        }));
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

pub async fn read_raw_packet<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, IpcError> {
    let mut header = [0_u8; 4];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(IpcError::Io(err)),
    }
    let len = decode_length_prefixed_header(header, max_bytes)?;
    let mut payload = vec![0_u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(Some(payload))
}

pub async fn write_raw_packet<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> Result<(), IpcError> {
    let len = u32::try_from(payload.len()).map_err(|_| {
        IpcError::Codec(CodecError::FrameTooLarge {
            len: payload.len(),
            max_bytes: MAX_UPLOAD_FRAME_BYTES,
        })
    })?;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(payload).await?;
    Ok(())
}

#[cfg(windows)]
mod windows_sec {
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        ACL, ACL_REVISION, AddAccessAllowedAce, GetLengthSid, GetTokenInformation, InitializeAcl,
        InitializeSecurityDescriptor, IsValidSid, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SetSecurityDescriptorDacl, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::IpcError;

    const GENERIC_READ_WRITE: u32 = 0xc000_0000;
    const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

    pub(super) fn current_user_sid() -> Result<Vec<u8>, IpcError> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle; `token` is closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(IpcError::Security("OpenProcessToken failed".into()));
        }
        let res = (|| {
            let mut needed = 0_u32;
            // SAFETY: querying buffer size with null output pointer.
            unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed) };
            if needed == 0 || needed > 64 * 1024 {
                return Err(IpcError::Security("TokenUser size invalid".into()));
            }
            let mut words = vec![0_u64; (needed as usize).div_ceil(size_of::<u64>())];
            let mut returned = 0_u32;
            // SAFETY: `words` is 8-byte aligned with at least `needed` writable bytes.
            if unsafe {
                GetTokenInformation(
                    token,
                    TokenUser,
                    words.as_mut_ptr().cast(),
                    needed,
                    &mut returned,
                )
            } == 0
                || returned > needed
            {
                return Err(IpcError::Security("GetTokenInformation failed".into()));
            }
            // SAFETY: `words` begins with an initialized `TOKEN_USER`.
            let sid = unsafe { (*(words.as_ptr().cast::<TOKEN_USER>())).User.Sid };
            // SAFETY: `sid` points inside `words`.
            if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
                return Err(IpcError::Security("invalid user SID".into()));
            }
            // SAFETY: `IsValidSid(sid)` succeeded above.
            let len = unsafe { GetLengthSid(sid) } as usize;
            if len == 0 || len > 68 {
                return Err(IpcError::Security("invalid SID length".into()));
            }
            // SAFETY: `sid` is a valid initialized SID of `len` bytes inside `words`.
            Ok(unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), len) }.to_vec())
        })();
        // SAFETY: `token` was opened by `OpenProcessToken`.
        unsafe { CloseHandle(token) };
        res
    }

    pub(super) struct PipeSecurity {
        _descriptor: Box<SECURITY_DESCRIPTOR>,
        _acl: Vec<u64>,
        pub(super) attributes: SECURITY_ATTRIBUTES,
    }

    impl PipeSecurity {
        pub(super) fn new(user_sid: &[u8]) -> Result<Self, IpcError> {
            let acl_bytes = (size_of::<ACL>() + 8 + user_sid.len() + 3) & !3;
            let mut descriptor = Box::new(SECURITY_DESCRIPTOR::default());
            let mut acl = vec![0_u64; acl_bytes.div_ceil(size_of::<u64>())];
            let descriptor_ptr = std::ptr::from_mut(descriptor.as_mut()).cast();
            let acl_ptr = acl.as_mut_ptr().cast::<ACL>();
            // SAFETY: `descriptor_ptr` and `acl_ptr` point to owned aligned buffers kept alive by `Self`.
            let ok = unsafe {
                InitializeSecurityDescriptor(descriptor_ptr, SECURITY_DESCRIPTOR_REVISION) != 0
                    && InitializeAcl(acl_ptr, acl_bytes as u32, ACL_REVISION) != 0
                    && AddAccessAllowedAce(
                        acl_ptr,
                        ACL_REVISION,
                        GENERIC_READ_WRITE,
                        user_sid.as_ptr().cast_mut().cast(),
                    ) != 0
                    && SetSecurityDescriptorDacl(descriptor_ptr, 1, acl_ptr, 0) != 0
            };
            if !ok {
                return Err(IpcError::Security("failed to initialize pipe DACL".into()));
            }
            Ok(Self {
                attributes: SECURITY_ATTRIBUTES {
                    nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: descriptor_ptr,
                    bInheritHandle: 0,
                },
                _descriptor: descriptor,
                _acl: acl,
            })
        }
    }
}
