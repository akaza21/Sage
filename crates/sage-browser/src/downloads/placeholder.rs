use std::{
    fs::{File, OpenOptions},
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
};

use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, ReOpenFile,
        SetFileInformationByHandle,
    },
};

pub(super) fn create(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .access_mode(FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(path)
}

fn reopen(file: &File, access: u32, sharing: u32) -> io::Result<File> {
    // SAFETY: the original handle is live. Reopening by handle preserves the
    // file identity without resolving its name again.
    let handle = unsafe { ReOpenFile(file.as_raw_handle(), access, sharing, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: ReOpenFile returned a new, uniquely owned handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn is_empty(file: &File) -> bool {
    file.metadata().is_ok_and(|metadata| metadata.len() == 0)
}

pub(super) fn delete_if_empty(file: File) {
    if !is_empty(&file) {
        return;
    }
    let Ok(identity) = reopen(
        &file,
        FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    ) else {
        return;
    };
    drop(file);
    let deletion = reopen(
        &identity,
        FILE_READ_ATTRIBUTES | DELETE,
        FILE_SHARE_READ | FILE_SHARE_DELETE,
    );
    let Some(deletion) = deletion.ok().filter(is_empty) else {
        return;
    };
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: this owned handle has DELETE access; the input points to a
    // FILE_DISPOSITION_INFO of the stated size. No path is reopened or removed.
    unsafe {
        SetFileInformationByHandle(
            deletion.as_raw_handle(),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        );
    }
}
