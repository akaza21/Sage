use super::{
    BrowserMcpError, BrowserMcpServer, BrowserMcpSessionState, BrowserMcpToken, MessagePipe,
    relay_stdio,
};
use crate::BrowserCapability;
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_MORE_DATA, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING,
    GetLastError, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IMPERSONATION,
    SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_NOWAIT, PIPE_READMODE_MESSAGE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PeekNamedPipe, SetNamedPipeHandleState,
    WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

const PIPE_PREFIX: &str = r"\\.\pipe\sage-browser-mcp-";
const PIPE_BYTES: u32 = (2 * 1024 * 1024) + 1;
const ENV_PIPE: &str = "SAGE_BROWSER_MCP_PIPE";
const ENV_PID: &str = "SAGE_BROWSER_MCP_HOST_PID";
const ENV_SESSION: &str = "SAGE_BROWSER_MCP_SESSION";
const ENV_TOKEN: &str = "SAGE_BROWSER_MCP_TOKEN";

mod host;
mod security;
use security::{PipeSecurity, current_user_sid};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn ConnectNamedPipe(pipe: *mut c_void, overlapped: *mut c_void) -> i32;
}

pub struct BrowserMcpPipeHost {
    name: String,
    pipe: Pipe,
}

impl BrowserMcpPipeHost {
    pub fn bind() -> Result<Self, BrowserMcpError> {
        let name = format!("{PIPE_PREFIX}{}", uuid::Uuid::new_v4().simple());
        let security = PipeSecurity::new(&current_user_sid()?)?;
        let wide = wide(&name);
        // SAFETY: `wide` is NUL-terminated UTF-16 and `security.attributes` points to live SD/ACL buffers.
        let handle = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_MESSAGE
                    | PIPE_READMODE_MESSAGE
                    | PIPE_NOWAIT
                    | PIPE_REJECT_REMOTE_CLIENTS,
                2,
                PIPE_BYTES,
                PIPE_BYTES,
                50,
                &security.attributes,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(BrowserMcpError::Unavailable);
        }
        Ok(Self {
            name,
            // SAFETY: `handle` is a newly created valid pipe handle with no other owner.
            pipe: Pipe::new(unsafe { File::from_raw_handle(handle.cast()) }),
        })
    }

    pub fn child_environment(
        &self,
        session_id: &str,
        token: BrowserMcpToken,
    ) -> [(String, String); 4] {
        [
            (ENV_PIPE.into(), self.name.clone()),
            (ENV_PID.into(), std::process::id().to_string()),
            (ENV_SESSION.into(), session_id.into()),
            (ENV_TOKEN.into(), token.into_env_value()),
        ]
    }

    pub fn serve<P: BrowserCapability>(
        self,
        server: &mut BrowserMcpServer<P>,
        session_id: &str,
        session_state: impl Fn() -> BrowserMcpSessionState,
    ) -> Result<(), BrowserMcpError> {
        host::serve(self, server, session_id, session_state)
    }
}

#[expect(
    clippy::print_stderr,
    reason = "the stdio helper process reports its failure on its own stderr before exiting"
)]
pub fn run_stdio_helper_if_requested() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 1 || args[0] != sage_acp_core::HELPER_ARGUMENT {
        return;
    }
    let result = run_stdio_helper();
    if let Err(error) = &result {
        eprintln!("sage-browser helper exited with code 1: {error:?}");
    }
    std::process::exit(if result.is_ok() { 0 } else { 1 });
}

fn run_stdio_helper() -> Result<(), BrowserMcpError> {
    let name = std::env::var(ENV_PIPE).map_err(|_| BrowserMcpError::Unauthorized)?;
    let pid = std::env::var(ENV_PID)
        .map_err(|_| BrowserMcpError::Unauthorized)?
        .parse::<u32>()
        .map_err(|_| BrowserMcpError::Unauthorized)?;
    let session = std::env::var(ENV_SESSION).map_err(|_| BrowserMcpError::Unauthorized)?;
    let token = BrowserMcpToken::from_env_value(
        std::env::var(ENV_TOKEN).map_err(|_| BrowserMcpError::Unauthorized)?,
    )?;
    let mut pipe = connect_client(&name, pid, Instant::now() + Duration::from_secs(10))?;
    let probe = pipe
        .file
        .try_clone()
        .map_err(|_| BrowserMcpError::Unavailable)?;
    std::thread::spawn(move || {
        // SAFETY: `OpenProcess` with `PROCESS_SYNCHRONIZE` takes a PID and returns either null or a valid handle.
        let parent = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        loop {
            if !pipe_alive(&probe) {
                if !parent.is_null() {
                    // SAFETY: `parent` was returned by `OpenProcess` above and is closed once before exit.
                    unsafe { CloseHandle(parent) };
                }
                std::process::exit(1);
            }
            if !parent.is_null() {
                // SAFETY: `parent` is a valid synchronization handle owned by this thread.
                if unsafe { WaitForSingleObject(parent, 500) } == WAIT_OBJECT_0 {
                    // SAFETY: `parent` is closed once before exit.
                    unsafe { CloseHandle(parent) };
                    std::process::exit(1);
                }
            } else {
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    });
    relay_stdio(
        &mut pipe,
        &mut BufReader::new(std::io::stdin().lock()),
        &mut BufWriter::new(std::io::stdout().lock()),
        &session,
        token,
    )
}

fn pipe_alive(file: &File) -> bool {
    // SAFETY: `file` owns a live pipe handle; null outputs are allowed by `PeekNamedPipe`.
    unsafe {
        PeekNamedPipe(
            file.as_raw_handle().cast(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ) != 0
    }
}

const PIPE_IDLE_MIN_MS: u64 = 10;
const PIPE_IDLE_MAX_MS: u64 = 200;

fn next_idle_backoff_ms(current_ms: u64) -> u64 {
    (current_ms.saturating_mul(2)).clamp(PIPE_IDLE_MIN_MS, PIPE_IDLE_MAX_MS)
}

struct Pipe {
    file: File,
    idle_ms: u64,
}

impl Pipe {
    fn new(file: File) -> Self {
        Self {
            file,
            idle_ms: PIPE_IDLE_MIN_MS,
        }
    }

    fn raw_handle(&self) -> *mut c_void {
        self.file.as_raw_handle().cast()
    }
}

impl MessagePipe for Pipe {
    fn read(&mut self, maximum: usize) -> Result<Option<Vec<u8>>, BrowserMcpError> {
        let mut available = 0_u32;
        let mut left_in_message = 0_u32;
        // SAFETY: `self.file` owns a live pipe handle; out-pointers are valid aligned stack locals.
        let peeked = unsafe {
            PeekNamedPipe(
                self.raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                &mut left_in_message,
            )
        };
        if peeked == 0 {
            // SAFETY: `GetLastError` reads thread-local Win32 error state with no preconditions.
            return match unsafe { GetLastError() } {
                ERROR_NO_DATA | ERROR_PIPE_LISTENING => {
                    std::thread::sleep(Duration::from_millis(self.idle_ms));
                    self.idle_ms = next_idle_backoff_ms(self.idle_ms);
                    Ok(None)
                }
                _ => Err(BrowserMcpError::Unavailable),
            };
        }
        if available == 0 {
            std::thread::sleep(Duration::from_millis(self.idle_ms));
            self.idle_ms = next_idle_backoff_ms(self.idle_ms);
            return Ok(None);
        }
        self.idle_ms = PIPE_IDLE_MIN_MS;
        let pending = if left_in_message > 0 {
            left_in_message as usize
        } else {
            available as usize
        };
        if pending > maximum {
            return Err(BrowserMcpError::Capacity);
        }
        let alloc_len = pending
            .checked_add(1)
            .ok_or(BrowserMcpError::Capacity)?
            .min(maximum.checked_add(1).ok_or(BrowserMcpError::Capacity)?);
        let mut bytes = vec![0_u8; alloc_len];
        let mut read = 0_u32;
        // SAFETY: `self.file` is a live pipe handle; `bytes` and `&mut read` are valid writable buffers.
        if unsafe {
            ReadFile(
                self.raw_handle(),
                bytes.as_mut_ptr().cast(),
                bytes.len() as u32,
                &mut read,
                std::ptr::null_mut(),
            )
        } != 0
        {
            if read == 0 || read as usize > maximum {
                return Err(BrowserMcpError::Capacity);
            }
            bytes.truncate(read as usize);
            return Ok(Some(bytes));
        }
        // SAFETY: `GetLastError` reads thread-local Win32 error state with no preconditions.
        match unsafe { GetLastError() } {
            ERROR_NO_DATA | ERROR_PIPE_LISTENING => Ok(None),
            ERROR_MORE_DATA => Err(BrowserMcpError::Capacity),
            _ => Err(BrowserMcpError::Unavailable),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), BrowserMcpError> {
        if bytes.is_empty() || bytes.len() > PIPE_BYTES as usize {
            return Err(BrowserMcpError::Capacity);
        }
        let mut written = 0_u32;
        // SAFETY: `self.file` is a live pipe handle; `bytes` (<= `PIPE_BYTES`) and `&mut written` are valid.
        if unsafe {
            WriteFile(
                self.raw_handle(),
                bytes.as_ptr().cast(),
                bytes.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            )
        } == 0
            || written as usize != bytes.len()
        {
            return Err(BrowserMcpError::Unavailable);
        }
        Ok(())
    }
}

fn accept(
    pipe: &Pipe,
    session_state: &impl Fn() -> BrowserMcpSessionState,
) -> Result<(), BrowserMcpError> {
    let pending_deadline = Instant::now() + Duration::from_secs(30);
    let mut idle_ms = PIPE_IDLE_MIN_MS;
    loop {
        match session_state() {
            BrowserMcpSessionState::Pending if Instant::now() < pending_deadline => {
                std::thread::sleep(Duration::from_millis(idle_ms));
                idle_ms = next_idle_backoff_ms(idle_ms);
                continue;
            }
            BrowserMcpSessionState::Pending | BrowserMcpSessionState::Ended => {
                return Err(BrowserMcpError::Unavailable);
            }
            BrowserMcpSessionState::Live => {}
        }
        // SAFETY: `pipe` owns a live named-pipe server handle in non-overlapped (`PIPE_NOWAIT`) mode.
        if unsafe { ConnectNamedPipe(pipe.raw_handle(), std::ptr::null_mut()) } != 0 {
            return (session_state() == BrowserMcpSessionState::Live)
                .then_some(())
                .ok_or(BrowserMcpError::Unavailable);
        }
        // SAFETY: `GetLastError` reads this thread's last Win32 error code with no preconditions.
        match unsafe { GetLastError() } {
            ERROR_PIPE_CONNECTED => {
                return (session_state() == BrowserMcpSessionState::Live)
                    .then_some(())
                    .ok_or(BrowserMcpError::Unavailable);
            }
            ERROR_PIPE_LISTENING | ERROR_NO_DATA => {
                std::thread::sleep(Duration::from_millis(idle_ms));
                idle_ms = next_idle_backoff_ms(idle_ms);
            }
            _ => return Err(BrowserMcpError::Unavailable),
        }
    }
}

fn connect_client(
    name: &str,
    expected_pid: u32,
    deadline: Instant,
) -> Result<Pipe, BrowserMcpError> {
    validate_name(name)?;
    let wide = wide(name);
    loop {
        if Instant::now() >= deadline {
            return Err(BrowserMcpError::Unavailable);
        }
        // SAFETY: `wide` is a NUL-terminated UTF-16 pipe name live for the duration of the call.
        unsafe { WaitNamedPipeW(wide.as_ptr(), 25) };
        let candidate = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IMPERSONATION)
            .open(Path::new(name));
        if let Ok(file) = candidate {
            let mode = PIPE_READMODE_MESSAGE | PIPE_NOWAIT;
            let mut observed = 0_u32;
            // SAFETY: `file` owns a live pipe handle; `&mode` and `&mut observed` are valid aligned pointers.
            let ok = unsafe {
                SetNamedPipeHandleState(
                    file.as_raw_handle().cast(),
                    &mode,
                    std::ptr::null(),
                    std::ptr::null(),
                ) != 0
                    && GetNamedPipeServerProcessId(file.as_raw_handle().cast(), &mut observed) != 0
            };
            if !ok || observed != expected_pid {
                return Err(BrowserMcpError::Unauthorized);
            }
            return Ok(Pipe::new(file));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(all(any(test, feature = "test-support"), debug_assertions))]
pub fn connect_for_test(
    environment: &[(String, String); 4],
) -> Result<impl MessagePipe, BrowserMcpError> {
    connect_client(
        &environment[0].1,
        std::process::id(),
        Instant::now() + Duration::from_secs(2),
    )
}

fn validate_name(name: &str) -> Result<(), BrowserMcpError> {
    let suffix = name
        .strip_prefix(PIPE_PREFIX)
        .ok_or(BrowserMcpError::Unauthorized)?;
    if suffix.len() != 32
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(BrowserMcpError::Unauthorized);
    }
    Ok(())
}

fn wide(value: &str) -> Vec<u16> {
    std::ffi::OsStr::new(value)
        .encode_wide()
        .chain(Some(0))
        .collect()
}

#[cfg(test)]
mod tests;
