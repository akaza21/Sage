//! The profile folder chosen with `SAGE_PROFILE_DIR`.

use std::path::PathBuf;

use crate::error::{AppError, AppResult};

/// The folder `SAGE_PROFILE_DIR` names, or `None` when it is not set. Refuses a blank value and
/// a path that cannot be a folder, so a mistake never falls back to the normal profile. Creates
/// nothing.
pub fn profile_dir_from_env() -> AppResult<Option<PathBuf>> {
    let Some(raw) = std::env::var_os("SAGE_PROFILE_DIR") else {
        return Ok(None);
    };
    if raw.to_string_lossy().trim().is_empty() {
        return Err(AppError::InvalidRequest(
            "SAGE_PROFILE_DIR is set but empty. Set it to a folder, or remove it to use your normal profile.".into(),
        ));
    }
    let dir = PathBuf::from(raw);
    let nearest = std::path::absolute(&dir)?
        .ancestors()
        .find_map(|path| path.metadata().ok());
    if !nearest.is_some_and(|found| found.is_dir()) {
        return Err(AppError::InvalidRequest(format!(
            "SAGE_PROFILE_DIR cannot be used as a folder: {}",
            dir.display()
        )));
    }
    Ok(Some(dir))
}
