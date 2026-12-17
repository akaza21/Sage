use super::io::Deadline;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

const COPY_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublishMode {
    Unique,
    ReplaceConfirmed,
}

fn check_canceled(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "download canceled",
        ))
    } else {
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct Staging {
    directory: PathBuf,
    pub(crate) path: PathBuf,
}

impl Staging {
    pub(crate) fn create(folder: &Path) -> io::Result<Self> {
        let directory = folder.join(format!(".sage-download-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory)?;
        Ok(Self {
            path: directory.join("download"),
            directory,
        })
    }

    /// Streams `source` into this staging file in 64 KiB chunks without imposing the short
    /// metadata deadline on byte copies (`P2-1`, `P3-1`), checking `cancel` and reporting progress.
    pub(crate) fn copy_from(
        &self,
        source: &Path,
        cancel: &AtomicBool,
        on_progress: &mut dyn FnMut(u64, u64),
    ) -> io::Result<u64> {
        let mut src = File::open(source)?;
        let expected = src.metadata().map(|m| m.len()).unwrap_or(0);
        let mut dst = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.path)?;
        let mut buf = vec![0u8; COPY_CHUNK_BYTES];
        let mut total = 0u64;
        loop {
            check_canceled(cancel)?;
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])?;
            total = total.saturating_add(n as u64);
            on_progress(total, expected.max(total));
        }
        dst.sync_all()?;
        Ok(total)
    }

    /// Single atomic candidate/replace publish loop shared by reservation and staged downloads.
    pub(crate) fn publish(
        &self,
        folder: &Path,
        name: &str,
        mode: PublishMode,
        deadline: Deadline,
    ) -> io::Result<PathBuf> {
        move_staged_path(&self.path, folder, name, mode, deadline)
    }

    /// Always removes the staging file and temporary `.sage-download-*` directory regardless of
    /// whether any prior deadline expired (`P2-1`).
    pub(crate) fn cleanup(self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.directory);
    }
}

fn is_cross_device(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::CrossesDevices
        || cfg!(windows) && error.raw_os_error() == Some(17)
}

fn move_staged_path(
    source: &Path,
    folder: &Path,
    name: &str,
    mode: PublishMode,
    deadline: Deadline,
) -> io::Result<PathBuf> {
    if mode == PublishMode::ReplaceConfirmed {
        deadline.check()?;
        let dest = folder.join(name);
        move_with_mode(source, &dest, true)?;
        return Ok(dest);
    }
    for candidate in super::folder::destination_candidates(folder, name) {
        deadline.check()?;
        match move_with_mode(source, &candidate, false) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "browser download names exhausted",
    ))
}

/// Publishes a staged file into `folder` under `name` using a single move/copy path (`P2-1`, `P3-1`).
/// Byte copies on cross-volume moves never share the short metadata deadline, temporary
/// `.sage-download-*` directories are always cleaned up, and `staging_path` is deleted ONLY on `Ok`.
pub fn publish_staged(
    staging_path: &Path,
    folder: &Path,
    name: &str,
    mode: PublishMode,
    metadata_deadline: Deadline,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> io::Result<PathBuf> {
    check_canceled(cancel)?;
    match move_staged_path(staging_path, folder, name, mode, metadata_deadline) {
        Ok(dest) => Ok(dest),
        Err(err) if is_cross_device(&err) => {
            publish_by_copy(staging_path, folder, name, mode, cancel, on_progress)
        }
        Err(err) => Err(err),
    }
}

/// Chunked-copy publish used when a rename crosses volumes: 64 KiB chunks, `cancel`
/// checked before each chunk, staging cleaned up on every outcome, and the source
/// deleted only on `Ok`.
pub fn publish_by_copy(
    staging_path: &Path,
    folder: &Path,
    name: &str,
    mode: PublishMode,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> io::Result<PathBuf> {
    let staged = Staging::create(folder)?;
    let res = (|| -> io::Result<PathBuf> {
        staged.copy_from(staging_path, cancel, on_progress)?;
        staged.publish(
            folder,
            name,
            mode,
            Deadline::after(std::time::Duration::from_secs(3)),
        )
    })();
    staged.cleanup();
    if res.is_ok() {
        let _ = std::fs::remove_file(staging_path);
    }
    res
}

#[cfg(windows)]
fn move_with_mode(from: &Path, to: &Path, replace_existing: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};

    let from = from
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let to = to
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let flags = if replace_existing {
        MOVEFILE_REPLACE_EXISTING
    } else {
        0
    };
    // SAFETY: both paths are NUL-terminated and live through the call. Without
    // MOVEFILE_COPY_ALLOWED, cross-volume moves return ERROR_NOT_SAME_DEVICE.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn move_with_mode(from: &Path, to: &Path, replace_existing: bool) -> io::Result<()> {
    if replace_existing {
        std::fs::rename(from, to)
    } else {
        std::fs::hard_link(from, to)?;
        let _ = std::fs::remove_file(from);
        Ok(())
    }
}
