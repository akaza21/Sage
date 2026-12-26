use std::{fs::File, mem::size_of, ptr::null};

use sage_process::{error::LaunchError, handle::NativeHandle};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, EXTENDED_STARTUPINFO_PRESENT,
    PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use super::native::{AttributeList, stdio};

/// A created root whose primary thread stays suspended until its caller has
/// contained it, checked its executable and resumed it.
pub(super) struct Suspended {
    pub(super) root: (NativeHandle, Result<NativeHandle, LaunchError>),
    pub(super) stdio: [File; 3],
}

/// Callers supply only already-validated UTF-16 application, command, cwd and
/// environment data.
pub(super) fn create(
    application: &[u16],
    command_line: &mut [u16],
    cwd: &[u16],
    environment: Option<&[u16]>,
) -> Result<Suspended, LaunchError> {
    let launch = sage_process::spawn::Launch::begin();
    let (stdio, child_stdio) = stdio()?;
    let child_handles = child_stdio.each_ref().map(NativeHandle::raw);
    let attributes = AttributeList::handles(&child_handles)?;
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb =
        u32::try_from(size_of::<STARTUPINFOEXW>()).map_err(|_| LaunchError::ContainmentFailure)?;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    [
        startup.StartupInfo.hStdInput,
        startup.StartupInfo.hStdOutput,
        startup.StartupInfo.hStdError,
    ] = child_handles;
    startup.lpAttributeList = attributes.pointer;
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: caller supplied terminated UTF-16 buffers; this function owns
    // the restricted stdio and startup attribute list for the call.
    if unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED
                | CREATE_UNICODE_ENVIRONMENT
                | EXTENDED_STARTUPINFO_PRESENT
                | sage_process::console::CREATION_FLAGS,
            environment.map_or(null(), |value| value.as_ptr().cast()),
            cwd.as_ptr(),
            (&raw const startup.StartupInfo),
            &mut info,
        )
    } == 0
    {
        return Err(LaunchError::Io);
    }
    drop(child_stdio);
    // SAFETY: CreateProcessW returned this live process handle.
    unsafe { launch.end_with_sage(info.hProcess) };
    // SAFETY: CreateProcessW returned this new handle to this caller only.
    let thread = unsafe { NativeHandle::new(info.hThread) };
    // SAFETY: as above.
    let process = unsafe { NativeHandle::new(info.hProcess) }?;
    Ok(Suspended {
        root: (process, thread),
        stdio,
    })
}
