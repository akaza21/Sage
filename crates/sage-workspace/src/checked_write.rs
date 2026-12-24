//! Replaces or creates one project file through a temporary file beside it.
//! `unchanged` runs last, right before the rename, so nothing written since
//! the caller read the file is overwritten.

use crate::Workspace;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Existing {
    Replace,
    /// Create only: a file that appeared after the last check is never replaced.
    Refuse,
}

#[cfg(windows)]
pub fn write_checked(
    workspace: &Workspace,
    relative_path: &str,
    bytes: &[u8],
    existing: Existing,
    unchanged: impl Fn() -> bool,
) -> std::io::Result<()> {
    crate::atomic_write_windows::atomic_write_checked(
        workspace.root(),
        workspace.root_identity().stable_bytes(),
        &workspace.root().join(relative_path),
        bytes,
        existing,
        || {
            unchanged()
                .then_some(())
                .ok_or_else(|| std::io::ErrorKind::PermissionDenied.into())
        },
    )
}

#[cfg(unix)]
pub fn write_checked(
    workspace: &Workspace,
    relative_path: &str,
    bytes: &[u8],
    existing: Existing,
    unchanged: impl Fn() -> bool,
) -> std::io::Result<()> {
    use std::{
        ffi::CString,
        fs::File,
        io::Write,
        os::fd::{AsRawFd, FromRawFd},
        path::Path,
    };
    let refused = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let path = Path::new(relative_path);
    let parent = path.parent().and_then(Path::to_str).ok_or_else(refused)?;
    let held = crate::open_held_parent(workspace.root(), workspace.root_identity(), parent)
        .map_err(|_| refused())?;
    let target = CString::new(path.file_name().ok_or_else(refused)?.as_encoded_bytes())
        .map_err(|_| refused())?;
    let temporary =
        CString::new(format!(".sage-write-{}.tmp", uuid::Uuid::new_v4())).map_err(|_| refused())?;
    let fd = held.as_raw_fd();

    let mode: libc::c_uint = if existing == Existing::Refuse {
        0o666
    } else {
        0o600
    };
    // SAFETY: the held directory and terminated basename outlive openat.
    let descriptor = unsafe {
        libc::openat(
            fd,
            temporary.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: openat returned a new owned descriptor.
    let mut file = unsafe { File::from_raw_fd(descriptor) };
    let result = (|| {
        if existing == Existing::Replace {
            let original = crate::open_workspace_text_file(
                workspace.root(),
                workspace.root_identity(),
                relative_path,
                None,
            )
            .map_err(|_| refused())?;
            file.set_permissions(original.metadata()?.permissions())?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        if !unchanged() {
            return Err(refused());
        }
        let named = crate::open_held_parent(workspace.root(), workspace.root_identity(), parent)
            .map_err(|_| refused())?;
        if crate::root_identity_metadata(&named.metadata()?).map_err(|_| refused())?
            != crate::root_identity_metadata(&held.metadata()?).map_err(|_| refused())?
        {
            return Err(refused());
        }
        // SAFETY: both basenames and the held parent remain live; no path traversal occurs.
        let result = unsafe {
            if existing == Existing::Refuse {
                libc::linkat(fd, temporary.as_ptr(), fd, target.as_ptr(), 0)
            } else {
                libc::renameat(fd, temporary.as_ptr(), fd, target.as_ptr())
            }
        };
        if result != 0 {
            return Err(std::io::Error::last_os_error());
        }
        held.sync_all()
    })();
    // SAFETY: cleanup addresses only the unique temporary basename in the held parent.
    unsafe {
        libc::unlinkat(fd, temporary.as_ptr(), 0);
    }
    result
}
