#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::fs::File;
use std::path::PathBuf;

use sage_core::error::{AppError, AppResult};

use crate::{Workspace, validate_contract_path};

use super::contained_file::{ContainedFile, handle_contract_relative_dir};

/// A directory handle/path already verified not to traverse symlinks and to sit
/// at its canonical root-relative path, avoiding per-file final-path lookups.
pub(super) struct ContainedDir {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    dir: File,
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    path: PathBuf,
}

pub(super) fn open_contained_dir(
    workspace: &Workspace,
    relative_dir: &str,
) -> AppResult<ContainedDir> {
    validate_contract_path(relative_dir, true)?;
    let path = if relative_dir.is_empty() {
        workspace.root().to_path_buf()
    } else {
        workspace.root().join(relative_dir)
    };
    open_dir_platform(workspace, relative_dir, path)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_dir_platform(
    workspace: &Workspace,
    relative_dir: &str,
    path: PathBuf,
) -> AppResult<ContainedDir> {
    use std::{fs::OpenOptions, os::unix::fs::OpenOptionsExt as _};
    #[cfg(target_os = "macos")]
    const O_DIRECTORY: i32 = 0x10_0000;
    #[cfg(target_os = "linux")]
    const O_DIRECTORY: i32 = 0x1_0000;
    #[cfg(target_os = "macos")]
    const O_NOFOLLOW: i32 = 0x100;
    #[cfg(target_os = "linux")]
    const O_NOFOLLOW: i32 = 0x2_0000;
    #[cfg(target_os = "macos")]
    const O_CLOEXEC: i32 = 0x100_0000;
    #[cfg(target_os = "linux")]
    const O_CLOEXEC: i32 = 0x8_0000;

    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        .open(&path)?;
    if handle_contract_relative_dir(workspace, &dir)? != relative_dir {
        return Err(AppError::InvalidRequest(
            "search directory handle does not match its root-relative identity".into(),
        ));
    }
    Ok(ContainedDir { dir })
}

#[cfg(windows)]
fn open_dir_platform(
    workspace: &Workspace,
    relative_dir: &str,
    path: PathBuf,
) -> AppResult<ContainedDir> {
    use std::{
        fs::OpenOptions, mem::zeroed, os::windows::fs::OpenOptionsExt as _,
        os::windows::io::AsRawHandle as _,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
    };

    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    // SAFETY: BY_HANDLE_FILE_INFORMATION is plain data for which all-zero bytes are valid.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    // SAFETY: `dir` owns a live handle and `info` is a valid out-pointer.
    let ok =
        unsafe { GetFileInformationByHandle(dir.as_raw_handle(), std::ptr::addr_of_mut!(info)) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(AppError::InvalidRequest(
            "search directory is not a regular directory".into(),
        ));
    }
    if handle_contract_relative_dir(workspace, &dir)? != relative_dir {
        return Err(AppError::InvalidRequest(
            "search directory handle does not match its root-relative identity".into(),
        ));
    }
    Ok(ContainedDir { path })
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn open_dir_platform(
    _workspace: &Workspace,
    _relative_dir: &str,
    _path: PathBuf,
) -> AppResult<ContainedDir> {
    Err(AppError::InvalidRequest(
        "search directory containment is unsupported on this platform".into(),
    ))
}

impl ContainedDir {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn open_file(&self, name: &str) -> AppResult<ContainedFile> {
        use std::{
            ffi::CString,
            os::{
                fd::{AsRawFd, FromRawFd},
                raw::{c_char, c_int},
                unix::fs::MetadataExt as _,
            },
        };
        #[cfg(target_os = "macos")]
        const O_NOFOLLOW: c_int = 0x100;
        #[cfg(target_os = "linux")]
        const O_NOFOLLOW: c_int = 0x2_0000;
        #[cfg(target_os = "macos")]
        const O_CLOEXEC: c_int = 0x100_0000;
        #[cfg(target_os = "linux")]
        const O_CLOEXEC: c_int = 0x8_0000;
        #[cfg(target_os = "macos")]
        const O_NONBLOCK: c_int = 0x4;
        #[cfg(target_os = "linux")]
        const O_NONBLOCK: c_int = 0x800;
        unsafe extern "C" {
            fn openat(dirfd: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
        }

        let name = CString::new(name)
            .map_err(|_| AppError::InvalidRequest("file name contains a null byte".into()))?;
        // SAFETY: `self.dir` is a live directory fd and `name` is NUL-terminated.
        let fd = unsafe {
            openat(
                self.dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: `openat` returned a fresh owned file descriptor.
        let file = unsafe { File::from_raw_fd(fd) };
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.nlink() == 0 {
            return Err(AppError::InvalidRequest(
                "search resource is not a regular linked file".into(),
            ));
        }
        Ok(ContainedFile {
            byte_len: metadata.len(),
            file,
        })
    }

    #[cfg(windows)]
    pub(super) fn open_file(&self, name: &str) -> AppResult<ContainedFile> {
        use std::{
            fs::OpenOptions, mem::zeroed, os::windows::fs::OpenOptionsExt as _,
            os::windows::io::AsRawHandle as _,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
        };

        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.path.join(name))?;
        // SAFETY: BY_HANDLE_FILE_INFORMATION is plain data for which all-zero bytes are valid.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        // SAFETY: `file` owns a live handle and `info` is a valid out-pointer.
        let ok = unsafe {
            GetFileInformationByHandle(file.as_raw_handle(), std::ptr::addr_of_mut!(info))
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
            || info.nNumberOfLinks == 0
        {
            return Err(AppError::InvalidRequest(
                "search resource is not a regular linked file".into(),
            ));
        }
        let byte_len = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
        Ok(ContainedFile { file, byte_len })
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    pub(super) fn open_file(&self, _name: &str) -> AppResult<ContainedFile> {
        Err(AppError::InvalidRequest(
            "search directory containment is unsupported on this platform".into(),
        ))
    }
}
