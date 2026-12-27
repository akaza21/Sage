//! The profile folder chosen with `SAGE_PROFILE_DIR`.

use std::io;
use std::path::{Path, PathBuf};

use crate::error::{AppError, AppResult};

/// The full path of the folder `SAGE_PROFILE_DIR` names, or `None` when it is not set. Refuses a
/// blank value and a path that cannot be a folder, so a mistake never falls back to the normal
/// profile. Creates nothing.
pub fn profile_dir_from_env() -> AppResult<Option<PathBuf>> {
    let Some(raw) = std::env::var_os("SAGE_PROFILE_DIR") else {
        return Ok(None);
    };
    if raw.to_string_lossy().trim().is_empty() {
        return Err(AppError::InvalidRequest(
            "SAGE_PROFILE_DIR is set but empty. Set it to a folder, or remove it to use your normal profile.".into(),
        ));
    }
    let dir = std::path::absolute(PathBuf::from(raw))?;
    let nearest = dir.ancestors().find_map(|path| path.metadata().ok());
    if !nearest.is_some_and(|found| found.is_dir()) {
        return Err(AppError::InvalidRequest(format!(
            "SAGE_PROFILE_DIR cannot be used as a folder: {}",
            dir.display()
        )));
    }
    Ok(Some(dir))
}

pub fn create_profile_dir(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(dir)
}

#[cfg(unix)]
pub fn close_profile_to_others(dir: &Path) -> io::Result<()> {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt as _;

    const SHARED_BY_ALL: u32 = 0o1000;
    const OTHERS: u32 = 0o077;
    let restrict = |path: &Path, mode: u32| {
        if mode & OTHERS == 0 {
            return Ok(());
        }
        fs::set_permissions(path, Permissions::from_mode(mode & !OTHERS))
    };
    let folder = fs::metadata(dir)?.permissions().mode();
    if folder & SHARED_BY_ALL == 0 {
        restrict(dir, folder)?;
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let is_database = [".db", ".db-wal", ".db-shm"]
            .iter()
            .any(|end| name.as_encoded_bytes().ends_with(end.as_bytes()));
        let metadata = entry.metadata()?;
        if is_database && metadata.is_file() {
            restrict(&entry.path(), metadata.permissions().mode())?;
        }
    }
    Ok(())
}
