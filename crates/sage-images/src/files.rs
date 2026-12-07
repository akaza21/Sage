use std::path::Path;

use sage_core::error::{AppError, AppResult};
use sage_core::files::{open_read_no_follow, reject_path_alias, remove_synced};

pub(crate) fn read_image_file(path: &Path, cap: u64) -> AppResult<Vec<u8>> {
    sage_core::bounded_read::read_capped(open_read_no_follow(path)?, cap)?
        .ok_or_else(|| AppError::ResourceLimit("image artifact exceeds its bound".into()))
}

pub fn remove_image_file(path: &Path) -> AppResult<()> {
    reject_path_alias(path)?;
    remove_synced(path)
}
