use std::{
    fs::{File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct Placeholder {
    pub path: PathBuf,
    file: File,
}

impl PartialEq for Placeholder {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

impl Eq for Placeholder {}

pub(crate) fn create(path: &Path) -> io::Result<Placeholder> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        };
        options
            .access_mode(FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | DELETE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
    }
    let file = options.open(path)?;
    Ok(Placeholder {
        path: path.to_owned(),
        file,
    })
}

#[cfg(windows)]
fn reopen(file: &File, access: u32, sharing: u32) -> io::Result<File> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::{Foundation::INVALID_HANDLE_VALUE, Storage::FileSystem::ReOpenFile};
    // SAFETY: the original handle is live. Reopening by handle preserves the
    // file identity without resolving its name again.
    let handle = unsafe { ReOpenFile(file.as_raw_handle(), access, sharing, 0) };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: ReOpenFile returned a new, uniquely owned handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

impl Placeholder {
    #[cfg(windows)]
    pub fn retire(self) -> Option<PathBuf> {
        let path = self.path.clone();
        if !self.delete_if_empty() {
            return None;
        }
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(path),
            _ => None,
        }
    }

    pub(crate) fn delete_if_empty(self) -> bool {
        if self
            .file
            .metadata()
            .map_or(true, |metadata| metadata.len() != 0)
        {
            return false;
        }
        delete(self.file, &self.path)
    }
}

#[cfg(windows)]
fn delete(file: File, _: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let Ok(identity) = reopen(
        &file,
        FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    ) else {
        return false;
    };
    drop(file);
    let Ok(deletion) = reopen(
        &identity,
        FILE_READ_ATTRIBUTES | DELETE,
        FILE_SHARE_READ | FILE_SHARE_DELETE,
    ) else {
        return false;
    };
    mark_empty(&deletion)
}

#[cfg(windows)]
fn mark_empty(file: &File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    if file.metadata().map_or(true, |metadata| metadata.len() != 0) {
        return false;
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: this owned handle has DELETE access; the input points to a
    // FILE_DISPOSITION_INFO of the stated size. No path is reopened or removed.
    unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        ) != 0
    }
}

#[cfg(not(windows))]
fn delete(_: File, _: &Path) -> bool {
    false
}
