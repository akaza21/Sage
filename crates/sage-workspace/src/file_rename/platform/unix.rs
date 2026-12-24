//! Unix cannot hold a path against rename the way Windows withholds
//! FILE_SHARE_DELETE, so every directory is opened component by component
//! without following links and the rename runs inside the held parent
//! descriptor. The source is held open, so its inode cannot be freed and its
//! identity reused while it is re-proven.

use std::{
    ffi::CString,
    fs::File,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::{Component, Path},
};

use sage_core::error::{AppError, AppResult};

use crate::{RootIdentity, root_identity_metadata};

use super::ParentAuthority;

fn c_name(name: &str) -> AppResult<CString> {
    if name.is_empty() || name.contains('/') {
        return Err(AppError::InvalidRequest(
            "file rename name is not one path component".into(),
        ));
    }
    CString::new(name).map_err(|_| AppError::InvalidRequest("file rename name contains NUL".into()))
}

fn open_directory(parent: Option<&File>, name: &CString) -> AppResult<File> {
    let base = parent.map_or(libc::AT_FDCWD, AsRawFd::as_raw_fd);
    // SAFETY: openat reads a NUL-terminated name and returns a new descriptor.
    let fd = unsafe {
        libc::openat(
            base,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(AppError::InvalidRequest(
            "file rename parent is not a plain directory".into(),
        ));
    }
    // SAFETY: openat returned a descriptor that nothing else owns.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn open_parent(authority: ParentAuthority<'_>) -> AppResult<Vec<File>> {
    let root_path = CString::new(authority.root.as_os_str().as_encoded_bytes())
        .map_err(|_| AppError::InvalidRequest("workspace root contains NUL".into()))?;
    let root = open_directory(None, &root_path)?;
    if root_identity_metadata(&root.metadata()?)? != authority.expected_root {
        return Err(AppError::InvalidRequest(
            "workspace root identity changed before file rename".into(),
        ));
    }
    let volume = root.metadata()?.dev();
    let mut directories = vec![root];
    for component in Path::new(authority.relative_path).components() {
        let Component::Normal(name) = component else {
            return Err(AppError::InvalidRequest(
                "file rename parent is not canonical".into(),
            ));
        };
        let name =
            c_name(name.to_str().ok_or_else(|| {
                AppError::InvalidRequest("file rename parent is not UTF-8".into())
            })?)?;
        let next = open_directory(directories.last(), &name)?;
        // A mount point inside the Project fails, as a Windows reparse point does.
        if next.metadata()?.dev() != volume {
            return Err(AppError::InvalidRequest(
                "file rename parent crosses a mount point".into(),
            ));
        }
        directories.push(next);
    }
    Ok(directories)
}

/// Holds the source itself. Linux opens it as a path only, which needs no
/// read permission; macOS has no such mode and opens it for reading.
fn open_source(parent: &File, name: &CString, allows_folder: bool) -> AppResult<File> {
    // Checked first, so a device node or FIFO is never opened.
    let expected = identity_at(parent, name, allows_folder)?;
    #[cfg(target_os = "linux")]
    let access = libc::O_PATH;
    #[cfg(target_os = "macos")]
    let access = libc::O_RDONLY | libc::O_NONBLOCK;
    // SAFETY: openat reads a NUL-terminated name and returns a new descriptor.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            access | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: openat returned a descriptor that nothing else owns.
    let source = unsafe { File::from_raw_fd(fd) };
    if root_identity_metadata(&source.metadata()?)? != expected {
        return Err(AppError::InvalidRequest(
            "it was replaced by something else at the same moment".into(),
        ));
    }
    Ok(source)
}

fn is_folder(stat: &libc::stat) -> bool {
    stat.st_mode & libc::S_IFMT == libc::S_IFDIR
}

fn identity_at(parent: &File, name: &CString, allows_folder: bool) -> AppResult<RootIdentity> {
    let stat = stat_at(parent, name)?;
    let is_file = stat.st_mode & libc::S_IFMT == libc::S_IFREG;
    if !is_file && !(allows_folder && is_folder(&stat)) {
        return Err(AppError::InvalidRequest(
            "only a regular file or folder can be renamed, and only a file can be moved".into(),
        ));
    }
    let mut file_id = [0_u8; 16];
    file_id[8..].copy_from_slice(&(stat.st_ino as u64).to_be_bytes());
    Ok(RootIdentity {
        volume: stat.st_dev as u64,
        file_id,
    })
}

fn stat_at(parent: &File, name: &CString) -> std::io::Result<libc::stat> {
    // SAFETY: an all-zero stat is a valid value for fstatat to overwrite.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fstatat reads a NUL-terminated name and writes one stat.
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(stat)
}

fn rename_without_replacing(from: (&File, &CString), to: (&File, &CString)) -> AppResult<()> {
    let (from_fd, source) = (from.0.as_raw_fd(), from.1);
    let (to_fd, target) = (to.0.as_raw_fd(), to.1);
    // SAFETY: both names are NUL-terminated and each refers to its held parent.
    #[cfg(target_os = "linux")]
    let renamed = unsafe {
        libc::renameat2(
            from_fd,
            source.as_ptr(),
            to_fd,
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    // SAFETY: as above.
    #[cfg(target_os = "macos")]
    let renamed = unsafe {
        libc::renameatx_np(
            from_fd,
            source.as_ptr(),
            to_fd,
            target.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    if renamed == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ENOTSUP)) {
        // Replacing would be the only fallback, so there is none.
        return Err(AppError::Unsupported(
            "this file system cannot rename a file without the risk of replacing another".into(),
        ));
    }
    Err(error.into())
}

/// How the rename runs. Normally nothing may exist at the target. A rename
/// that only changes letter case on a case-insensitive macOS volume finds the
/// source itself there, which a no-replace rename refuses; a plain rename is
/// then the only way, and it cannot replace another file because both
/// spellings name one directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenameMode {
    NoReplace,
    CaseOnly,
}

fn rename_mode(
    parent: &File,
    names: (&str, &str),
    target: &CString,
    source: RootIdentity,
) -> AppResult<RenameMode> {
    let existing = match stat_at(parent, target) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RenameMode::NoReplace);
        }
        Err(error) => return Err(error.into()),
        Ok(existing) => existing,
    };
    // One link proves the volume folds both spellings to the source's single
    // entry; a second link could be a distinct entry that Rust's lowercasing
    // happens to equate. A folder has no second link, only its subfolders count.
    if names.0.to_lowercase() == names.1.to_lowercase()
        && case_insensitive(parent)
        && (existing.st_nlink == 1 || is_folder(&existing))
        && identity_at(parent, target, true).is_ok_and(|target| target == source)
    {
        return Ok(RenameMode::CaseOnly);
    }
    Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into())
}

#[cfg(target_os = "macos")]
fn case_insensitive(parent: &File) -> bool {
    // SAFETY: fpathconf only queries the volume of a held descriptor.
    unsafe { libc::fpathconf(parent.as_raw_fd(), libc::_PC_CASE_SENSITIVE) == 0 }
}

/// Linux case-folding directories are rare and opt-in; a case-only rename
/// there fails safely as a collision.
#[cfg(target_os = "linux")]
fn case_insensitive(_parent: &File) -> bool {
    false
}

fn rename_case(from: (&File, &CString), to: (&File, &CString)) -> AppResult<()> {
    let (from_fd, to_fd) = (from.0.as_raw_fd(), to.0.as_raw_fd());
    // SAFETY: both names are NUL-terminated and each refers to its held parent.
    if unsafe { libc::renameat(from_fd, from.1.as_ptr(), to_fd, to.1.as_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

pub(in crate::file_rename) fn rename_noreplace(
    from: ParentAuthority<'_>,
    to: ParentAuthority<'_>,
    names: (&str, &str),
    allows_folder: bool,
) -> AppResult<()> {
    let (old, new) = (c_name(names.0)?, c_name(names.1)?);
    let (from, to) = (open_parent(from)?, open_parent(to)?);
    let (Some(from), Some(to)) = (from.last(), to.last()) else {
        return Err(AppError::InvalidRequest(
            "file rename folders are unavailable".into(),
        ));
    };
    let held = open_source(from, &old, allows_folder)?;
    let source = root_identity_metadata(&held.metadata()?)?;
    let rename = match rename_mode(to, names, &new, source)? {
        RenameMode::NoReplace => rename_without_replacing,
        RenameMode::CaseOnly => rename_case,
    };
    rename((from, &old), (to, &new))?;
    // The rename is by name, so an entry swapped in at the source name after
    // the last check would have moved instead.
    if !identity_at(to, &new, allows_folder).is_ok_and(|moved| moved == source) {
        let _ = rename((to, &new), (from, &old));
        return Err(AppError::InvalidRequest(
            "it was replaced by something else at the same moment".into(),
        ));
    }
    for folder in [to, from] {
        if let Err(error) = folder.sync_all() {
            tracing::warn!(%error, "a rename could not be confirmed on disk");
        }
    }
    Ok(())
}
