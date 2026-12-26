use super::{BrowserMcpError, MessagePipe};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub(super) struct TcpPipe {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl TcpPipe {
    pub(super) fn from_stream(
        stream: TcpStream,
        read_timeout: Option<Duration>,
    ) -> Result<Self, BrowserMcpError> {
        stream
            .set_nonblocking(false)
            .map_err(|_| BrowserMcpError::Unavailable)?;
        stream
            .set_read_timeout(read_timeout)
            .map_err(|_| BrowserMcpError::Unavailable)?;
        let _ = stream.set_nodelay(true);
        Ok(Self {
            stream,
            buf: Vec::new(),
        })
    }

    pub(super) fn read_once(&mut self, maximum: usize) -> Result<Option<Vec<u8>>, BrowserMcpError> {
        if let Some(line) = take_complete_line(&mut self.buf, maximum)? {
            return Ok(Some(line));
        }
        let mut chunk = [0_u8; 4096];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    if self.buf.is_empty() {
                        return Err(BrowserMcpError::Unavailable);
                    }
                    if self.buf.len() > maximum {
                        return Err(BrowserMcpError::Capacity);
                    }
                    let mut line = std::mem::take(&mut self.buf);
                    if line.ends_with(b"\r") {
                        line.pop();
                    }
                    return Ok(Some(line));
                }
                Ok(n) => {
                    let allowed = maximum.saturating_add(1);
                    if let Some(pos) = chunk[..n].iter().position(|&b| b == b'\n') {
                        if self.buf.len().saturating_add(pos) > maximum {
                            return Err(BrowserMcpError::Capacity);
                        }
                        self.buf.extend_from_slice(&chunk[..n]);
                        return take_complete_line(&mut self.buf, maximum);
                    }
                    if self.buf.len().saturating_add(n) > allowed {
                        return Err(BrowserMcpError::Capacity);
                    }
                    self.buf.extend_from_slice(&chunk[..n]);
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(BrowserMcpError::Unavailable),
            }
        }
    }
}

impl MessagePipe for TcpPipe {
    fn read(&mut self, maximum: usize) -> Result<Option<Vec<u8>>, BrowserMcpError> {
        self.read_once(maximum)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), BrowserMcpError> {
        let trimmed = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
        if bytes.is_empty() || trimmed.contains(&b'\n') {
            return Err(BrowserMcpError::Capacity);
        }
        self.stream
            .write_all(trimmed)
            .and_then(|_| self.stream.write_all(b"\n"))
            .and_then(|_| self.stream.flush())
            .map_err(|_| BrowserMcpError::Unavailable)
    }
}

fn take_complete_line(
    buf: &mut Vec<u8>,
    maximum: usize,
) -> Result<Option<Vec<u8>>, BrowserMcpError> {
    let Some(pos) = buf.iter().position(|&b| b == b'\n') else {
        if buf.len() > maximum {
            return Err(BrowserMcpError::Capacity);
        }
        return Ok(None);
    };
    let mut line: Vec<u8> = buf.drain(..=pos).collect();
    line.pop();
    if line.ends_with(b"\r") {
        line.pop();
    }
    if line.len() > maximum {
        return Err(BrowserMcpError::Capacity);
    }
    Ok(Some(line))
}

pub(super) fn spawn_parent_watch(pid: u32) {
    let _ = std::thread::Builder::new()
        .name("sage-browser-mcp-watch".into())
        .spawn(move || {
            #[cfg(windows)]
            {
                use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
                use windows_sys::Win32::System::Threading::{
                    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
                };
                // SAFETY: `OpenProcess` with `PROCESS_SYNCHRONIZE` returns null or a valid waitable handle.
                let parent = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
                if !parent.is_null() {
                    // SAFETY: `parent` is a valid synchronization handle owned by this thread.
                    while unsafe { WaitForSingleObject(parent, 500) } != WAIT_OBJECT_0 {}
                    // SAFETY: `parent` is closed once before process exit.
                    unsafe { CloseHandle(parent) };
                    std::process::exit(1);
                }
            }
            #[cfg(unix)]
            {
                if let Ok(raw_pid) = libc::pid_t::try_from(pid)
                    && raw_pid > 0
                {
                    loop {
                        std::thread::sleep(Duration::from_millis(500));
                        // SAFETY: `kill(pid, 0)` checks process existence without sending a signal.
                        let alive = unsafe { libc::kill(raw_pid, 0) } == 0
                            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                        if !alive {
                            std::process::exit(1);
                        }
                    }
                }
            }
            #[cfg(not(any(windows, unix)))]
            let _ = pid;
        });
}
