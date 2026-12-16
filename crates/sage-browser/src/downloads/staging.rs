use super::io::Deadline;
use std::{
    fs::{File, OpenOptions},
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

fn is_cross_device(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::CrossesDevices
        || cfg!(windows) && error.raw_os_error() == Some(17)
}

fn stage_cross_volume(
    staging_path: &Path,
    folder: &Path,
    deadline: Deadline,
) -> io::Result<Staging> {
    deadline.check()?;
    let staged = Staging::create(folder)?;
    let copy_res = (|| -> io::Result<()> {
        let mut src = File::open(staging_path)?;
        let mut dst = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged.path)?;
        io::copy(&mut src, &mut dst)?;
        dst.sync_all()
    })();
    if let Err(err) = copy_res {
        staged.cleanup(deadline);
        return Err(err);
    }
    Ok(staged)
}

/// Atomically publishes a staged download file into `folder` under the first available unique
/// candidate for `name`, never overwriting an existing file (`P2-1`).
pub fn publish_staged_file(
    staging_path: &Path,
    folder: &Path,
    name: &str,
    deadline: Deadline,
) -> io::Result<PathBuf> {
    for candidate in super::folder::destination_candidates(folder, name) {
        deadline.check()?;
        match move_without_replacing(staging_path, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) if is_cross_device(&err) => {
                let staged = stage_cross_volume(staging_path, folder, deadline)?;
                let res = staged.publish(folder, name, deadline);
                staged.cleanup(deadline);
                if res.is_ok() {
                    let _ = std::fs::remove_file(staging_path);
                }
                return res;
            }
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "browser download names exhausted",
    ))
}

/// Atomically publishes a staged download file to `dest` without replacing any existing file (`P2-1`).
pub fn publish_staged_to_exact_path(
    staging_path: &Path,
    dest: &Path,
    deadline: Deadline,
) -> io::Result<PathBuf> {
    deadline.check()?;
    let parent = dest
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "destination has no parent"))?;
    match move_without_replacing(staging_path, dest) {
        Ok(()) => Ok(dest.to_owned()),
        Err(err) if is_cross_device(&err) => {
            let staged = stage_cross_volume(staging_path, parent, deadline)?;
            let res = move_without_replacing(&staged.path, dest).map(|()| dest.to_owned());
            staged.cleanup(deadline);
            if res.is_ok() {
                let _ = std::fs::remove_file(staging_path);
            }
            res
        }
        Err(err) => Err(err),
    }
}

#[cfg(windows)]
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

#[cfg(not(windows))]
fn move_without_replacing(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(from, to)?;
    let _ = std::fs::remove_file(from);
    Ok(())
}
