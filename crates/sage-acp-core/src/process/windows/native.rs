use std::fs::File;
use std::mem::size_of;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    DeleteProcThreadAttributeList, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, UpdateProcThreadAttribute,
};

use sage_process::{error::LaunchError, handle::NativeHandle};

pub(super) struct AttributeList {
    _storage: Vec<usize>,
    pub(super) pointer: LPPROC_THREAD_ATTRIBUTE_LIST,
}

impl AttributeList {
    pub(super) fn handles(handles: &[HANDLE; 3]) -> Result<Self, LaunchError> {
        let mut bytes = 0_usize;
        // SAFETY: the first call obtains the required allocation size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
        if bytes == 0 {
            return Err(LaunchError::ContainmentFailure);
        }
        let mut storage = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        let pointer = storage.as_mut_ptr().cast();
        // SAFETY: storage is aligned and has the size returned above.
        if unsafe { InitializeProcThreadAttributeList(pointer, 1, 0, &mut bytes) } == 0 {
            return Err(LaunchError::ContainmentFailure);
        }
        // SAFETY: pointer is initialized and the value is exactly three HANDLEs.
        if unsafe {
            UpdateProcThreadAttribute(
                pointer,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(handles),
                null_mut(),
                null(),
            )
        } == 0
        {
            // SAFETY: successful initialization must be paired with deletion.
            unsafe { DeleteProcThreadAttributeList(pointer) };
            return Err(LaunchError::ContainmentFailure);
        }
        Ok(Self {
            _storage: storage,
            pointer,
        })
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: pointer was successfully initialized and is uniquely owned.
        unsafe { DeleteProcThreadAttributeList(self.pointer) };
    }
}

/// Sage's ends of a child's stdin, stdout and stderr, and the child's own.
pub(super) fn stdio() -> Result<([File; 3], [NativeHandle; 3]), LaunchError> {
    let (child_stdin, stdin) = pipe(false)?;
    let (child_stdout, stdout) = pipe(true)?;
    let (child_stderr, stderr) = pipe(true)?;
    Ok((
        [stdin, stdout, stderr],
        [child_stdin, child_stdout, child_stderr],
    ))
}

fn pipe(parent_reads: bool) -> Result<(NativeHandle, File), LaunchError> {
    let security = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).map_err(|_| LaunchError::Io)?,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: output pointers and security structure are valid.
    if unsafe { CreatePipe(&mut read, &mut write, &security, 65_536) } == 0 {
        return Err(LaunchError::Io);
    }
    // SAFETY: CreatePipe returned both new handles to this caller only.
    let read = unsafe { NativeHandle::new(read) }?;
    // SAFETY: as above.
    let write = unsafe { NativeHandle::new(write) }?;
    let (child, parent) = if parent_reads {
        (write, read)
    } else {
        (read, write)
    };
    // SAFETY: parent is live; clearing inherit prevents ambient inheritance.
    if unsafe { SetHandleInformation(parent.raw(), HANDLE_FLAG_INHERIT, 0) } == 0 {
        return Err(LaunchError::ContainmentFailure);
    }
    // SAFETY: ownership of the handle transfers exactly once to File.
    let file = unsafe { File::from_raw_handle(parent.into_raw() as RawHandle) };
    Ok((child, file))
}
