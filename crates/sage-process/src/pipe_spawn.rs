//! Spawns a contained Windows child process with two inherited anonymous OS pipes wired to
//! MSVCRT file descriptors 3 (child reads from parent) and 4 (child writes to parent),
//! used by Chromium's `--remote-debugging-pipe` transport so no TCP port is opened (`W1`).

use std::fs::File;
use std::mem::size_of;
use std::os::windows::io::FromRawHandle as _;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    GENERIC_READ, GENERIC_WRITE, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
    SetHandleInformation, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::JobObjects::{
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JobObjectBasicProcessIdList, QueryInformationJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
    ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

use crate::error::LaunchError;
use crate::handle::NativeHandle;
use crate::job::JobBoundary;

/// Spawned Windows child process contained in a `JobBoundary`, communicating over fd 3 / fd 4 pipes.
pub struct PipedProcess {
    process: NativeHandle,
    pid: u32,
    job: Option<JobBoundary>,
}

impl PipedProcess {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn is_alive(&mut self) -> bool {
        // SAFETY: `self.process` is a live owned Windows process handle.
        unsafe { WaitForSingleObject(self.process.raw(), 0) == WAIT_TIMEOUT }
    }

    /// Best-effort bounded list of live member PIDs inside this child's Job
    /// (for RSS telemetry/memory accounting only; never used for teardown convergence).
    pub fn member_pids(&self) -> Vec<u32> {
        let mut pids = self
            .job
            .as_ref()
            .map(|j| query_job_member_pids(j.raw()))
            .unwrap_or_default();
        if pids.is_empty() {
            pids.push(self.pid);
        }
        pids
    }

    pub fn terminate(&mut self) {
        let job = self.job.take();
        if let Some(ref job) = job {
            let _ = job.terminate();
        }
        // SAFETY: `self.process` is an owned process handle; terminating and waiting is valid.
        unsafe {
            let _ = TerminateProcess(self.process.raw(), 1);
            let _ = WaitForSingleObject(self.process.raw(), 1000);
        }
        // BB18 (Y7): wait up to 1 s for all Job child processes to exit before releasing locks.
        if let Some(job) = job {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            while !query_job_member_pids(job.raw()).is_empty()
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }
    }
}

impl Drop for PipedProcess {
    fn drop(&mut self) {
        self.terminate();
    }
}

static PIPE_SPAWN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Serializes child process spawns that may inherit handles alongside `spawn_with_fd34_pipes` (`P2-4`).
pub fn with_spawn_lock<R>(f: impl FnOnce() -> R) -> R {
    let _guard = PIPE_SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f()
}

/// Spawns `program` with `args` and anonymous pipes attached to CRT fd 3 (read) and fd 4 (write),
/// assigned to a `JobBoundary` before main-thread resume.
pub fn spawn_with_fd34_pipes(
    program: &Path,
    args: &[String],
    job_process_limit: u32,
) -> Result<(PipedProcess, File, File), LaunchError> {
    let _spawn_guard = PIPE_SPAWN_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (child_read, parent_write) = create_anon_pipe()?;
    let (parent_read, child_write) = create_anon_pipe()?;
    let nul = open_nul()?;

    let mut inherit_list: [HANDLE; 3] = [nul.raw(), child_read.raw(), child_write.raw()];
    let mut attr_list = AttrList::for_handles(&mut inherit_list)?;
    let mut crt_block = build_crt_fd34_block(child_read.raw(), child_write.raw());

    // SAFETY: `STARTUPINFOEXW` is a plain Win32 C struct where all-zero is valid before setting `cb`.
    let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb =
        u32::try_from(std::mem::size_of::<STARTUPINFOEXW>()).map_err(|_| LaunchError::Io)?;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = nul.raw();
    si.StartupInfo.hStdOutput = nul.raw();
    si.StartupInfo.hStdError = nul.raw();
    si.StartupInfo.cbReserved2 = u16::try_from(crt_block.len()).map_err(|_| LaunchError::Io)?;
    si.StartupInfo.lpReserved2 = crt_block.as_mut_ptr();
    si.lpAttributeList = attr_list.as_mut_ptr();

    let mut cmd_line = build_win_command_line(program, args);
    // SAFETY: `PROCESS_INFORMATION` is a plain Win32 C output struct.
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let flags = CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | crate::console::CREATION_FLAGS;
    // P2-5: Win32 `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` requires `HANDLE_FLAG_INHERIT` on the
    // listed handles, and MSVCRT's `lpReserved2` fd 3/4 block is copied inside `CreateProcessW`.
    // Keep the inheritable window strictly to the single `CreateProcessW` call and close all
    // three child handles immediately afterward before Job setup or ResumeThread.
    set_inheritable(nul.raw())?;
    set_inheritable(child_read.raw())?;
    set_inheritable(child_write.raw())?;
    // SAFETY: `cmd_line` is a mutable NUL-terminated UTF-16 buffer; `si`, `attr_list`, and
    // `crt_block` stay alive and valid for the duration of `CreateProcessW`.
    let created = unsafe {
        CreateProcessW(
            null(),
            cmd_line.as_mut_ptr(),
            null(),
            null(),
            1,
            flags,
            null(),
            null(),
            &raw const si.StartupInfo,
            &raw mut pi,
        )
    };
    drop(attr_list);
    drop(child_read);
    drop(child_write);
    drop(nul);
    if created == 0 {
        return Err(LaunchError::Io);
    }
    // SAFETY: `CreateProcessW` succeeded and returned newly owned process and thread handles.
    let proc_handle = unsafe { NativeHandle::new(pi.hProcess) }?;
    // SAFETY: `CreateProcessW` succeeded and returned newly owned thread handle.
    let thread_handle = unsafe { NativeHandle::new(pi.hThread) }?;

    let job = match JobBoundary::create(job_process_limit) {
        Ok(job) => {
            // SAFETY: `proc_handle` is a live owned process handle created above.
            if unsafe { job.assign(proc_handle.raw()) }.is_err() {
                // SAFETY: `proc_handle` is owned by us and failed containment setup.
                unsafe { TerminateProcess(proc_handle.raw(), 1) };
                return Err(LaunchError::ContainmentFailure);
            }
            Some(job)
        }
        Err(e) => {
            // SAFETY: `proc_handle` is owned by us and failed containment setup.
            unsafe { TerminateProcess(proc_handle.raw(), 1) };
            return Err(e);
        }
    };
    // SAFETY: `thread_handle` is the live suspended main thread handle returned by `CreateProcessW`.
    if unsafe { ResumeThread(thread_handle.raw()) } == u32::MAX {
        // SAFETY: `proc_handle` is owned by us and failed resume.
        unsafe { TerminateProcess(proc_handle.raw(), 1) };
        return Err(LaunchError::Io);
    }
    drop(thread_handle);

    // SAFETY: both raw pipe handles are uniquely transferred out of `NativeHandle` into `File`.
    let to_child = unsafe { File::from_raw_handle(parent_write.into_raw().cast()) };
    // SAFETY: both raw pipe handles are uniquely transferred out of `NativeHandle` into `File`.
    let from_child = unsafe { File::from_raw_handle(parent_read.into_raw().cast()) };
    Ok((
        PipedProcess {
            process: proc_handle,
            pid: pi.dwProcessId,
            job,
        },
        to_child,
        from_child,
    ))
}

fn quote_win_arg(arg: &str, out: &mut String) {
    let needs_quotes = arg.is_empty() || arg.bytes().any(|b| b == b' ' || b == b'\t' || b == b'"');
    if !needs_quotes {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..backslashes * 2 + 1 {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..backslashes * 2 {
        out.push('\\');
    }
    out.push('"');
}

fn build_win_command_line(program: &Path, args: &[String]) -> Vec<u16> {
    let mut cmd = String::new();
    quote_win_arg(&program.to_string_lossy(), &mut cmd);
    for arg in args {
        cmd.push(' ');
        quote_win_arg(arg, &mut cmd);
    }
    cmd.encode_utf16().chain(std::iter::once(0)).collect()
}

fn build_crt_fd34_block(child_read: HANDLE, child_write: HANDLE) -> Vec<u8> {
    const FOPEN_FPIPE: u8 = 0x01 | 0x08;
    let count: u32 = 5;
    let mut buf = Vec::with_capacity(4 + 5 + 5 * std::mem::size_of::<usize>());
    buf.extend_from_slice(&count.to_le_bytes());
    buf.extend_from_slice(&[0u8, 0, 0, FOPEN_FPIPE, FOPEN_FPIPE]);
    for h in [
        INVALID_HANDLE_VALUE as usize,
        INVALID_HANDLE_VALUE as usize,
        INVALID_HANDLE_VALUE as usize,
        child_read as usize,
        child_write as usize,
    ] {
        buf.extend_from_slice(&h.to_le_bytes());
    }
    buf
}

fn create_anon_pipe() -> Result<(NativeHandle, NativeHandle), LaunchError> {
    let (mut read_h, mut write_h): (HANDLE, HANDLE) = (null_mut(), null_mut());
    // SAFETY: `read_h` and `write_h` are valid writable out-pointers for `CreatePipe`.
    if unsafe { CreatePipe(&raw mut read_h, &raw mut write_h, null(), 0) } == 0 {
        return Err(LaunchError::Io);
    }
    // SAFETY: `CreatePipe` succeeded and returned newly owned kernel handles.
    let r = unsafe { NativeHandle::new(read_h) }?;
    // SAFETY: `CreatePipe` succeeded and returned newly owned kernel handles.
    let w = unsafe { NativeHandle::new(write_h) }?;
    Ok((r, w))
}

fn set_inheritable(handle: HANDLE) -> Result<(), LaunchError> {
    // SAFETY: `handle` is a valid kernel handle owned by the caller.
    if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
        return Err(LaunchError::Io);
    }
    Ok(())
}

fn open_nul() -> Result<NativeHandle, LaunchError> {
    let nul: Vec<u16> = "NUL\0".encode_utf16().collect();
    // SAFETY: `nul` is a NUL-terminated UTF-16 string valid for `CreateFileW`.
    let raw = unsafe {
        CreateFileW(
            nul.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    // SAFETY: `raw` is a newly created kernel handle (or INVALID_HANDLE_VALUE, rejected by `new`).
    unsafe { NativeHandle::new(raw) }
}

struct AttrList {
    buf: Vec<u8>,
}

impl AttrList {
    fn for_handles(handles: &mut [HANDLE]) -> Result<Self, LaunchError> {
        let mut size: usize = 0;
        // SAFETY: First call queries required buffer size for 1 attribute.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &raw mut size) };
        if size == 0 {
            return Err(LaunchError::Io);
        }
        let mut buf = vec![0u8; size];
        // SAFETY: `buf` has the exact byte capacity reported by Windows.
        if unsafe {
            InitializeProcThreadAttributeList(buf.as_mut_ptr().cast(), 1, 0, &raw mut size)
        } == 0
        {
            return Err(LaunchError::Io);
        }
        let this = Self { buf };
        // SAFETY: `this.buf` is an initialized attribute list and `handles` outlives `CreateProcessW`.
        if unsafe {
            UpdateProcThreadAttribute(
                this.buf.as_ptr() as *mut _,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_mut_ptr().cast(),
                std::mem::size_of_val(handles),
                null_mut(),
                null_mut(),
            )
        } == 0
        {
            return Err(LaunchError::Io);
        }
        Ok(this)
    }

    fn as_mut_ptr(&mut self) -> *mut std::ffi::c_void {
        self.buf.as_mut_ptr().cast()
    }
}

impl Drop for AttrList {
    fn drop(&mut self) {
        // SAFETY: `self.buf` was successfully initialized by `InitializeProcThreadAttributeList`.
        unsafe { DeleteProcThreadAttributeList(self.buf.as_mut_ptr().cast()) };
    }
}

fn query_job_member_pids(job: HANDLE) -> Vec<u32> {
    const MAX_PIDS: usize = 64;
    #[repr(C)]
    struct PidListBuf {
        header: JOBOBJECT_BASIC_PROCESS_ID_LIST,
        extra: [usize; MAX_PIDS - 1],
    }
    let mut buf = PidListBuf {
        header: JOBOBJECT_BASIC_PROCESS_ID_LIST {
            NumberOfAssignedProcesses: 0,
            NumberOfProcessIdsInList: 0,
            ProcessIdList: [0; 1],
        },
        extra: [0; MAX_PIDS - 1],
    };
    let Ok(len) = u32::try_from(size_of::<PidListBuf>()) else {
        return Vec::new();
    };
    // SAFETY: `job` is a live Job handle owned by `JobBoundary` and `buf` holds up to `MAX_PIDS`.
    let ok = unsafe {
        QueryInformationJobObject(
            job,
            JobObjectBasicProcessIdList,
            (&raw mut buf).cast(),
            len,
            null_mut(),
        )
    };
    if ok == 0 {
        return Vec::new();
    }
    let count = (buf.header.NumberOfProcessIdsInList as usize).min(MAX_PIDS);
    let mut out = Vec::with_capacity(count);
    if count > 0
        && let Ok(pid) = u32::try_from(buf.header.ProcessIdList[0])
    {
        out.push(pid);
    }
    for &raw in buf.extra.iter().take(count.saturating_sub(1)) {
        if let Ok(pid) = u32::try_from(raw) {
            out.push(pid);
        }
    }
    out
}
