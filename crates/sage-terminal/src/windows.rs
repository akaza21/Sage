use std::{
    fs::File,
    io::{Read, Write},
    mem::size_of,
    os::windows::{ffi::OsStrExt, io::FromRawHandle},
    path::Path,
    ptr::{null, null_mut},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use sage_process::job::JobBoundary;
use sage_project::ProjectRootAuthority;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole},
        JobObjects::IsProcessInJob,
        Pipes::CreatePipe,
        Threading::{
            CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, INFINITE,
            InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
            TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

use crate::{
    backend::{TerminalFactory, TerminalProcess, TerminalSpawnFailure},
    output::TerminalOutputBuffer,
    types::{OUTPUT_CHUNK_BYTES, TerminalError},
};

use environment::{checked_cmd_local_dos_path, environment_block, resolve_windows_shell};

const DESCENDANT_LIMIT: u32 = 128;
const SETTLE_DEADLINE: Duration = Duration::from_secs(3);
const CTRL_L: &[u8] = b"\x0c";
const CTRL_END_CTRL_HOME_CLS: &[u8] = b"\x1b[1;5F\x1b[1;5Hcls\r";

pub(crate) struct ConPtyFactory;

impl TerminalFactory for ConPtyFactory {
    fn spawn(
        &self,
        root: &ProjectRootAuthority,
        columns: u16,
        rows: u16,
        output: TerminalOutputBuffer,
        shell_override: Option<&str>,
    ) -> Result<Box<dyn TerminalProcess>, TerminalSpawnFailure> {
        root.revalidate().map_err(|_| TerminalError::InvalidScope)?;
        let shell = resolve_windows_shell(shell_override)?;
        let cwd = checked_cmd_local_dos_path(root.as_path())?;
        let shell_wide = wide(&shell);
        let root_wide = wide(&cwd);
        if shell_wide.len() > 32_767 || root_wide.len() > 32_767 {
            return Err(TerminalError::Backend.into());
        }
        let mut command = wide_text(&format!("\"{}\"", shell.to_string_lossy()));
        let environment = environment_block()?;
        let (input_read, input_write) = pipe()?;
        let (output_read, output_write) = pipe()?;
        let mut pseudo = 0;
        let size = COORD {
            X: columns as i16,
            Y: rows as i16,
        };
        // SAFETY: both pipe handles are live and `pseudo` is a valid out-pointer for the console.
        if unsafe { CreatePseudoConsole(size, input_read.0, output_write.0, 0, &mut pseudo) } < 0 {
            return Err(TerminalError::Backend.into());
        }
        let pseudo = PseudoConsole(pseudo);
        drop(input_read);
        drop(output_write);
        let job = JobBoundary::create(DESCENDANT_LIMIT).map_err(|_| TerminalError::Backend)?;
        let attributes = AttributeList::new(pseudo.0)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        startup.lpAttributeList = attributes.pointer;
        let mut created = PROCESS_INFORMATION::default();
        let launch = sage_process::spawn::Launch::begin();
        // SAFETY: every pointer targets a live NUL-terminated buffer or struct here.
        let launched = unsafe {
            CreateProcessW(
                shell_wide.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                environment.as_ptr().cast(),
                root_wide.as_ptr(),
                (&raw const startup.StartupInfo),
                &mut created,
            )
        };
        if launched == 0 {
            return Err(TerminalError::Backend.into());
        }
        // SAFETY: CreateProcessW returned this live process handle.
        unsafe { launch.end_with_sage(created.hProcess) };
        drop(launch);
        let process = Arc::new(Handle(created.hProcess));
        let thread = Handle(created.hThread);
        let pseudo = Arc::new(Mutex::new(Some(pseudo)));
        let mut running = ConPtyProcess {
            shell_path: shell.to_string_lossy().into_owned(),
            job,
            process,
            thread,
            assigned: false,
            pseudo: Arc::clone(&pseudo),
            input: Some(input_write.into_file()),
            output_thread: None,
            exit_thread: None,
        };
        if contain_and_resume(&mut running, |job, process| {
            // SAFETY: `process` is the live handle of the suspended child.
            unsafe { job.assign(process) }.map_err(|_| TerminalError::Backend)
        })
        .is_err()
        {
            return match running.abort_launch() {
                Ok(()) => Err(TerminalError::Backend.into()),
                Err(_) => Err(TerminalSpawnFailure::Retained(Box::new(running))),
            };
        }
        // ConPTY keeps the output pipe write end open until `ClosePseudoConsole`.
        // Closing `PseudoConsole` once the child exits flushes remaining buffered
        // output and signals EOF to `output_thread`, preserving strict append-before-exit order.
        let exit_process = Arc::clone(&running.process);
        let exit_pseudo = Arc::clone(&pseudo);
        running.exit_thread = Some(std::thread::spawn(move || {
            // SAFETY: `exit_process` owns a live process handle until all `Arc` clones drop.
            let _ = unsafe { WaitForSingleObject(exit_process.0, INFINITE) };
            let closed = exit_pseudo
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .take();
            drop(closed);
        }));
        let mut output_file = output_read.into_file();
        running.output_thread = Some(std::thread::spawn(move || {
            let mut chunk = [0_u8; OUTPUT_CHUNK_BYTES];
            loop {
                match output_file.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        if output.append(&chunk[..count]).is_err() {
                            break;
                        }
                    }
                }
            }
            output.mark_exited();
        }));
        Ok(Box::new(running))
    }
}

struct ConPtyProcess {
    shell_path: String,
    job: JobBoundary,
    process: Arc<Handle>,
    thread: Handle,
    assigned: bool,
    pseudo: Arc<Mutex<Option<PseudoConsole>>>,
    input: Option<File>,
    output_thread: Option<std::thread::JoinHandle<()>>,
    exit_thread: Option<std::thread::JoinHandle<()>>,
}

fn contain_and_resume(
    running: &mut ConPtyProcess,
    assign: impl FnOnce(&JobBoundary, HANDLE) -> Result<(), TerminalError>,
) -> Result<(), TerminalError> {
    assign(&running.job, running.process.0)?;
    let mut member = 0;
    // SAFETY: the process and job handles are live and `member` is a valid out-pointer.
    if unsafe { IsProcessInJob(running.process.0, running.job.raw(), &mut member) } == 0
        || member == 0
    {
        return Err(TerminalError::Backend);
    }
    running.assigned = true;
    // SAFETY: `running.thread` is the live primary thread handle of the suspended child.
    if unsafe { ResumeThread(running.thread.0) } == u32::MAX {
        return Err(TerminalError::Backend);
    }
    Ok(())
}

impl ConPtyProcess {
    fn exited(&self) -> Result<bool, TerminalError> {
        // SAFETY: `self.process` is a live process handle owned by this value.
        match unsafe { WaitForSingleObject(self.process.0, 0) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            _ => Err(TerminalError::Backend),
        }
    }

    fn abort_launch(&mut self) -> Result<(), TerminalError> {
        // SAFETY: `self.process` is a live process handle owned by this value.
        let _ = unsafe { TerminateProcess(self.process.0, 1) };
        // SAFETY: `self.process` is a live process handle owned by this value.
        if unsafe { WaitForSingleObject(self.process.0, SETTLE_DEADLINE.as_millis() as u32) }
            != WAIT_OBJECT_0
        {
            return Err(TerminalError::Backend);
        }
        if self.assigned {
            let _ = self.job.terminate();
        }
        self.job
            .wait_for_zero(DESCENDANT_LIMIT, Instant::now() + SETTLE_DEADLINE)
            .map_err(|_| TerminalError::Backend)?;
        self.input.take();
        let closed = self
            .pseudo
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        drop(closed);
        Ok(())
    }
}

impl TerminalProcess for ConPtyProcess {
    fn shell_path(&self) -> &str {
        &self.shell_path
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), TerminalError> {
        if self.exited()? {
            return Err(TerminalError::Ended);
        }
        let result = self
            .input
            .as_mut()
            .ok_or(TerminalError::UnknownSession)?
            .write_all(bytes);
        if result.is_err() {
            return Err(if self.exited()? {
                TerminalError::Ended
            } else {
                TerminalError::Backend
            });
        }
        Ok(())
    }

    fn resize(&mut self, columns: u16, rows: u16) -> Result<(), TerminalError> {
        let guard = self.pseudo.lock().map_err(|_| TerminalError::Backend)?;
        let pseudo = guard.as_ref().ok_or(TerminalError::Ended)?;
        let size = COORD {
            X: columns as i16,
            Y: rows as i16,
        };
        // SAFETY: `pseudo` is a live pseudoconsole guarded by `self.pseudo`.
        if unsafe { ResizePseudoConsole(pseudo.0, size) } < 0 {
            Err(TerminalError::Backend)
        } else {
            Ok(())
        }
    }

    fn clear_at_prompt(&mut self) -> Result<(), TerminalError> {
        let running = self.job.active_processes(DESCENDANT_LIMIT);
        if running.map_err(|_| TerminalError::Backend)? != 1 {
            return Ok(());
        }
        let shell = Path::new(&self.shell_path).file_stem();
        let is_cmd = shell.is_some_and(|name| name.eq_ignore_ascii_case("cmd"));
        self.write(if is_cmd {
            CTRL_END_CTRL_HOME_CLS
        } else {
            CTRL_L
        })
    }

    fn terminate(&mut self) -> Result<(), TerminalError> {
        if !self.assigned {
            return self.abort_launch();
        }
        let _ = (&self.process, &self.thread);
        self.job.terminate().map_err(|_| TerminalError::Backend)?;
        self.job
            .wait_for_zero(DESCENDANT_LIMIT, Instant::now() + SETTLE_DEADLINE)
            .map_err(|_| TerminalError::Backend)?;
        self.input.take();
        let closed = self
            .pseudo
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        drop(closed);
        if let Some(thread) = self.exit_thread.take() {
            thread.join().map_err(|_| TerminalError::Backend)?;
        }
        if let Some(thread) = self.output_thread.take() {
            thread.join().map_err(|_| TerminalError::Backend)?;
        }
        Ok(())
    }
}

impl Drop for ConPtyProcess {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}

struct Handle(HANDLE);

// SAFETY: kernel handles may be used and closed from any thread; this wrapper owns one.
unsafe impl Send for Handle {}
// SAFETY: Windows `HANDLE` values are safe to share across threads for WaitForSingleObject.
unsafe impl Sync for Handle {}

impl Handle {
    fn into_file(mut self) -> File {
        let raw = self.0;
        self.0 = null_mut();
        // SAFETY: the live handle moves into the `File`; nulling it skips Drop.
        unsafe { File::from_raw_handle(raw) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: the handle is valid and solely owned, so it is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

struct PseudoConsole(HPCON);

// SAFETY: a pseudoconsole handle may be resized and closed from any thread; this owns one.
unsafe impl Send for PseudoConsole {}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: the pseudoconsole is valid and solely owned, so it is closed once.
            unsafe { ClosePseudoConsole(self.0) };
        }
    }
}

struct AttributeList {
    _storage: Vec<usize>,
    pointer: *mut core::ffi::c_void,
}

impl AttributeList {
    fn new(pseudo: HPCON) -> Result<Self, TerminalError> {
        let mut bytes = 0_usize;
        // SAFETY: a null list with a valid `bytes` out-pointer only queries the required size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
        if bytes == 0 {
            return Err(TerminalError::Backend);
        }
        let mut storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        let pointer = storage.as_mut_ptr().cast();
        // SAFETY: `pointer` addresses `storage`, sized from the queried `bytes`.
        if unsafe { InitializeProcThreadAttributeList(pointer, 1, 0, &mut bytes) } == 0 {
            return Err(TerminalError::Backend);
        }
        // SAFETY: `pointer` is an initialized list and `pseudo` stays alive while the list is used.
        if unsafe {
            UpdateProcThreadAttribute(
                pointer,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                pseudo as *const core::ffi::c_void,
                size_of::<HPCON>(),
                null_mut(),
                null(),
            )
        } == 0
        {
            // SAFETY: `pointer` was initialized above and is not used again after deletion.
            unsafe { DeleteProcThreadAttributeList(pointer) };
            return Err(TerminalError::Backend);
        }
        Ok(Self {
            _storage: storage,
            pointer,
        })
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: `pointer` was initialized in `new` and its storage is still owned by this value.
        unsafe { DeleteProcThreadAttributeList(self.pointer) };
    }
}

fn pipe() -> Result<(Handle, Handle), TerminalError> {
    let mut read = null_mut();
    let mut write = null_mut();
    // SAFETY: `read` and `write` are valid out-pointers and default security is requested.
    if unsafe { CreatePipe(&mut read, &mut write, null(), 0) } == 0 {
        return Err(TerminalError::Backend);
    }
    Ok((Handle(read), Handle(write)))
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn wide_text(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

mod environment;
