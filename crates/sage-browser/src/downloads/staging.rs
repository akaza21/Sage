use super::io::Deadline;
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub(crate) struct Staging {
    directory: PathBuf,
    pub path: PathBuf,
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

    pub(crate) fn publish(
        &self,
        folder: &Path,
        name: &str,
        deadline: Deadline,
    ) -> io::Result<PathBuf> {
        for candidate in super::folder::destination_candidates(folder, name) {
            deadline.check()?;
            match move_without_replacing(&self.path, &candidate) {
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

    pub(crate) fn cleanup(self, deadline: Deadline) {
        if deadline.check().is_ok() {
            let _ = std::fs::remove_file(&self.path);
        }
        if deadline.check().is_ok() {
            let _ = std::fs::remove_dir(&self.directory);
        }
    }
}

fn move_without_replacing(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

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
    // SAFETY: both paths are NUL-terminated and live through the call. Zero
    // flags forbids replacement and cross-volume copy/delete fallbacks.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
