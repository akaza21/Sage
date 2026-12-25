use std::{fs::File, io::Read, path::Path};

use sage_core::error::{AppError, AppResult};
use sha2::{Digest, Sha256};

use crate::{RootIdentity, leaf_identity};

/// Complete-source ceiling for bounded workspace text reads. Line selection
/// happens only after admission.
pub(crate) const MAX_TEXT_FILE_BYTES: u64 =
    sage_core::limits::preview::ACP_READ_TEXT_SOURCE_BYTES as u64;
pub(crate) const TEXT_FILE_READ_PROBE_BYTES: u64 =
    sage_core::limits::preview::ACP_READ_TEXT_PROBE_BYTES as u64;

/// Opens a source exactly once beneath a held root authority. Metadata and the
/// bounded read must use this handle, never reopen a path validated earlier.
pub fn open_workspace_text_file(
    root: &Path,
    expected_root: RootIdentity,
    relative_path: &str,
    expected_leaf: Option<RootIdentity>,
) -> AppResult<File> {
    let file = platform::open_workspace_file(root, expected_root, relative_path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(AppError::InvalidRequest(
            "resource is not a regular file".into(),
        ));
    }
    if let Some(expected_leaf) = expected_leaf
        && leaf_identity(&file, &metadata)? != expected_leaf
    {
        return Err(AppError::InvalidRequest(
            "workspace source identity changed before source read".into(),
        ));
    }
    Ok(file)
}

pub(crate) fn read_text_bytes_bounded(file: &mut File) -> AppResult<Vec<u8>> {
    read_text_bytes_bounded_inner(
        file,
        #[cfg(test)]
        None,
    )
}

fn read_text_bytes_bounded_inner(
    file: &mut File,
    #[cfg(test)] barrier: Option<&std::sync::Barrier>,
) -> AppResult<Vec<u8>> {
    // This is only a fast preflight; the same held handle is still probed at
    // cap + 1 below, so a file that grows after metadata cannot bypass bounds.
    if file.metadata()?.len() > MAX_TEXT_FILE_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "file exceeds the {} MiB text-view limit",
            MAX_TEXT_FILE_BYTES / 1024 / 1024
        )));
    }
    #[cfg(test)]
    if let Some(barrier) = barrier {
        barrier.wait();
        // The writer completes its mutation before the second rendezvous.
        barrier.wait();
    }
    let mut bytes = Vec::new();
    file.take(TEXT_FILE_READ_PROBE_BYTES)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "file exceeds the {} MiB text-view limit",
            MAX_TEXT_FILE_BYTES / 1024 / 1024
        )));
    }
    Ok(bytes)
}

pub fn decode_text_bytes(bytes: Vec<u8>) -> AppResult<String> {
    if bytes.contains(&0) {
        return Err(AppError::InvalidRequest(
            "binary files cannot be opened in the text view".into(),
        ));
    }
    String::from_utf8(bytes).map_err(|_| AppError::InvalidRequest("file is not valid UTF-8".into()))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod platform {
    use super::*;
    use std::{
        ffi::CString,
        fs::{File, OpenOptions},
        os::{
            fd::{AsRawFd, FromRawFd},
            raw::{c_char, c_int},
            unix::fs::OpenOptionsExt,
        },
        path::{Component, Path},
    };

    #[cfg(target_os = "macos")]
    const O_DIRECTORY: c_int = 0x10_0000;
    #[cfg(target_os = "linux")]
    const O_DIRECTORY: c_int = 0x1_0000;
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
    const O_RDONLY: c_int = 0;
    unsafe extern "C" {
        fn openat(dirfd: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
    }

    pub(super) fn open_workspace_file(
        root: &Path,
        expected_root: RootIdentity,
        relative_path: &str,
    ) -> AppResult<File> {
        let mut directory = OpenOptions::new()
            .read(true)
            .custom_flags(O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
            .open(root)?;
        if crate::root_identity_metadata(&directory.metadata()?)? != expected_root {
            return Err(AppError::InvalidRequest(
                "workspace root identity changed before source read".into(),
            ));
        }
        let mut components = Path::new(relative_path).components().peekable();
        while let Some(component) = components.next() {
            let Component::Normal(name) = component else {
                return Err(AppError::InvalidRequest(
                    "file path is not canonical".into(),
                ));
            };
            let name = CString::new(name.as_encoded_bytes())
                .map_err(|_| AppError::InvalidRequest("file name contains a null byte".into()))?;
            let flags = if components.peek().is_some() {
                O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC
            } else {
                // A FIFO/device must not block before its same-handle file
                // type rejection below. Regular files retain ordinary reads.
                O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK
            };
            // SAFETY: directory is held, and name is an owned NUL-terminated component.
            let descriptor = unsafe { openat(directory.as_raw_fd(), name.as_ptr(), flags) };
            if descriptor < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            // SAFETY: openat returned a new owned descriptor.
            let opened = unsafe { File::from_raw_fd(descriptor) };
            if components.peek().is_some() {
                directory = opened;
            } else {
                return Ok(opened);
            }
        }
        Err(AppError::InvalidRequest("file path is empty".into()))
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::root_identity_file;
    use std::{
        fs::{File, OpenOptions},
        os::windows::fs::{MetadataExt, OpenOptionsExt},
        path::{Component, Path},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    fn open_no_reparse(path: &Path, directory: bool) -> AppResult<File> {
        let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
        if directory {
            flags |= FILE_FLAG_BACKUP_SEMANTICS;
        }
        let file = OpenOptions::new()
            .access_mode(FILE_READ_DATA | FILE_READ_ATTRIBUTES)
            // Deliberately omit FILE_SHARE_DELETE. While this handle is held,
            // Windows rejects rename/delete replacement of this component.
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(flags)
            .open(path)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(AppError::InvalidRequest(
                "workspace source traverses a reparse point".into(),
            ));
        }
        Ok(file)
    }

    pub(super) fn open_workspace_file(
        root: &Path,
        expected_root: RootIdentity,
        relative_path: &str,
    ) -> AppResult<File> {
        let root_guard = open_no_reparse(root, true)?;
        if root_identity_file(&root_guard)? != expected_root {
            return Err(AppError::InvalidRequest(
                "workspace root identity changed before source read".into(),
            ));
        }
        // Keep the root and every intermediate directory handle alive through
        // the final open. Each handle denies FILE_SHARE_DELETE, so Windows
        // cannot rename/delete-and-replace any traversed component while a
        // later pathname resolution is in progress. `OPEN_REPARSE_POINT` plus
        // the handle metadata check rejects links before descent. This is the
        // Windows equivalent of the Unix retained-parent openat walk: every
        // pathname prefix is pinned by a no-delete handle, rather than merely
        // validating a root and reopening an unprotected path.
        let mut path = root.to_path_buf();
        let mut guards = vec![root_guard];
        let mut parts = Path::new(relative_path).components().peekable();
        while let Some(component) = parts.next() {
            let Component::Normal(name) = component else {
                return Err(AppError::InvalidRequest(
                    "file path is not canonical".into(),
                ));
            };
            path.push(name);
            let directory = parts.peek().is_some();
            let opened = open_no_reparse(&path, directory)?;
            if directory {
                guards.push(opened);
            } else {
                return Ok(opened);
            }
        }
        Err(AppError::InvalidRequest("file path is empty".into()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn held_no_delete_root_and_intermediate_handles_reject_real_replacement() {
            let root = sage_test_support::temp_dir::TestTempDir::new("sage-text-read-pin");
            let child = root.join("child");
            std::fs::create_dir_all(&child).unwrap();
            let _root_guard = open_no_reparse(&root, true).unwrap();
            let _child_guard = open_no_reparse(&child, true).unwrap();
            assert!(std::fs::rename(&*root, root.with_extension("replacement")).is_err());
            assert!(std::fs::rename(&child, root.join("child-replacement")).is_err());
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod platform {
    use super::*;
    pub(super) fn open_workspace_file(
        _root: &Path,
        _expected_root: RootIdentity,
        _relative_path: &str,
    ) -> AppResult<File> {
        Err(AppError::InvalidRequest(
            "safe source reads are unavailable on this platform".into(),
        ))
    }
}

pub fn content_fingerprint(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::Barrier};

    use sage_test_support::temp_dir::TestTempDir;

    use super::*;

    #[test]
    fn bounded_read_refuses_one_byte_past_the_cap_even_when_the_file_grows_after_the_check() {
        let root = TestTempDir::new("sage-text-read-cap");
        let path = root.join("source.txt");
        let write = |bytes: u64| fs::write(&path, vec![b'x'; bytes as usize]).unwrap();
        let read = || read_text_bytes_bounded(&mut File::open(&path).unwrap());

        write(MAX_TEXT_FILE_BYTES);
        assert_eq!(read().unwrap().len() as u64, MAX_TEXT_FILE_BYTES);
        write(MAX_TEXT_FILE_BYTES + 1);
        assert!(matches!(read(), Err(AppError::ResourceLimit(_))));

        write(5);
        let barrier = Barrier::new(2);
        let grown = std::thread::scope(|scope| {
            scope.spawn(|| {
                barrier.wait();
                write(MAX_TEXT_FILE_BYTES + 1);
                barrier.wait();
            });
            read_text_bytes_bounded_inner(&mut File::open(&path).unwrap(), Some(&barrier))
        });
        assert!(matches!(grown, Err(AppError::ResourceLimit(_))));
    }

    #[test]
    fn binary_and_invalid_utf8_sources_are_refused() {
        let mut late_nul = vec![b'x'; 8_193];
        late_nul[8_192] = 0;
        assert!(decode_text_bytes(late_nul).is_err());
        assert!(decode_text_bytes(vec![0xff, 0xfe]).is_err());
    }
}
